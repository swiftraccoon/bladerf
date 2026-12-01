//! Identify repeated 5G NR downlink synchronization from saved IQ.

pub(crate) mod bands;
mod batch;
mod channel;
mod coreset;
mod ldpc;
mod mac_rar;
mod paging_uper;
mod pbch;
mod polar;
mod pss;
pub(crate) mod raster;
mod si;
mod sib1;
mod sib1_uper;
mod sss;

use std::collections::BTreeMap;
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, ensure};
use rustfft::num_complex::Complex32;
use serde::Serialize;

use crate::{
    MAX_CENTER_HZ, MAX_SAMPLES, MIN_CENTER_HZ, SAMPLE_RATE, file_pin, private_output, receiver,
};

pub(crate) const MAX_PREFIX_SAMPLES: u64 = 4_000_000;
pub(crate) const MIN_DWELL_SAMPLES: u64 = 120_000;
pub(crate) const MAX_PROFILE_COUNT: usize = 16;
pub(crate) const MAX_DWELL_CHANNEL_SAMPLES: u64 = 8_000_000;
pub(crate) use self::pbch::MAX_OBSERVATIONS as PBCH_MAX_OBSERVATIONS;
const IQ_SAMPLE_BYTES: u64 = 4;
// TS 38.331 v17.1.0, ServingCellConfigCommon, ssb-PeriodicityServingCell.
const SPACINGS_MS: [u32; 6] = [5, 10, 20, 40, 80, 160];
const SPACING_TOLERANCE_SAMPLES: usize = 8;

/// An SS raster reference and synchronization block subcarrier spacing.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub(crate) struct Profile {
    ss_ref_hz: u64,
    subcarrier_spacing_hz: u32,
}

impl Profile {
    /// Parse `SS_REF_HZ:SCS_KHZ`, with SCS 15 or 30.
    pub(crate) fn parse(value: &str) -> Result<Self> {
        let (reference, spacing) = value
            .split_once(':')
            .context("expected SS_REF_HZ:SCS_KHZ")?;
        let ss_ref_hz = reference
            .parse()
            .context("invalid NR synchronization frequency")?;
        let subcarrier_spacing_hz = match spacing {
            "15" => 15_000,
            "30" => 30_000,
            _ => anyhow::bail!("NR synchronization requires 15 or 30 kHz spacing"),
        };
        ensure!(
            (MIN_CENTER_HZ..=MAX_CENTER_HZ).contains(&ss_ref_hz),
            "NR frequency is outside the supported tuning range"
        );
        Ok(Self {
            ss_ref_hz,
            subcarrier_spacing_hz,
        })
    }

    /// Require PSS and SSS, with carrier-offset margin, in one guarded sideband.
    pub(crate) fn covered_by(self, center_hz: u64) -> bool {
        self.sideband_covers(center_hz, false)
    }

    /// Return half-open RF bounds with margin for carrier offset.
    ///
    /// Include the full SS/PBCH block when broadcast verification is enabled.
    pub(crate) fn guarded_frequency_range(self, include_pbch: bool) -> Range<u64> {
        let (low_bins, high_bins) = if include_pbch { (121, 120) } else { (65, 64) };
        let spacing = u64::from(self.subcarrier_spacing_hz);
        self.ss_ref_hz - low_bins * spacing..self.ss_ref_hz + high_bins * spacing
    }

    fn sideband_covers(self, center_hz: u64, include_pbch: bool) -> bool {
        let range = self.guarded_frequency_range(include_pbch);
        crate::sweep::plan::observed_bands(center_hz, 0)
            .iter()
            .any(|span| span.contains_interval(range.start, range.end))
    }

    pub(crate) fn channelized_count(self, samples: u64) -> usize {
        channel::output_count(samples, self.subcarrier_spacing_hz)
    }

    /// Synchronization raster reference position in hertz.
    pub(crate) fn ss_ref_hz(self) -> u64 {
        self.ss_ref_hz
    }

    fn sample_rate(self) -> u32 {
        self.subcarrier_spacing_hz * pss::SYMBOL_SAMPLES as u32
    }

    fn channelizer(self, center_hz: u64) -> Result<channel::Channelizer> {
        let offset = self.ss_ref_hz as f64 - center_hz as f64;
        channel::Channelizer::new(offset, self.subcarrier_spacing_hz)
    }
}

fn check_stop(stop: &AtomicBool) -> Result<()> {
    ensure!(
        !stop.load(Ordering::Relaxed),
        "NR synchronization replay interrupted"
    );
    Ok(())
}

