//! Identify LTE cells and verify their public broadcast information.

pub(crate) mod bands;
pub(crate) mod nbiot;
pub(crate) mod paging;
mod pbch;
mod pss;
pub(crate) mod rar;
pub(crate) mod raster;
pub(crate) mod si;
pub(crate) mod sib1;
mod sss;

use std::collections::BTreeMap;
use std::fs::{File, Metadata};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, ensure};
use rustfft::num_complex::Complex32;
use serde::Serialize;

use crate::dsp::LteSyncChannel;
use crate::spectrum::USABLE_HALF_SPAN_HZ;
use crate::{
    MAX_CENTER_HZ, MAX_SAMPLES, MIN_CENTER_HZ, SAMPLE_RATE, file_pin, private_output, receiver,
};

const IQ_SAMPLE_BYTES: u64 = 4;
const DEFAULT_ANALYSIS_SAMPLES: u64 = 2_000_000;
const MAX_ANALYSIS_SAMPLES: u64 = 10_000_000;
const CHANNEL_MARGIN_HZ: u64 = 1_000_000;
const MAX_CHANNEL_OFFSET_HZ: u64 = USABLE_HALF_SPAN_HZ as u64 - CHANNEL_MARGIN_HZ;
const SUBFRAME_CHANNEL_SAMPLES: usize = LteSyncChannel::OUTPUT_RATE_HZ as usize / 1000;
const FRAME_CHANNEL_SAMPLES: usize = 10 * SUBFRAME_CHANNEL_SAMPLES;
const REPEAT_CHANNEL_SAMPLES: usize = LteSyncChannel::OUTPUT_RATE_HZ as usize / 200;
const REPEAT_TOLERANCE_SAMPLES: usize = 6;
const MIN_REPEAT_COUNT: usize = 3;

/// Select a candidate LTE carrier in a saved 20 MSps capture.
#[derive(Debug, clap::Args)]
pub(crate) struct Args {
    /// Saved little-endian SC16 Q11 IQ at 20 MSps.
    input: PathBuf,
    /// Actual acquisition center in hertz.
    #[arg(long)]
    center_hz: u64,
    /// Candidate LTE carrier center in hertz.
    #[arg(long)]
    channel_hz: u64,
    /// Verify public LTE broadcast information for each synchronized cell.
    #[arg(long)]
    lte_pbch: bool,
    /// Decode SIB1 for PBCH-confirmed LTE cells.
    #[arg(long)]
    lte_sib1: bool,
    /// Blind-search count-only paging/RAR metadata on PBCH-confirmed FDD cells.
    #[arg(long)]
    lte_paging: bool,
    /// Decode SIB1-scheduled later system information (implies --lte-sib1).
    #[arg(long)]
    lte_system_information: bool,
    /// Maximum original-rate samples to analyze from sample zero.
    #[arg(long, default_value_t = DEFAULT_ANALYSIS_SAMPLES, value_parser = clap::value_parser!(u64).range(1..=MAX_ANALYSIS_SAMPLES))]
    max_samples: u64,
    /// New JSON report file in an existing directory.
    #[arg(long)]
    output: PathBuf,
}

#[derive(Clone, Copy, Serialize)]
struct Observation {
    pss_start_channel_sample: usize,
    subframe: u8,
    pss_score: f32,
    sss_score: f32,
    carrier_offset_hz: f32,
}

/// Bounded summary of the admitted repeated synchronization observations.
/// Timing is measured against the fitted 5 ms observation comb; drift
/// includes both transmitter and receiver clock error.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
struct Measurements {
    strongest_pss_score: f32,
    strongest_sss_score: f32,
    mean_pss_score: f32,
    mean_sss_score: f32,
    mean_carrier_offset_hz: f32,
    min_carrier_offset_hz: f32,
    max_carrier_offset_hz: f32,
    timing_drift_ppm: f64,
    max_timing_residual_channel_samples: f64,
}

impl Measurements {
    fn from_observations(observations: &[Observation]) -> Self {
        let count = observations.len() as f64;
        let strongest_pss_score = observations
            .iter()
            .map(|item| item.pss_score)
            .fold(0.0, f32::max);
        let strongest_sss_score = observations
            .iter()
            .map(|item| item.sss_score)
            .fold(0.0, f32::max);
        let mean_pss_score = (observations
            .iter()
            .map(|item| f64::from(item.pss_score))
            .sum::<f64>()
            / count) as f32;
        let mean_sss_score = (observations
            .iter()
            .map(|item| f64::from(item.sss_score))
            .sum::<f64>()
            / count) as f32;
        let mean_carrier_offset_hz = (observations
            .iter()
            .map(|item| f64::from(item.carrier_offset_hz))
            .sum::<f64>()
            / count) as f32;
        let min_carrier_offset_hz = observations
            .iter()
            .map(|item| item.carrier_offset_hz)
            .fold(f32::INFINITY, f32::min);
        let max_carrier_offset_hz = observations
            .iter()
            .map(|item| item.carrier_offset_hz)
            .fold(f32::NEG_INFINITY, f32::max);

        let mean_index = (count - 1.0) / 2.0;
        let mean_start = observations
            .iter()
            .map(|item| item.pss_start_channel_sample as f64)
            .sum::<f64>()
            / count;
        let mut numerator = 0.0;
        let mut denominator = 0.0;
        for (index, item) in observations.iter().enumerate() {
            let delta_index = index as f64 - mean_index;
            numerator += delta_index * (item.pss_start_channel_sample as f64 - mean_start);
            denominator += delta_index * delta_index;
        }
        let slope = if denominator > 0.0 {
            numerator / denominator
        } else {
            REPEAT_CHANNEL_SAMPLES as f64
        };
        let intercept = mean_start - slope * mean_index;
        let max_timing_residual_channel_samples = observations
            .iter()
            .enumerate()
            .map(|(index, item)| {
                (item.pss_start_channel_sample as f64 - (intercept + slope * index as f64)).abs()
            })
            .fold(0.0, f64::max);
        Self {
            strongest_pss_score,
            strongest_sss_score,
            mean_pss_score,
            mean_sss_score,
            mean_carrier_offset_hz,
            min_carrier_offset_hz,
            max_carrier_offset_hz,
            timing_drift_ppm: (slope / REPEAT_CHANNEL_SAMPLES as f64 - 1.0) * 1_000_000.0,
            max_timing_residual_channel_samples,
        }
    }
}

/// Cyclic-prefix family inferred from synchronization-symbol placement.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum CyclicPrefix {
    Normal,
    Extended,
}

/// Relative mean channelized power by TDD subframe index. This is activity
/// evidence only; it does not by itself identify the UL/DL configuration.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
struct TddActivity {
    frames_observed: usize,
    subframe_power_db_relative: [f32; 10],
}

fn tdd_activity(
    channelized: &[Complex32],
    observations: &[Observation],
    duplex: bands::Duplex,
    extended_cp: bool,
) -> Option<TddActivity> {
    if duplex != bands::Duplex::Tdd {
        return None;
    }
    let first = observations.first()?;
    let pss_offset = if extended_cp { 352 } else { 284 };
    let subframes_back = match first.subframe {
        0 => 1,
        5 => 6,
        _ => return None,
    };
    let frame_start = first.pss_start_channel_sample as i64
        - subframes_back * SUBFRAME_CHANNEL_SAMPLES as i64
        - pss_offset;
    let frame_samples = FRAME_CHANNEL_SAMPLES as i64;
    let mut start = frame_start.rem_euclid(frame_samples) as usize;
    let mut totals = [0.0_f64; 10];
    let mut frames_observed = 0_usize;
    while start + FRAME_CHANNEL_SAMPLES <= channelized.len() {
        for (subframe, total) in totals.iter_mut().enumerate() {
            let begin = start + subframe * SUBFRAME_CHANNEL_SAMPLES;
            *total += channelized[begin..begin + SUBFRAME_CHANNEL_SAMPLES]
                .iter()
                .map(|sample| f64::from(sample.norm_sqr()))
                .sum::<f64>()
                / SUBFRAME_CHANNEL_SAMPLES as f64;
        }
        frames_observed += 1;
        start += FRAME_CHANNEL_SAMPLES;
    }
    if frames_observed == 0 {
        return None;
    }
    let averages: [f64; 10] = std::array::from_fn(|index| totals[index] / frames_observed as f64);
    let mut sorted = averages;
    sorted.sort_by(f64::total_cmp);
    let reference = (sorted[4] + sorted[5]) / 2.0;
    if !reference.is_finite() || reference <= 0.0 {
        return None;
    }
    Some(TddActivity {
        frames_observed,
        subframe_power_db_relative: averages
            .map(|power| (10.0 * (power / reference).log10()) as f32),
    })
}

/// CFO/clock offsets relative to the strongest cell in the same channel.
/// Differencing cancels common receiver-clock error; this is lab-scoped
/// fingerprint evidence, not a hardware identity claim.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
struct DifferentialFingerprint {
    reference_physical_cell_id: u16,
    cfo_offset_hz: f32,
    timing_drift_offset_ppm: f64,
}

fn differential_fingerprints(
    cells: &[(u16, Measurements)],
) -> Vec<Option<DifferentialFingerprint>> {
    let Some(&(reference_id, reference)) = cells.iter().max_by(|a, b| {
        a.1.strongest_pss_score
            .total_cmp(&b.1.strongest_pss_score)
            .then_with(|| b.0.cmp(&a.0))
    }) else {
        return Vec::new();
    };
    cells
        .iter()
        .map(|&(cell_id, measurements)| {
            (cells.len() > 1 && cell_id != reference_id).then_some(DifferentialFingerprint {
                reference_physical_cell_id: reference_id,
                cfo_offset_hz: measurements.mean_carrier_offset_hz
                    - reference.mean_carrier_offset_hz,
                timing_drift_offset_ppm: measurements.timing_drift_ppm - reference.timing_drift_ppm,
            })
        })
        .collect()
}

/// A second valid timing comb for the same PCI outside the primary run.
/// This is collision or multipath evidence, not a separate cell claim.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
struct AlternateSyncRun {
    longest_sync_run: usize,
    timing_offset_channel_samples: i64,
    measurements: Measurements,
}

#[derive(Serialize)]
pub(crate) struct Cell {
    physical_cell_id: u16,
    duplex: bands::Duplex,
    cyclic_prefix: CyclicPrefix,
    longest_sync_run: usize,
    measurements: Measurements,
    #[serde(skip_serializing_if = "Option::is_none")]
    differential_fingerprint: Option<DifferentialFingerprint>,
    observations: Vec<Observation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tdd_activity: Option<TddActivity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    alternate_sync_run: Option<AlternateSyncRun>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pbch: Option<pbch::Evidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sib1: Option<sib1::Sib1Evidence>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    system_information: Vec<sib1::SystemInformationEvidence>,
    #[serde(flatten)]
    activity: Activity,
}

#[derive(Default, Serialize)]
struct Activity {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    paging: Vec<PagingOccurrence>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    rar: Vec<RarOccurrence>,
    #[serde(skip_serializing_if = "ActivityCoverage::is_empty")]
    activity_coverage: ActivityCoverage,
}

/// One millisecond for each distinct subframe whose common control space
/// was checked on this lane, including searches yielding no transport blocks.
#[derive(Default, Serialize)]
struct ActivityCoverage {
    paging_checked_us: u64,
    rar_checked_us: u64,
}

impl ActivityCoverage {
    fn is_empty(&self) -> bool {
        self.paging_checked_us == 0 && self.rar_checked_us == 0
    }
}

/// One count-only paging summary at a known frame/subframe.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
struct PagingOccurrence {
    system_frame_number: u16,
    subframe: u8,
    summary: paging::PagingSummary,
}

/// One MAC RAR summary at a known frame/subframe.
#[derive(Clone, Debug, PartialEq, Serialize)]
struct RarOccurrence {
    system_frame_number: u16,
    subframe: u8,
    ra_rnti: u16,
    summary: rar::RarSummary,
}