#[derive(Clone, Copy, Serialize)]
struct Observation {
    pss_start_channel_sample: usize,
    pss_score: f32,
    sss_score: f32,
    carrier_offset_hz: f32,
}

/// Bounded summary of the admitted repeated synchronization observations.
/// Timing is measured against the fitted matched-spacing comb; drift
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
    fn from_observations(observations: &[Observation], nominal_spacing_samples: usize) -> Self {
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
        let nominal = nominal_spacing_samples as f64;
        let slope = if denominator > 0.0 {
            numerator / denominator
        } else {
            nominal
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
            timing_drift_ppm: (slope / nominal - 1.0) * 1_000_000.0,
            max_timing_residual_channel_samples,
        }
    }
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

#[derive(Serialize)]
struct Cell {
    physical_cell_id: u16,
    matched_spacing_ms: u32,
    measurements: Measurements,
    #[serde(skip_serializing_if = "Option::is_none")]
    differential_fingerprint: Option<DifferentialFingerprint>,
    observations: Vec<Observation>,
}

fn repeated_run(observations: &[Observation], spacing: usize) -> Vec<Observation> {
    let mut links: Vec<(usize, Option<usize>)> = Vec::with_capacity(observations.len());
    for (index, current) in observations.iter().enumerate() {
        let start = current.pss_start_channel_sample;
        let previous = start
            .checked_sub(spacing - SPACING_TOLERANCE_SAMPLES)
            .and_then(|latest| {
                let earlier = &observations[..index];
                let earliest = start.saturating_sub(spacing + SPACING_TOLERANCE_SAMPLES);
                let low = earlier.partition_point(|item| item.pss_start_channel_sample < earliest);
                let high = earlier.partition_point(|item| item.pss_start_channel_sample <= latest);
                (low..high).max_by_key(|&candidate| links[candidate].0)
            });
        links.push((previous.map_or(1, |prior| links[prior].0 + 1), previous));
    }
    let mut run = Vec::new();
    if let Some((index, (length, _))) = links.iter().enumerate().max_by_key(|(_, value)| value.0)
        && *length >= 2
    {
        let mut next = Some(index);
        while let Some(index) = next {
            run.push(observations[index]);
            next = links[index].1;
        }
        run.reverse();
    }
    run
}

#[derive(Serialize)]
pub(crate) struct ChannelEvidence {
    profile: Profile,
    frequency_contexts: Vec<bands::FrequencyContext>,
    channel_sample_rate_hz: u32,
    channelized_samples: usize,
    pss_candidates: usize,
    omitted_pss_candidates: usize,
    sss_matches: usize,
    cells: Vec<Cell>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pbch: Option<pbch::Evidence>,
}

impl ChannelEvidence {
    pub(crate) fn cell_count(&self) -> usize {
        self.cells.len()
    }
}

#[derive(Serialize)]
pub(crate) struct Evidence {
    analyzed_iq_sha256: String,
    channel_filter_delay_input_samples: usize,
    channels: Vec<ChannelEvidence>,
}

impl Evidence {
    pub(crate) fn cell_count(&self) -> usize {
        self.channels.iter().map(ChannelEvidence::cell_count).sum()
    }

    pub(crate) fn pbch_count(&self) -> usize {
        self.channels
            .iter()
            .filter_map(|channel| channel.pbch.as_ref())
            .map(pbch::Evidence::frame_count)
            .sum()
    }

    pub(crate) fn paging_count(&self) -> usize {
        self.channels
            .iter()
            .filter_map(|channel| channel.pbch.as_ref())
            .map(pbch::Evidence::paging_count)
            .sum()
    }

    pub(crate) fn rar_count(&self) -> usize {
        self.channels
            .iter()
            .filter_map(|channel| channel.pbch.as_ref())
            .map(pbch::Evidence::rar_count)
            .sum()
    }

    pub(crate) fn system_information_count(&self) -> usize {
        self.channels
            .iter()
            .filter_map(|channel| channel.pbch.as_ref())
            .map(pbch::Evidence::system_information_count)
            .sum()
    }

    pub(crate) fn sib1_count(&self) -> usize {
        self.channels
            .iter()
            .filter_map(|channel| channel.pbch.as_ref())
            .map(pbch::Evidence::sib1_count)
            .sum()
    }
}

/// Reuse matched templates and FFT workspaces across already planned dwells.
pub(crate) struct Replayer {
    pss: pss::Searcher,
    sss: sss::Matcher,
    decode_pbch: bool,
    decode_sib1: bool,
    decode_paging: bool,
    decode_system_information: bool,
}