impl Cell {
    pub(crate) fn pbch_confirmed(&self) -> bool {
        self.pbch.as_ref().is_some_and(pbch::Evidence::confirmed)
    }

    pub(crate) fn sib1_confirmed(&self) -> bool {
        self.sib1.is_some()
    }

    pub(crate) fn paging_count(&self) -> usize {
        self.activity.paging.len()
    }

    pub(crate) fn rar_count(&self) -> usize {
        self.activity.rar.len()
    }

    pub(crate) fn system_information_count(&self) -> usize {
        self.system_information
            .iter()
            .map(|entry| entry.occurrences.len())
            .sum()
    }
}

fn pcch_config(system_information: &[sib1::SystemInformationEvidence]) -> Option<si::PcchConfig> {
    system_information
        .iter()
        .rev()
        .flat_map(|entry| entry.occurrences.iter().rev())
        .find_map(|occurrence| {
            occurrence
                .system_information
                .sib2
                .as_ref()
                .map(|sib2| sib2.pcch_config)
        })
}

#[derive(Serialize)]
pub(crate) struct ChannelEvidence {
    pub(crate) pss_candidates: usize,
    pub(crate) omitted_pss_candidates: usize,
    pub(crate) sss_matches: usize,
    pub(crate) cells: Vec<Cell>,
}

#[derive(Serialize)]
struct Report {
    schema_version: u32,
    operation: &'static str,
    sample_format: &'static str,
    center_frequency_hz: u64,
    channel_frequency_hz: u64,
    frequency_contexts: Vec<bands::FrequencyContext>,
    sample_rate_hz: u32,
    channel_sample_rate_hz: u32,
    channel_filter_delay_input_samples: usize,
    source_samples: u64,
    analyzed_samples: u64,
    analyzed_iq_sha256: String,
    channelized_samples: usize,
    pss_candidates: usize,
    omitted_pss_candidates: usize,
    sss_matches: usize,
    minimum_sync_run: usize,
    repeat_tolerance_channel_samples: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pbch_cell_reports: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system_information_reports: Option<usize>,
    cells: Vec<Cell>,
}

fn best_run(mut observations: Vec<Observation>) -> Vec<Observation> {
    observations.sort_unstable_by_key(|item| item.pss_start_channel_sample);
    let mut runs: Vec<(usize, Option<usize>)> = Vec::with_capacity(observations.len());
    for (index, current) in observations.iter().enumerate() {
        let current_start = current.pss_start_channel_sample;
        let previous = current_start
            .checked_sub(REPEAT_CHANNEL_SAMPLES - REPEAT_TOLERANCE_SAMPLES)
            .and_then(|latest| {
                let earliest =
                    current_start.saturating_sub(REPEAT_CHANNEL_SAMPLES + REPEAT_TOLERANCE_SAMPLES);
                let begin = observations[..index]
                    .partition_point(|event| event.pss_start_channel_sample < earliest);
                observations[begin..index]
                    .iter()
                    .enumerate()
                    .take_while(|(_, event)| event.pss_start_channel_sample <= latest)
                    .filter(|(_, event)| event.subframe != current.subframe)
                    .map(|(offset, _)| begin + offset)
                    .max_by_key(|&previous| runs[previous].0)
            });
        runs.push((
            previous.map_or(1, |previous| runs[previous].0 + 1),
            previous,
        ));
    }
    let mut run = Vec::new();
    if let Some((index, (length, _))) = runs.iter().enumerate().max_by_key(|(_, value)| value.0)
        && *length >= MIN_REPEAT_COUNT
    {
        let mut next = Some(index);
        while let Some(index) = next {
            run.push(observations[index]);
            next = runs[index].1;
        }
        run.reverse();
    }
    run
}

fn alternate_sync_run(
    all_observations: &[Observation],
    primary: &[Observation],
) -> Option<AlternateSyncRun> {
    let mut primary_counts: BTreeMap<(usize, u8), usize> = BTreeMap::new();
    for observation in primary {
        *primary_counts
            .entry((observation.pss_start_channel_sample, observation.subframe))
            .or_default() += 1;
    }
    let residual: Vec<_> = all_observations
        .iter()
        .filter(|observation| {
            let key = (observation.pss_start_channel_sample, observation.subframe);
            match primary_counts.get_mut(&key) {
                Some(count) if *count > 0 => {
                    *count -= 1;
                    false
                }
                _ => true,
            }
        })
        .copied()
        .collect();
    let alternate = best_run(residual);
    let (primary_first, alternate_first) = (primary.first()?, alternate.first()?);
    let repeat = REPEAT_CHANNEL_SAMPLES as i64;
    let mut timing_offset_channel_samples = (alternate_first.pss_start_channel_sample as i64
        - primary_first.pss_start_channel_sample as i64)
        .rem_euclid(repeat);
    if timing_offset_channel_samples > repeat / 2 {
        timing_offset_channel_samples -= repeat;
    }
    Some(AlternateSyncRun {
        longest_sync_run: alternate.len(),
        timing_offset_channel_samples,
        measurements: Measurements::from_observations(&alternate),
    })
}

fn check_stop(stop: &AtomicBool) -> Result<()> {
    ensure!(
        !stop.load(Ordering::Relaxed),
        "LTE synchronization replay interrupted"
    );
    Ok(())
}

struct Capture {
    path: PathBuf,
    input: File,
    stamp: Metadata,
    samples: u64,
}

impl Capture {
    fn open(path: PathBuf) -> Result<Self> {
        let (input, length) = file_pin::open_regular(&path, MAX_SAMPLES * IQ_SAMPLE_BYTES)?;
        let stamp = input.metadata()?;
        ensure!(
            length == stamp.len() && length.is_multiple_of(IQ_SAMPLE_BYTES),
            "LTE input needs a stable extent of complete I/Q pairs"
        );
        Ok(Self {
            path,
            input,
            stamp,
            samples: length / IQ_SAMPLE_BYTES,
        })
    }

    fn verify(&self) -> Result<()> {
        let path_stamp = self.path.symlink_metadata()?;
        ensure!(
            path_stamp.is_file()
                && file_pin::same_file(&self.stamp, &path_stamp)
                && file_pin::same_file(&self.stamp, &self.input.metadata()?),
            "LTE IQ input changed after admission"
        );
        Ok(())
    }
}

fn check_channel(center_hz: u64, channel_hz: u64) -> Result<()> {
    let tolerance = receiver::ACQUISITION_CENTER_TOLERANCE_HZ;
    ensure!(
        (MIN_CENTER_HZ - tolerance..=MAX_CENTER_HZ + tolerance).contains(&center_hz)
            && channel_hz > 0
            && center_hz.abs_diff(channel_hz) <= MAX_CHANNEL_OFFSET_HZ,
        "LTE synchronization requires a 1 MHz margin inside the central 80% of the sampled band"
    );
    Ok(())
}

/// Number of complete 1.92 MSps output intervals in the selected 20 MSps prefix.
pub(crate) fn channelized_count(input_samples: u64) -> usize {
    (input_samples * u64::from(LteSyncChannel::OUTPUT_RATE_HZ) / u64::from(SAMPLE_RATE)) as usize
}

fn search_sib1(
    channelized: &[Complex32],
    physical_cell_id: u16,
    duplex: bands::Duplex,
    extended_cp: bool,
    pbch: Option<&pbch::Evidence>,
) -> Option<sib1::Sib1Evidence> {
    if duplex != bands::Duplex::Fdd {
        return None;
    }
    let (antenna_ports, mib, pss_start, _) = pbch?.first_confirmation()?;
    if mib.downlink_resource_blocks() != 6 {
        return None;
    }
    let pss_offset = if extended_cp { 800 } else { 822 };
    let mut frame_start = i64::try_from(pss_start).ok()? - pss_offset;
    let mut sfn = i64::from(mib.system_frame_number());
    let frame_samples = FRAME_CHANNEL_SAMPLES as i64;
    while frame_start >= frame_samples {
        frame_start -= frame_samples;
        sfn = (sfn + 1023) % 1024;
    }
    while frame_start < 0 {
        frame_start += frame_samples;
        sfn = (sfn + 1) % 1024;
    }
    while (frame_start as usize) + FRAME_CHANNEL_SAMPLES <= channelized.len() {
        if sfn % 2 == 0 {
            let subframe_start = frame_start as usize + 5 * SUBFRAME_CHANNEL_SAMPLES;
            if let Some(evidence) = sib1::decode_subframe(
                channelized,
                1_920_000.0,
                -540_000.0,
                subframe_start as f64,
                physical_cell_id,
                antenna_ports,
                sib1::phich_groups(6, mib.phich_resource_index(), extended_cp),
                mib.phich_extended_duration(),
                sfn as usize,
                extended_cp,
                false,
                6,
            ) {
                return Some(evidence);
            }
        }
        frame_start += frame_samples;
        sfn = (sfn + 1) % 1024;
    }
    None
}

fn search_system_information(
    channelized: &[Complex32],
    physical_cell_id: u16,
    duplex: bands::Duplex,
    extended_cp: bool,
    pbch: Option<&pbch::Evidence>,
    sib1_evidence: Option<&sib1::Sib1Evidence>,
    stop: &AtomicBool,
) -> Vec<sib1::SystemInformationEvidence> {
    if duplex != bands::Duplex::Fdd {
        return Vec::new();
    }
    let (Some((antenna_ports, mib, pss_start, _)), Some(sib1_evidence)) = (
        pbch.and_then(pbch::Evidence::first_confirmation),
        sib1_evidence,
    ) else {
        return Vec::new();
    };
    if mib.downlink_resource_blocks() != 6 {
        return Vec::new();
    }
    let pss_offset = if extended_cp { 800 } else { 822 };
    let frame_start = pss_start as f64 - pss_offset as f64;
    let groups = [sib1::phich_groups(
        6,
        mib.phich_resource_index(),
        extended_cp,
    )];
    sib1::search_system_information_on_grid(
        channelized,
        1_920_000.0,
        -540_000.0,
        physical_cell_id,
        antenna_ports,
        &groups,
        mib.phich_extended_duration(),
        frame_start,
        i64::from(mib.system_frame_number()),
        false,
        extended_cp,
        6,
        &sib1_evidence.sib1,
        stop,
    )
}