impl Replayer {
    pub(crate) fn new() -> Self {
        Self {
            pss: pss::Searcher::new(),
            sss: sss::Matcher::new(),
            decode_pbch: false,
            decode_sib1: false,
            decode_paging: false,
            decode_system_information: false,
        }
    }

    pub(crate) fn with_pbch(mut self, decode_pbch: bool) -> Self {
        self.decode_pbch = decode_pbch;
        self
    }

    pub(crate) fn with_sib1(mut self, decode_sib1: bool) -> Self {
        self.decode_sib1 = decode_sib1;
        if decode_sib1 {
            self.decode_pbch = true;
        }
        self
    }

    pub(crate) fn with_paging(mut self, decode_paging: bool) -> Self {
        self.decode_paging = decode_paging;
        if decode_paging {
            self.decode_pbch = true;
            self.decode_sib1 = true;
        }
        self
    }

    pub(crate) fn with_system_information(mut self, decode_system_information: bool) -> Self {
        self.decode_system_information = decode_system_information;
        if decode_system_information {
            self.decode_pbch = true;
            self.decode_sib1 = true;
        }
        self
    }

    fn analyze(
        &mut self,
        profile: Profile,
        iq: &[Complex32],
        stop: &AtomicBool,
    ) -> Result<ChannelEvidence> {
        let search = self.pss.search(iq, stop)?;
        let mut by_cell = BTreeMap::<u16, Vec<Observation>>::new();
        let mut sss_matches = 0;
        for peak in &search.peaks {
            check_stop(stop)?;
            if let Some(found) = self.sss.detect(iq, peak) {
                sss_matches += 1;
                by_cell.entry(found.cell_id).or_default().push(Observation {
                    pss_start_channel_sample: peak.start,
                    pss_score: peak.score,
                    sss_score: found.score,
                    carrier_offset_hz: found.carrier_offset * profile.subcarrier_spacing_hz as f32,
                });
            }
        }
        let rate = profile.sample_rate();
        let mut cells = Vec::new();
        for (physical_cell_id, mut candidates) in by_cell {
            check_stop(stop)?;
            candidates.sort_unstable_by_key(|item| item.pss_start_channel_sample);
            let mut longest = Vec::new();
            let mut matched_spacing_ms = 0;
            let mut matched_spacing_samples = 0;
            for spacing in SPACINGS_MS {
                let spacing_samples = (rate / 1_000 * spacing) as usize;
                let run = repeated_run(&candidates, spacing_samples);
                if run.len() > longest.len() {
                    longest = run;
                    matched_spacing_ms = spacing;
                    matched_spacing_samples = spacing_samples;
                }
            }
            if !longest.is_empty() {
                let measurements =
                    Measurements::from_observations(&longest, matched_spacing_samples);
                cells.push(Cell {
                    physical_cell_id,
                    matched_spacing_ms,
                    measurements,
                    differential_fingerprint: None,
                    observations: longest,
                });
            }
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
            profile,
            frequency_contexts: bands::ss_frequency_contexts(profile.ss_ref_hz),
            channel_sample_rate_hz: rate,
            channelized_samples: iq.len(),
            pss_candidates: search.peaks.len(),
            omitted_pss_candidates: search.omitted_peaks,
            sss_matches,
            cells,
            pbch: None,
        })
    }

    /// Channelize all planned profiles in one original IQ pass and bind its digest.
    pub(crate) fn replay(
        &mut self,
        input: &mut dyn Read,
        center_hz: u64,
        samples: u64,
        profiles: &[Profile],
        stop: &AtomicBool,
    ) -> Result<Evidence> {
        if self.decode_pbch {
            return self.replay_buffered(input, center_hz, samples, profiles, stop);
        }
        check_stop(stop)?;
        let mut channels = profiles
            .iter()
            .map(|&profile| {
                Ok((
                    profile.channelizer(center_hz)?,
                    Vec::with_capacity(profile.channelized_count(samples)),
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let analyzed_iq_sha256 = receiver::read_q11_prefix(input, samples, stop, |sample, _| {
            for (channel, iq) in &mut channels {
                if let Some(sample) = channel.push(sample) {
                    iq.push(sample);
                }
            }
            Ok(())
        })?;
        let channels = channels
            .into_iter()
            .zip(profiles)
            .map(|((_, iq), &profile)| self.analyze(profile, &iq, stop))
            .collect::<Result<_>>()?;
        Ok(Evidence {
            analyzed_iq_sha256,
            channel_filter_delay_input_samples: channel::Channelizer::DELAY_INPUT_SAMPLES,
            channels,
        })
    }
}

/// Verify one NR SS reference in a saved 20 MSps capture.
#[derive(Debug, clap::Args)]
pub(crate) struct Args {
    /// Saved little-endian SC16 Q11 IQ.
    input: PathBuf,
    /// Observed acquisition center in hertz.
    #[arg(long)]
    center_hz: u64,
    /// Synchronization profile as SS_REF_HZ:SCS_KHZ.
    #[arg(long, value_parser = Profile::parse)]
    profile: Profile,
    /// Decode and CRC-check the public NR PBCH for repeated cells.
    #[arg(long)]
    nr_pbch: bool,
    /// Decode SIB1 for PBCH-confirmed NR cells.
    #[arg(long)]
    nr_sib1: bool,
    /// Blind-search count-only paging/RAR metadata (implies --nr-sib1).
    #[arg(long)]
    nr_paging: bool,
    /// Decode SIB1-scheduled later system information (implies --nr-sib1).
    #[arg(long)]
    nr_system_information: bool,
    /// Maximum original-rate samples analyzed from sample zero.
    #[arg(long, default_value_t = MAX_PREFIX_SAMPLES, value_parser = clap::value_parser!(u64).range(MIN_DWELL_SAMPLES..=MAX_PREFIX_SAMPLES))]
    max_samples: u64,
    /// New private JSON report file in an existing directory.
    #[arg(long)]
    output: PathBuf,
}

#[derive(Serialize)]
struct Report {
    schema_version: u32,
    operation: &'static str,
    sample_format: &'static str,
    center_frequency_hz: u64,
    sample_rate_hz: u32,
    source_samples: u64,
    analyzed_samples: u64,
    cell_reports: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pbch_reports: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system_information_reports: Option<usize>,
    #[serde(flatten)]
    evidence: Evidence,
}

/// Search for matching PSS and SSS that repeat at a supported spacing.
pub(crate) fn identify(root: &Path, args: Args, stop: &AtomicBool) -> Result<()> {
    check_stop(stop)?;
    let tolerance = receiver::ACQUISITION_CENTER_TOLERANCE_HZ;
    ensure!(
        (MIN_CENTER_HZ - tolerance..=MAX_CENTER_HZ + tolerance).contains(&args.center_hz)
            && args.profile.covered_by(args.center_hz),
        "NR synchronization signals must fit in one guarded receive sideband"
    );
    let path = root.join(args.input);
    let (mut input, bytes) = file_pin::open_regular(&path, MAX_SAMPLES * IQ_SAMPLE_BYTES)?;
    ensure!(
        bytes.is_multiple_of(IQ_SAMPLE_BYTES),
        "NR input requires complete I/Q pairs"
    );
    let stamp = input.metadata()?;
    ensure!(
        stamp.len() == bytes,
        "NR input extent changed after opening"
    );
    let source_samples = bytes / IQ_SAMPLE_BYTES;
    let analyzed_samples = source_samples.min(args.max_samples);
    ensure!(
        analyzed_samples >= MIN_DWELL_SAMPLES,
        "NR synchronization requires at least {MIN_DWELL_SAMPLES} samples"
    );
    let evidence = Replayer::new()
        .with_pbch(args.nr_pbch)
        .with_sib1(args.nr_sib1)
        .with_paging(args.nr_paging)
        .with_system_information(args.nr_system_information)
        .replay(
            &mut input,
            args.center_hz,
            analyzed_samples,
            &[args.profile],
            stop,
        )?;
    let report = Report {
        schema_version: 2,
        operation: "identify_nr_in_saved_iq",
        sample_format: "SC16_Q11_LE",
        center_frequency_hz: args.center_hz,
        sample_rate_hz: SAMPLE_RATE,
        source_samples,
        analyzed_samples,
        cell_reports: evidence.cell_count(),
        system_information_reports: args
            .nr_system_information
            .then(|| evidence.system_information_count()),
        pbch_reports: (args.nr_pbch
            || args.nr_sib1
            || args.nr_paging
            || args.nr_system_information)
            .then(|| evidence.pbch_count()),
        evidence,
    };
    let output = root.join(args.output);
    private_output::publish_json_file(&output, &report, || {
        let current = path.symlink_metadata()?;
        ensure!(
            current.is_file()
                && file_pin::same_file(&stamp, &current)
                && file_pin::same_file(&stamp, &input.metadata()?),
            "NR IQ input changed after admission"
        );
        check_stop(stop)
    })?;
    if let Some(count) = report.pbch_reports {
        println!("Verified {count} NR PBCH observations.");
    }
    println!(
        "Found {} repeated NR cell reports. Output: {}",
        report.cell_reports,
        output.display()
    );
    Ok(())
}