fn paging_subframes(pcch: Option<si::PcchConfig>, duplex_tdd: bool, sfn: i64) -> Vec<usize> {
    let Some(pcch) = pcch else {
        return if duplex_tdd {
            vec![0, 1, 5, 6]
        } else {
            vec![0, 4, 5, 9]
        };
    };
    let cycle_frames = i64::from(pcch.default_paging_cycle_frames);
    let (ratio_numerator, ratio_denominator) = match pcch.n_b_index {
        0 => (4, 1),
        1 => (2, 1),
        2 => (1, 1),
        3 => (1, 2),
        4 => (1, 4),
        5 => (1, 8),
        6 => (1, 16),
        7 => (1, 32),
        _ => return Vec::new(),
    };
    let paging_frame_step = if ratio_numerator >= ratio_denominator {
        1
    } else {
        ratio_denominator / ratio_numerator
    };
    if sfn.rem_euclid(cycle_frames) % paging_frame_step != 0 {
        return Vec::new();
    }
    let paging_occasions_per_frame = if ratio_numerator > ratio_denominator {
        ratio_numerator / ratio_denominator
    } else {
        1
    };
    match (duplex_tdd, paging_occasions_per_frame) {
        (false, 1) => vec![9],
        (false, 2) => vec![4, 9],
        (false, _) => vec![0, 4, 5, 9],
        (true, 1) => vec![0],
        (true, 2) => vec![0, 5],
        (true, _) => vec![0, 1, 5, 6],
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "physical-layer inputs are distinct quantities"
)]
fn search_paging_on_grid(
    samples: &[Complex32],
    sample_rate_hz: f32,
    first_tone_hz: f64,
    mut downlink: sib1::Downlink,
    phich_group_candidates: &[usize],
    first_frame_start: f64,
    first_sfn: i64,
    pcch_config: Option<si::PcchConfig>,
    tdd_assignment: Option<u8>,
    stop: &AtomicBool,
) -> Activity {
    let mut activity = Activity::default();
    let frame_samples = f64::from(sample_rate_hz) / 100.0;
    let subframe_samples = frame_samples / 10.0;
    // Include full subframes in the initial and final partial radio frames.
    let frame_delta = (-first_frame_start / frame_samples).floor();
    let mut frame_start = first_frame_start + frame_delta * frame_samples;
    let mut sfn = (first_sfn + frame_delta as i64).rem_euclid(1024);
    let max_ra_rnti = if downlink.duplex_tdd { 60 } else { 10 };
    let mut rntis: Vec<u16> = (1..=max_ra_rnti).collect();
    rntis.push(0xfffe);
    while frame_start < samples.len() as f64 {
        let occasions = paging_subframes(pcch_config, downlink.duplex_tdd, sfn);
        for subframe in 0..10 {
            if stop.load(Ordering::Relaxed) {
                return activity;
            }
            if downlink.duplex_tdd
                && !tdd_assignment.map_or(subframe == 0 || subframe == 5, |assignment| {
                    sib1::tdd_is_downlink_subframe(usize::from(assignment), subframe)
                })
            {
                continue;
            }
            let start = frame_start + subframe as f64 * subframe_samples;
            if start < 0.0 || start >= samples.len() as f64 {
                continue;
            }
            let Some(grid) = downlink.grid(samples, sample_rate_hz, first_tone_hz, start, subframe)
            else {
                continue;
            };
            let search_paging = occasions.contains(&subframe);
            let searched_rntis = if search_paging {
                &rntis[..]
            } else {
                &rntis[..usize::from(max_ra_rnti)]
            };
            let mut seen = std::collections::BTreeSet::new();
            let mut checked = false;
            for &groups in phich_group_candidates {
                downlink.phich_group_count = groups;
                let Some(blocks) = downlink.transports(&grid, subframe, searched_rntis, &[0])
                else {
                    continue;
                };
                checked = true;
                for block in blocks {
                    let sib1::Transport {
                        dci: grant,
                        bytes,
                        rnti,
                        ..
                    } = block;
                    if !seen.insert((grant.first_cce, rnti)) {
                        continue;
                    }
                    if rnti == 0xfffe {
                        if let Some(summary) = paging::parse(&bytes) {
                            activity.paging.push(PagingOccurrence {
                                system_frame_number: sfn as u16,
                                subframe: subframe as u8,
                                summary,
                            });
                        }
                    } else if let Some(summary) = rar::parse(&bytes)
                        && !summary.entries.is_empty()
                    {
                        activity.rar.push(RarOccurrence {
                            system_frame_number: sfn as u16,
                            subframe: subframe as u8,
                            ra_rnti: rnti,
                            summary,
                        });
                    }
                }
            }
            if checked {
                activity.activity_coverage.rar_checked_us += 1_000;
                if search_paging {
                    activity.activity_coverage.paging_checked_us += 1_000;
                }
            }
        }
        frame_start += frame_samples;
        sfn = (sfn + 1) % 1024;
    }
    activity
}

fn search_paging(
    channelized: &[Complex32],
    physical_cell_id: u16,
    duplex: bands::Duplex,
    extended_cp: bool,
    pbch: Option<&pbch::Evidence>,
    pcch_config: Option<si::PcchConfig>,
    stop: &AtomicBool,
) -> Activity {
    if duplex != bands::Duplex::Fdd {
        return Activity::default();
    }
    let Some((antenna_ports, mib, pss_start, _)) =
        pbch.and_then(pbch::Evidence::first_confirmation)
    else {
        return Activity::default();
    };
    if mib.downlink_resource_blocks() != 6 {
        return Activity::default();
    }
    let pss_offset = if extended_cp { 800 } else { 822 };
    let frame_start = pss_start as f64 - pss_offset as f64;
    let groups = sib1::phich_groups(6, mib.phich_resource_index(), extended_cp);
    let downlink = sib1::Downlink {
        pci: physical_cell_id,
        antenna_ports,
        phich_group_count: groups,
        phich_extended_duration: mib.phich_extended_duration(),
        extended_cp,
        duplex_tdd: false,
        resource_blocks: 6,
    };
    search_paging_on_grid(
        channelized,
        1_920_000.0,
        -540_000.0,
        downlink,
        &[groups],
        frame_start,
        i64::from(mib.system_frame_number()),
        pcch_config,
        None,
        stop,
    )
}

fn fill_wideband_broadcast(
    cells: &mut [Cell],
    raw: &[Complex32],
    carrier_offset_hz: f64,
    fill_paging: bool,
    fill_system_information: bool,
    stop: &AtomicBool,
) {
    for cell in cells {
        let need_sib1 = cell.sib1.is_none();
        let need_paging = fill_paging && cell.activity.activity_coverage.is_empty();
        let need_system_information = fill_system_information && cell.system_information.is_empty();
        if !need_sib1 && !need_paging && !need_system_information {
            continue;
        }
        let Some(pbch) = cell.pbch.as_ref() else {
            continue;
        };
        let Some((antenna_ports, mib, pss_start, cfo_hz)) = pbch.first_confirmation() else {
            continue;
        };
        let resource_blocks = usize::from(mib.downlink_resource_blocks());
        if resource_blocks == 6
            && cell.duplex == bands::Duplex::Fdd
            && !need_paging
            && !need_system_information
        {
            continue;
        }
        let pss_input = (pss_start + 1) as f64
            * (f64::from(SAMPLE_RATE) / f64::from(LteSyncChannel::OUTPUT_RATE_HZ))
            - 1.0
            - LteSyncChannel::DELAY_INPUT_SAMPLES as f64;
        if need_sib1 {
            cell.sib1 = sib1::search_raw(
                raw,
                SAMPLE_RATE as f32,
                carrier_offset_hz + f64::from(cfo_hz),
                cell.physical_cell_id,
                antenna_ports,
                mib.phich_resource_index(),
                mib.phich_extended_duration(),
                pss_input,
                mib.system_frame_number(),
                cell.duplex == bands::Duplex::Tdd,
                cell.cyclic_prefix == CyclicPrefix::Extended,
                resource_blocks,
            );
        }
        if need_paging || need_system_information {
            let extended = cell.cyclic_prefix == CyclicPrefix::Extended;
            let ratio = f64::from(SAMPLE_RATE) / f64::from(LteSyncChannel::OUTPUT_RATE_HZ);
            let frame_grid = if cell.duplex == bands::Duplex::Tdd {
                let offset = if extended { 352.0 } else { 284.0 };
                pss_start as f64 - offset - SUBFRAME_CHANNEL_SAMPLES as f64
            } else {
                pss_start as f64 - if extended { 800.0 } else { 822.0 }
            };
            let frame_raw =
                (frame_grid + 1.0) * ratio - 1.0 - LteSyncChannel::DELAY_INPUT_SAMPLES as f64;
            let first_tone =
                carrier_offset_hz + f64::from(cfo_hz) - (resource_blocks * 6) as f64 * 15_000.0;
            let base_groups =
                sib1::phich_groups(resource_blocks, mib.phich_resource_index(), extended);
            let group_candidates: Vec<usize> = if cell.duplex == bands::Duplex::Tdd {
                let mut values = vec![0, base_groups, 2 * base_groups];
                values.sort_unstable();
                values.dedup();
                values
            } else {
                vec![base_groups]
            };
            if need_system_information && let Some(sib1_evidence) = cell.sib1.as_ref() {
                cell.system_information = sib1::search_system_information_on_grid(
                    raw,
                    SAMPLE_RATE as f32,
                    first_tone,
                    cell.physical_cell_id,
                    antenna_ports,
                    &group_candidates,
                    mib.phich_extended_duration(),
                    frame_raw,
                    i64::from(mib.system_frame_number()),
                    cell.duplex == bands::Duplex::Tdd,
                    extended,
                    resource_blocks,
                    &sib1_evidence.sib1,
                    stop,
                );
            }
            if need_paging {
                let pcch = pcch_config(&cell.system_information);
                let downlink = sib1::Downlink {
                    pci: cell.physical_cell_id,
                    antenna_ports,
                    phich_group_count: base_groups,
                    phich_extended_duration: mib.phich_extended_duration(),
                    extended_cp: extended,
                    duplex_tdd: cell.duplex == bands::Duplex::Tdd,
                    resource_blocks,
                };
                cell.activity = search_paging_on_grid(
                    raw,
                    SAMPLE_RATE as f32,
                    first_tone,
                    downlink,
                    &group_candidates,
                    frame_raw,
                    i64::from(mib.system_frame_number()),
                    pcch,
                    cell.sib1
                        .as_ref()
                        .and_then(|evidence| evidence.sib1.tdd_subframe_assignment),
                    stop,
                );
            }
        }
    }
}

struct Replayer {
    searcher: pss::Searcher,
    matcher: sss::Matcher,
    pbch: Option<pbch::Decoder>,
    decode_sib1: bool,
    decode_paging: bool,
    decode_system_information: bool,
}

impl Replayer {
    fn with_paging(mut self, decode_paging: bool) -> Self {
        self.decode_paging = decode_paging;
        if decode_paging && self.pbch.is_none() {
            self.pbch = Some(pbch::Decoder::new());
        }
        self
    }

    fn with_system_information(mut self, decode_system_information: bool) -> Self {
        self.decode_system_information = decode_system_information;
        if decode_system_information {
            self.decode_sib1 = true;
            if self.pbch.is_none() {
                self.pbch = Some(pbch::Decoder::new());
            }
        }
        self
    }

    fn with_sib1(decode_pbch: bool, decode_sib1: bool) -> Self {
        Self {
            searcher: pss::Searcher::new(),
            matcher: sss::Matcher::new(),
            pbch: (decode_pbch || decode_sib1).then(pbch::Decoder::new),
            decode_sib1,
            decode_paging: false,
            decode_system_information: false,
        }
    }

    fn analyze(&mut self, channelized: &[Complex32], stop: &AtomicBool) -> Result<ChannelEvidence> {
        check_stop(stop)?;
        let search = self.searcher.search(channelized);
        let mut by_cell = BTreeMap::<(u16, sss::SyncGrid), Vec<Observation>>::new();
        let mut sss_matches = 0;
        for peak in &search.peaks {
            check_stop(stop)?;
            if let Some(found) = self.matcher.detect(channelized, peak) {
                sss_matches += 1;
                by_cell
                    .entry((found.cell_id, found.grid))
                    .or_default()
                    .push(Observation {
                        pss_start_channel_sample: peak.start,
                        subframe: found.subframe,
                        pss_score: peak.score,
                        sss_score: found.score,
                        carrier_offset_hz: peak.carrier_offset * 15_000.0,
                    });
            }
        }

        let mut cells = Vec::new();
        for ((physical_cell_id, grid), all_observations) in by_cell {
            let observations = best_run(all_observations.clone());
            if observations.is_empty() {
                continue;
            }
            let alternate_sync_run = alternate_sync_run(&all_observations, &observations);
            let duplex = grid.duplex();
            let extended_cp = grid.extended_cp();
            let pbch = self
                .pbch
                .as_mut()
                .map(|decoder| {
                    decoder.examine(
                        channelized,
                        physical_cell_id,
                        &observations,
                        duplex,
                        extended_cp,
                        stop,
                    )
                })
                .transpose()?;
            let measurements = Measurements::from_observations(&observations);
            let sib1 = self
                .decode_sib1
                .then(|| {
                    search_sib1(
                        channelized,
                        physical_cell_id,
                        duplex,
                        extended_cp,
                        pbch.as_ref(),
                    )
                })
                .flatten();
            let system_information = if self.decode_system_information {
                search_system_information(
                    channelized,
                    physical_cell_id,
                    duplex,
                    extended_cp,
                    pbch.as_ref(),
                    sib1.as_ref(),
                    stop,
                )
            } else {
                Vec::new()
            };
            let activity = if self.decode_paging {
                search_paging(
                    channelized,
                    physical_cell_id,
                    duplex,
                    extended_cp,
                    pbch.as_ref(),
                    pcch_config(&system_information),
                    stop,
                )
            } else {
                Activity::default()
            };
            let tdd_activity = tdd_activity(channelized, &observations, duplex, extended_cp);
            cells.push(Cell {
                physical_cell_id,
                duplex,
                cyclic_prefix: if extended_cp {
                    CyclicPrefix::Extended
                } else {
                    CyclicPrefix::Normal
                },
                longest_sync_run: observations.len(),
                measurements,
                differential_fingerprint: None,
                observations,
                tdd_activity,
                alternate_sync_run,
                pbch,
                sib1,
                system_information,
                activity,
            });
        }
        let fingerprints = differential_fingerprints(
            &cells
                .iter()
                .map(|cell| (cell.physical_cell_id, cell.measurements))
                .collect::<Vec<_>>(),
        );
        for (cell, fingerprint) in cells.iter_mut().zip(fingerprints) {
            cell.differential_fingerprint = fingerprint;
        }
        Ok(ChannelEvidence {
            pss_candidates: search.peaks.len(),
            omitted_pss_candidates: search.omitted_peaks,
            sss_matches,
            cells,
        })
    }
}

/// Verify repeated LTE broadcast synchronization in one channel.
///
/// # Errors
/// Rejects invalid channel geometry, incomplete or invalid IQ, changed input,
/// interruption, and publication failures.
pub(crate) fn identify(root: &Path, args: Args, stop: &AtomicBool) -> Result<()> {
    check_stop(stop)?;
    check_channel(args.center_hz, args.channel_hz)?;
    let mut channel = LteSyncChannel::new(args.channel_hz as f64 - args.center_hz as f64)?;
    let mut capture = Capture::open(root.join(args.input))?;
    let analyzed_samples = capture.samples.min(args.max_samples);
    let mut channelized = Vec::with_capacity(channelized_count(analyzed_samples));
    let retain_raw = args.lte_sib1 || args.lte_paging || args.lte_system_information;
    let mut raw: Vec<Complex32> = if retain_raw {
        Vec::with_capacity(analyzed_samples as usize)
    } else {
        Vec::new()
    };
    let analyzed_iq_sha256 =
        receiver::read_q11_prefix(&mut capture.input, analyzed_samples, stop, |sample, _| {
            if retain_raw {
                raw.push(Complex32::new(f32::from(sample.i), f32::from(sample.q)));
            }
            if let Some(iq) = channel.push(sample) {
                channelized.push(Complex32::new(iq.i as f32, iq.q as f32));
            }
            Ok(())
        })?;
    let mut evidence = Replayer::with_sib1(args.lte_pbch, args.lte_sib1)
        .with_paging(args.lte_paging)
        .with_system_information(args.lte_system_information)
        .analyze(&channelized, stop)?;
    if retain_raw {
        fill_wideband_broadcast(
            &mut evidence.cells,
            &raw,
            args.channel_hz as f64 - args.center_hz as f64,
            args.lte_paging,
            args.lte_system_information,
            stop,
        );
    }
    let report = Report {
        schema_version: 1,
        operation: "identify_lte_in_saved_iq",
        sample_format: "SC16_Q11_LE",
        center_frequency_hz: args.center_hz,
        channel_frequency_hz: args.channel_hz,
        frequency_contexts: bands::downlink_contexts(args.channel_hz),
        sample_rate_hz: SAMPLE_RATE,
        channel_sample_rate_hz: LteSyncChannel::OUTPUT_RATE_HZ,
        channel_filter_delay_input_samples: LteSyncChannel::DELAY_INPUT_SAMPLES,
        source_samples: capture.samples,
        analyzed_samples,
        analyzed_iq_sha256,
        channelized_samples: channelized.len(),
        pss_candidates: evidence.pss_candidates,
        omitted_pss_candidates: evidence.omitted_pss_candidates,
        sss_matches: evidence.sss_matches,
        minimum_sync_run: MIN_REPEAT_COUNT,
        repeat_tolerance_channel_samples: REPEAT_TOLERANCE_SAMPLES,
        system_information_reports: args.lte_system_information.then(|| {
            evidence
                .cells
                .iter()
                .map(|cell| cell.system_information_count())
                .sum()
        }),
        pbch_cell_reports: (args.lte_pbch || args.lte_sib1 || args.lte_system_information).then(
            || {
                evidence
                    .cells
                    .iter()
                    .filter(|cell| cell.pbch_confirmed())
                    .count()
            },
        ),
        cells: evidence.cells,
    };
    let output = root.join(args.output);
    private_output::publish_json_file(&output, &report, || {
        capture.verify()?;
        check_stop(stop)
    })?;
    println!(
        "Verified {} LTE cells. Output: {}",
        report.cells.len(),
        output.display()
    );
    if let Some(count) = report.pbch_cell_reports {
        println!("Validated public LTE broadcast information for {count} cell reports.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sync(start: usize, subframe: u8) -> Observation {
        Observation {
            pss_start_channel_sample: start,
            subframe,
            pss_score: 1.0,
            sss_score: 1.0,
            carrier_offset_hz: 0.0,
        }
    }

    #[test]
    fn measurements_summarize_scores_carrier_offset_and_timing_drift() {
        let mut observations = [
            sync(100, 0),
            sync(100 + REPEAT_CHANNEL_SAMPLES + 1, 5),
            sync(100 + 2 * REPEAT_CHANNEL_SAMPLES + 2, 0),
        ];
        observations[0].pss_score = 0.5;
        observations[1].pss_score = 0.9;
        observations[2].pss_score = 0.7;
        observations[0].sss_score = 0.6;
        observations[1].sss_score = 0.8;
        observations[2].sss_score = 1.0;
        observations[0].carrier_offset_hz = -7500.0;
        observations[2].carrier_offset_hz = 7500.0;
        let measurements = Measurements::from_observations(&observations);
        assert_eq!(measurements.strongest_pss_score, 0.9);
        assert_eq!(measurements.strongest_sss_score, 1.0);
        assert!((measurements.mean_pss_score - 0.7).abs() < 1e-6);
        assert_eq!(measurements.mean_carrier_offset_hz, 0.0);
        assert_eq!(measurements.min_carrier_offset_hz, -7500.0);
        assert_eq!(measurements.max_carrier_offset_hz, 7500.0);
        assert!((measurements.timing_drift_ppm - 104.166_666_7).abs() < 0.001);
        assert!(measurements.max_timing_residual_channel_samples < 1e-9);
    }

    #[test]
    fn tdd_activity_aligns_power_to_the_frame_clock() {
        let mut channelized = vec![Complex32::new(0.1, 0.0); 3 * FRAME_CHANNEL_SAMPLES];
        for frame in 0..3 {
            let begin = frame * FRAME_CHANNEL_SAMPLES + 2 * SUBFRAME_CHANNEL_SAMPLES;
            channelized[begin..begin + SUBFRAME_CHANNEL_SAMPLES].fill(Complex32::new(1.0, 0.0));
        }
        let observation = Observation {
            pss_start_channel_sample: SUBFRAME_CHANNEL_SAMPLES + 284,
            subframe: 0,
            pss_score: 1.0,
            sss_score: 1.0,
            carrier_offset_hz: 0.0,
        };
        let activity =
            tdd_activity(&channelized, &[observation], bands::Duplex::Tdd, false).unwrap();
        assert_eq!(activity.frames_observed, 3);
        assert!(activity.subframe_power_db_relative[2] > 19.0);
        assert!(activity.subframe_power_db_relative[0].abs() < 0.01);
        assert!(tdd_activity(&channelized, &[observation], bands::Duplex::Fdd, false).is_none());
    }

    #[test]
    fn differential_fingerprint_cancels_common_clock_error() {
        let reference = Measurements {
            strongest_pss_score: 0.9,
            strongest_sss_score: 0.9,
            mean_pss_score: 0.9,
            mean_sss_score: 0.9,
            mean_carrier_offset_hz: 1000.0,
            min_carrier_offset_hz: 1000.0,
            max_carrier_offset_hz: 1000.0,
            timing_drift_ppm: 5.0,
            max_timing_residual_channel_samples: 0.0,
        };
        let other = Measurements {
            mean_carrier_offset_hz: 1250.0,
            timing_drift_ppm: 5.5,
            ..reference
        };
        let fingerprints = differential_fingerprints(&[(10, reference), (20, other)]);
        assert_eq!(fingerprints[0], None);
        let fingerprint = fingerprints[1].unwrap();
        assert_eq!(fingerprint.reference_physical_cell_id, 10);
        assert_eq!(fingerprint.cfo_offset_hz, 250.0);
        assert!((fingerprint.timing_drift_offset_ppm - 0.5).abs() < 1e-9);
        assert!(differential_fingerprints(&[(10, reference)])[0].is_none());
    }

    #[test]
    fn reports_a_second_timing_comb_for_the_same_cell() {
        let primary = [
            sync(100, 0),
            sync(100 + REPEAT_CHANNEL_SAMPLES, 5),
            sync(100 + 2 * REPEAT_CHANNEL_SAMPLES, 0),
        ];
        let alternate = [
            sync(500, 0),
            sync(500 + REPEAT_CHANNEL_SAMPLES, 5),
            sync(500 + 2 * REPEAT_CHANNEL_SAMPLES, 0),
        ];
        let all: Vec<_> = primary.iter().chain(&alternate).copied().collect();
        let found = alternate_sync_run(&all, &primary).unwrap();
        assert_eq!(found.longest_sync_run, 3);
        assert_eq!(found.timing_offset_channel_samples, 400);
        assert!(alternate_sync_run(&primary, &primary).is_none());
    }

    #[test]
    fn pcch_config_gates_paging_frames_and_subframes() {
        let pcch = si::PcchConfig {
            default_paging_cycle_frames: 64,
            n_b_index: 2, // nB = T: every frame is a paging frame, Ns = 1
        };
        assert_eq!(paging_subframes(Some(pcch), false, 65), vec![9]);
        assert_eq!(paging_subframes(Some(pcch), true, 65), vec![0]);

        let sparse = si::PcchConfig {
            default_paging_cycle_frames: 64,
            n_b_index: 3, // nB = T/2: only even positions in the cycle
        };
        assert_eq!(paging_subframes(Some(sparse), false, 64), vec![9]);
        assert!(paging_subframes(Some(sparse), false, 65).is_empty());

        let dense = si::PcchConfig {
            default_paging_cycle_frames: 32,
            n_b_index: 0, // nB = 4T: Ns = 4
        };
        assert_eq!(paging_subframes(Some(dense), false, 0), vec![0, 4, 5, 9]);
        assert_eq!(paging_subframes(Some(dense), true, 0), vec![0, 1, 5, 6]);
        assert_eq!(paging_subframes(None, true, 0), vec![0, 1, 5, 6]);
    }

    #[test]
    fn requires_three_alternating_hits_at_successive_half_frames() {
        let first = sync(100, 0);
        let second = sync(100 + REPEAT_CHANNEL_SAMPLES - 3, 5);
        let third = sync(100 + 2 * REPEAT_CHANNEL_SAMPLES, 0);
        assert!(best_run(vec![first, second]).is_empty());
        assert!(best_run(vec![first, sync(second.pss_start_channel_sample, 0), third]).is_empty());
        assert!(
            best_run(vec![
                first,
                second,
                sync(third.pss_start_channel_sample + 7, 0)
            ])
            .is_empty()
        );
        let run = best_run(vec![
            third,
            sync(103 + REPEAT_CHANNEL_SAMPLES, 0),
            first,
            second,
        ]);
        assert_eq!(
            run.iter()
                .map(|hit| hit.pss_start_channel_sample)
                .collect::<Vec<_>>(),
            [
                first.pss_start_channel_sample,
                second.pss_start_channel_sample,
                third.pss_start_channel_sample
            ]
        );
    }
}
