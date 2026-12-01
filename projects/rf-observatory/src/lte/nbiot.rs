//! Identify NB-IoT FDD cells from repeated NPSS/NSSS and optionally MIB-NB.
//!
//! The sequences, placement, and cell-ID mapping follow 3GPP TS 36.211
//! §10.2.7. With `--nb-pbch`, a complete aligned NPBCH sub-block is also
//! demodulated and CRC-checked for MIB-NB.

use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use anyhow::{Context, Result, ensure};
use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use serde::Serialize;

mod npbch;
mod npdsch;
pub(super) mod sib1;

use super::pss::SYMBOL_SAMPLES;
use super::{Capture, check_channel, check_stop};
use crate::dsp::LteSyncChannel;
use crate::{SAMPLE_RATE, private_output, receiver};

const DEFAULT_ANALYSIS_SAMPLES: u64 = 2_000_000;
const MAX_ANALYSIS_SAMPLES: u64 = 60_000_000;
const SUBFRAME_SAMPLES: usize = 1920;
const FRAME_SAMPLES: usize = 10 * SUBFRAME_SAMPLES;
const SYMBOLS_PER_BLOCK: usize = 11;
const NPSS_TONES: usize = 11;
const NSSS_TONES: usize = 12;
const MIN_NPSS_SCORE: f32 = 0.14;
const MIN_NSSS_SCORE: f32 = 0.50;
const MIN_NSSS_SCORE_GAP: f32 = 0.08;
const MIN_REPEAT_COUNT: usize = 3;
const REPEAT_TOLERANCE_SAMPLES: i64 = 6;
const MAX_NPSS_PEAKS: usize = 4096;
const FFT_SIZE: usize = 4096;
const PEAK_RADIUS: usize = 16;

const NPSS_COVER: [f32; SYMBOLS_PER_BLOCK] =
    [1.0, 1.0, 1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0, -1.0, 1.0];
const NSSS_BASE: [i8; 32] = [
    1, -1, -1, 1, -1, 1, 1, -1, -1, 1, 1, -1, 1, -1, -1, 1, -1, 1, 1, -1, 1, -1, -1, 1, 1, -1, -1,
    1, -1, 1, 1, -1,
];
const NSSS_BLOCK_SIGNS: [[i8; 4]; 4] = [[1, 1, 1, 1], [1, 1, 1, 1], [1, -1, 1, -1], [1, -1, -1, 1]];
const CARRIER_OFFSETS: [f32; 3] = [0.0, -0.5, 0.5];

/// Select one candidate NB-IoT anchor carrier in saved 20 MSps IQ.
#[derive(Debug, clap::Args)]
pub(crate) struct Args {
    /// Saved little-endian SC16 Q11 IQ at 20 MSps.
    input: PathBuf,
    /// Actual acquisition center in hertz.
    #[arg(long)]
    center_hz: u64,
    /// Candidate NB-IoT anchor-carrier center in hertz.
    #[arg(long)]
    channel_hz: u64,
    /// Decode MIB-NB from a complete aligned NPBCH sub-block when present.
    #[arg(long)]
    nb_pbch: bool,
    /// Decode fixed-schedule SIB1-NB from NPDSCH (implies --nb-pbch).
    #[arg(long)]
    nb_sib1: bool,
    /// Maximum original-rate samples to analyze from sample zero.
    #[arg(long, default_value_t = DEFAULT_ANALYSIS_SAMPLES, value_parser = clap::value_parser!(u64).range(1..=MAX_ANALYSIS_SAMPLES))]
    max_samples: u64,
    /// New JSON report file in an existing directory.
    #[arg(long)]
    output: PathBuf,
}

fn npss_chip(symbol: usize, tone: usize) -> Complex32 {
    let phase = -PI * 5.0 * (tone * (tone + 1)) as f32 / 11.0;
    Complex32::from_polar(NPSS_COVER[symbol], phase)
}

fn nsss_sign(q: usize, m: usize) -> f32 {
    if q == 0 {
        1.0
    } else {
        f32::from(NSSS_BASE[m % 32] * NSSS_BLOCK_SIGNS[q][m / 32])
    }
}

fn symbol_useful_offsets() -> [usize; SYMBOLS_PER_BLOCK] {
    let mut offsets = [0; SYMBOLS_PER_BLOCK];
    let mut next = 0;
    for (index, offset) in offsets.iter_mut().enumerate() {
        *offset = next;
        // Symbol 7 starts the second slot and has the long normal CP.
        next += SYMBOL_SAMPLES + if index == 3 { 10 } else { 9 };
    }
    offsets
}

#[derive(Clone, Copy, Debug)]
struct NpssPeak {
    block_cp_start: usize,
    score: f32,
    carrier_offset: f32,
}

impl NpssPeak {
    fn useful_start(self) -> usize {
        self.block_cp_start + 9
    }
}

#[derive(Debug)]
struct NpssSearch {
    peaks: Vec<NpssPeak>,
    omitted_peaks: usize,
}

fn npss_template(inverse_symbol: &dyn Fft<f32>, scratch: &mut [Complex32]) -> Vec<Complex32> {
    let mut waveform = Vec::with_capacity(1508);
    for symbol in 0..SYMBOLS_PER_BLOCK {
        let mut spectrum = [Complex32::default(); SYMBOL_SAMPLES];
        for tone in 0..NPSS_TONES {
            let bin = (tone as i32 - 6).rem_euclid(SYMBOL_SAMPLES as i32) as usize;
            spectrum[bin] = npss_chip(symbol, tone);
        }
        inverse_symbol.process_with_scratch(&mut spectrum, scratch);
        let prefix = if symbol == 4 { 10 } else { 9 };
        waveform.extend_from_slice(&spectrum[SYMBOL_SAMPLES - prefix..]);
        waveform.extend_from_slice(&spectrum);
    }
    let energy = waveform.iter().map(Complex32::norm_sqr).sum::<f32>().sqrt();
    if energy > 0.0 {
        for sample in &mut waveform {
            *sample /= energy;
        }
    }
    waveform
}

fn normalization(block: &[Complex32], template_len: usize, weights: &mut [f32]) {
    let energy = |sample: &Complex32| f64::from(sample.norm_sqr());
    let floor = block.iter().map(energy).sum::<f64>() * 1e-10;
    let mut window_energy: f64 = block[..template_len].iter().map(energy).sum();
    let fft_scale = (FFT_SIZE * FFT_SIZE) as f64;
    for (index, weight) in weights.iter_mut().enumerate() {
        *weight = if window_energy > floor {
            (fft_scale * window_energy).recip() as f32
        } else {
            0.0
        };
        if let Some(next) = block.get(index + template_len) {
            window_energy += energy(next) - energy(&block[index]);
        }
    }
}

fn is_local_peak(scores: &[f32], index: usize) -> bool {
    let score = scores[index];
    let low = index.saturating_sub(PEAK_RADIUS);
    let high = (index + PEAK_RADIUS + 1).min(scores.len());
    scores[low..index].iter().all(|&other| score > other)
        && scores[index + 1..high].iter().all(|&other| score >= other)
}

struct NpssSearcher {
    fft: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    scratch: Vec<Complex32>,
    templates: [Vec<Complex32>; CARRIER_OFFSETS.len()],
    template_len: usize,
    spectrum: Vec<Complex32>,
    product: Vec<Complex32>,
    weights: Vec<f32>,
    scores: Vec<f32>,
    hypotheses: Vec<usize>,
}

impl NpssSearcher {
    fn new() -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);
        let inverse = planner.plan_fft_inverse(FFT_SIZE);
        let inverse_symbol = planner.plan_fft_inverse(SYMBOL_SAMPLES);
        let scratch_size = fft
            .get_inplace_scratch_len()
            .max(inverse.get_inplace_scratch_len())
            .max(inverse_symbol.get_inplace_scratch_len());
        let mut scratch = vec![Complex32::default(); scratch_size];
        let waveform = npss_template(inverse_symbol.as_ref(), &mut scratch);
        let template_len = waveform.len();
        let delay = template_len - 1;
        let templates = CARRIER_OFFSETS.map(|offset| {
            let mut kernel = vec![Complex32::default(); FFT_SIZE];
            for (index, &sample) in waveform.iter().enumerate() {
                let phase = TAU * offset * index as f32 / SYMBOL_SAMPLES as f32;
                let shifted = sample * Complex32::from_polar(1.0, phase);
                kernel[delay - index] = shifted.conj();
            }
            fft.process_with_scratch(&mut kernel, &mut scratch);
            kernel
        });
        Self {
            fft,
            inverse,
            scratch,
            templates,
            template_len,
            spectrum: vec![Complex32::default(); FFT_SIZE],
            product: vec![Complex32::default(); FFT_SIZE],
            weights: vec![0.0; FFT_SIZE],
            scores: vec![0.0; FFT_SIZE],
            hypotheses: vec![0; FFT_SIZE],
        }
    }

    fn search(&mut self, input: &[Complex32]) -> NpssSearch {
        if input.len() < self.template_len {
            return NpssSearch {
                peaks: Vec::new(),
                omitted_peaks: 0,
            };
        }
        let delay = self.template_len - 1;
        let windows = input.len() - delay;
        let starts_per_block = FFT_SIZE - delay - 2 * PEAK_RADIUS;
        let mut retained: Vec<NpssPeak> = Vec::new();
        let mut omitted_peaks = 0;
        for core_start in (0..windows).step_by(starts_per_block) {
            let core_end = (core_start + starts_per_block).min(windows);
            let block_start = core_start.saturating_sub(PEAK_RADIUS);
            let block_end = (core_end + PEAK_RADIUS).min(windows);
            let block = &input[block_start..block_end + delay];
            let count = block_end - block_start;
            let weights = &mut self.weights[..count];
            let scores = &mut self.scores[..count];
            let hypotheses = &mut self.hypotheses[..count];
            normalization(block, self.template_len, weights);
            self.spectrum[..block.len()].copy_from_slice(block);
            self.spectrum[block.len()..].fill(Complex32::default());
            self.fft
                .process_with_scratch(&mut self.spectrum, &mut self.scratch);
            scores.fill(0.0);
            for (hypothesis, kernel) in self.templates.iter().enumerate() {
                for ((output, &signal), &matched) in self
                    .product
                    .iter_mut()
                    .zip(self.spectrum.iter())
                    .zip(kernel)
                {
                    *output = signal * matched;
                }
                self.inverse
                    .process_with_scratch(&mut self.product, &mut self.scratch);
                for (((score, winner), &weight), matched) in scores
                    .iter_mut()
                    .zip(hypotheses.iter_mut())
                    .zip(weights.iter())
                    .zip(&self.product[delay..])
                {
                    let value = matched.norm_sqr() * weight;
                    if value.is_finite() && value.min(1.0) > *score {
                        *score = value.min(1.0);
                        *winner = hypothesis;
                    }
                }
            }
            for start in core_start..core_end {
                let index = start - block_start;
                let score = scores[index];
                if score < MIN_NPSS_SCORE || !is_local_peak(scores, index) {
                    continue;
                }
                let peak = NpssPeak {
                    block_cp_start: start,
                    score,
                    carrier_offset: CARRIER_OFFSETS[hypotheses[index]],
                };
                if retained.len() < MAX_NPSS_PEAKS {
                    retained.push(peak);
                } else {
                    omitted_peaks += 1;
                    if let Some((weakest_index, _)) = retained
                        .iter()
                        .enumerate()
                        .min_by(|(_, a), (_, b)| a.score.total_cmp(&b.score))
                        && peak.score > retained[weakest_index].score
                    {
                        retained[weakest_index] = peak;
                    }
                }
            }
        }
        retained.sort_unstable_by_key(|peak| peak.block_cp_start);
        NpssSearch {
            peaks: retained,
            omitted_peaks,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct NsssMatch {
    cell_id: u16,
    frame_number_mod_8: u8,
    score: f32,
}

struct NsssMatcher {
    fft: Arc<dyn Fft<f32>>,
    scratch: Vec<Complex32>,
    zadoff_chu: Vec<[Complex32; 131]>,
    rotations: [[Complex32; 132]; 4],
}

impl NsssMatcher {
    fn new() -> Self {
        let fft = FftPlanner::new().plan_fft_forward(SYMBOL_SAMPLES);
        let scratch = vec![Complex32::default(); fft.get_inplace_scratch_len()];
        let zadoff_chu = (3..=128)
            .map(|u| {
                std::array::from_fn(|n| {
                    Complex32::from_polar(1.0, -PI * u as f32 * (n * (n + 1)) as f32 / 131.0)
                })
            })
            .collect();
        let rotations = std::array::from_fn(|phase| {
            std::array::from_fn(|n| {
                Complex32::from_polar(1.0, -2.0 * PI * (phase as f32 / 4.0) * n as f32)
            })
        });
        Self {
            fft,
            scratch,
            zadoff_chu,
            rotations,
        }
    }

    fn tones(
        &mut self,
        input: &[Complex32],
        useful_start: usize,
    ) -> Option<[Complex32; NSSS_TONES]> {
        let mut spectrum = *input.get(useful_start..)?.first_chunk::<SYMBOL_SAMPLES>()?;
        self.fft
            .process_with_scratch(&mut spectrum, &mut self.scratch);
        Some(std::array::from_fn(|tone| {
            let bin = (tone as i32 - 6).rem_euclid(SYMBOL_SAMPLES as i32) as usize;
            spectrum[bin]
        }))
    }

    fn channel_estimates(
        &mut self,
        input: &[Complex32],
        npss_useful_start: usize,
    ) -> Option<[[Complex32; NSSS_TONES]; SYMBOLS_PER_BLOCK]> {
        let offsets = symbol_useful_offsets();
        let mut estimates = [[Complex32::default(); NSSS_TONES]; SYMBOLS_PER_BLOCK];
        for (symbol, row) in estimates.iter_mut().enumerate() {
            let tones = self.tones(input, npss_useful_start + offsets[symbol])?;
            for tone in 0..NPSS_TONES {
                row[tone] = tones[tone] * npss_chip(symbol, tone).conj();
            }
            row[NPSS_TONES] = row[NPSS_TONES - 1];
        }
        Some(estimates)
    }

    fn detect(
        &mut self,
        input: &[Complex32],
        npss_peak: NpssPeak,
        nsss_useful_start: usize,
    ) -> Option<NsssMatch> {
        let channels = self.channel_estimates(input, npss_peak.useful_start())?;
        let offsets = symbol_useful_offsets();
        let mut received = [[Complex32::default(); NSSS_TONES]; SYMBOLS_PER_BLOCK];
        for (symbol, row) in received.iter_mut().enumerate() {
            *row = self.tones(input, nsss_useful_start + offsets[symbol])?;
        }
        let mean_power = channels
            .iter()
            .flatten()
            .map(Complex32::norm_sqr)
            .sum::<f32>()
            / (SYMBOLS_PER_BLOCK * NSSS_TONES) as f32;
        if !mean_power.is_finite() || mean_power <= 0.0 {
            return None;
        }
        let floor = mean_power * 0.05;
        let mut compensated = [Complex32::default(); 132];
        let mut template_energy = 0.0_f32;
        let mut signal_energy = 0.0_f32;
        for symbol in 0..SYMBOLS_PER_BLOCK {
            for tone in 0..NSSS_TONES {
                let estimate = channels[symbol][tone];
                let value = received[symbol][tone];
                let power = estimate.norm_sqr();
                let weight = (power + floor).recip();
                template_energy += power * weight;
                signal_energy += value.norm_sqr() * weight;
                compensated[symbol * NSSS_TONES + tone] = value * estimate.conj() * weight;
            }
        }
        let normalizer = (template_energy * signal_energy).sqrt();
        if !normalizer.is_finite() || normalizer <= 0.0 {
            return None;
        }
        let mut best: Option<NsssMatch> = None;
        let mut runner_up = 0.0_f32;
        for (phase, rotation) in self.rotations.iter().enumerate() {
            let derotated: [Complex32; 132] =
                std::array::from_fn(|index| compensated[index] * rotation[index].conj());
            for q in 0..4 {
                let signed: [Complex32; 132] =
                    std::array::from_fn(|index| derotated[index] * nsss_sign(q, index % 128));
                for (root_index, root) in self.zadoff_chu.iter().enumerate() {
                    let correlation: Complex32 = signed
                        .iter()
                        .enumerate()
                        .map(|(index, &value)| value * root[index % 131].conj())
                        .sum();
                    let score = (correlation.norm() / normalizer).min(1.0);
                    let candidate = NsssMatch {
                        cell_id: (126 * q + root_index) as u16,
                        frame_number_mod_8: (2 * phase) as u8,
                        score,
                    };
                    if best.is_none_or(|current| score > current.score) {
                        runner_up = best.map_or(runner_up, |current| current.score);
                        best = Some(candidate);
                    } else if score > runner_up {
                        runner_up = score;
                    }
                }
            }
        }
        best.filter(|candidate| {
            candidate.score >= MIN_NSSS_SCORE && candidate.score - runner_up >= MIN_NSSS_SCORE_GAP
        })
    }
}

fn repeated_chains(peaks: &[NpssPeak]) -> Vec<Vec<NpssPeak>> {
    let mut used = vec![false; peaks.len()];
    let mut chains = Vec::new();
    for first_index in 0..peaks.len() {
        if used[first_index] {
            continue;
        }
        let mut chain = vec![peaks[first_index]];
        used[first_index] = true;
        loop {
            let expected = chain.last().unwrap().block_cp_start as i64 + FRAME_SAMPLES as i64;
            let next = peaks
                .iter()
                .enumerate()
                .filter(|(index, _)| !used[*index])
                .map(|(index, peak)| ((peak.block_cp_start as i64 - expected).abs(), index, *peak))
                .filter(|(distance, _, _)| *distance <= REPEAT_TOLERANCE_SAMPLES)
                .min_by_key(|(distance, index, _)| (*distance, *index));
            let Some((_, index, peak)) = next else {
                break;
            };
            used[index] = true;
            chain.push(peak);
        }
        if chain.len() >= MIN_REPEAT_COUNT {
            chains.push(chain);
        }
    }
    chains
}

#[derive(Clone, Copy, Serialize)]
struct Observation {
    npss_useful_start_channel_sample: usize,
    npss_score: f32,
    carrier_offset_hz: f32,
}

#[derive(Serialize)]
pub(crate) struct Cell {
    narrowband_cell_id: u16,
    frame_number_mod_8: u8,
    nsss_score: f32,
    longest_npss_run: usize,
    observations: Vec<Observation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    broadcast: Option<npbch::Broadcast>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sib1: Option<npdsch::Sib1Evidence>,
}

#[derive(Serialize)]
pub(crate) struct ChannelEvidence {
    pub(crate) npss_candidates: usize,
    pub(crate) omitted_npss_candidates: usize,
    pub(crate) cells: Vec<Cell>,
}

fn decode_broadcast(
    channelized: &[Complex32],
    cell_id: u16,
    frame_number_mod_8: u8,
    nsss_useful_start: usize,
) -> Option<npbch::Broadcast> {
    let nsss_frame_start = nsss_useful_start.checked_sub(9 * SUBFRAME_SAMPLES + 412)?;
    let repetition = usize::from(frame_number_mod_8);
    let first_aligned = nsss_frame_start
        .checked_sub(repetition * FRAME_SAMPLES)
        .unwrap_or(nsss_frame_start + (8 - repetition) * FRAME_SAMPLES);
    let mut aligned = vec![first_aligned];
    if let Some(start) = first_aligned.checked_add(8 * FRAME_SAMPLES) {
        aligned.push(start);
    }
    for frame_start in aligned {
        let Some(starts) = (0..8)
            .map(|frame| {
                frame_start
                    .checked_add(frame * FRAME_SAMPLES + 412)
                    .filter(|&start| start + 1499 <= channelized.len())
            })
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        if let Some(mut broadcast) = npbch::decode_frames(channelized, cell_id, &starts) {
            broadcast.aligned_frame_start_channel_sample = frame_start;
            return Some(broadcast);
        }
    }
    None
}

fn analyze(
    channelized: &[Complex32],
    decode_pbch: bool,
    decode_sib1: bool,
    stop: &AtomicBool,
) -> Result<ChannelEvidence> {
    check_stop(stop)?;
    let search = NpssSearcher::new().search(channelized);
    let mut matcher = NsssMatcher::new();
    let mut cells_by_id: BTreeMap<u16, Cell> = BTreeMap::new();
    for chain in repeated_chains(&search.peaks) {
        check_stop(stop)?;
        let mut attempts = chain.clone();
        attempts.sort_by(|a, b| b.score.total_cmp(&a.score));
        let mut found = None;
        for peak in attempts {
            check_stop(stop)?;
            let Some(nsss_useful_start) = peak.useful_start().checked_add(4 * SUBFRAME_SAMPLES)
            else {
                continue;
            };
            if let Some(candidate) = matcher.detect(channelized, peak, nsss_useful_start) {
                found = Some((candidate, nsss_useful_start));
                break;
            }
        }
        let Some((found, nsss_useful_start)) = found else {
            continue;
        };
        let broadcast = decode_pbch
            .then(|| {
                decode_broadcast(
                    channelized,
                    found.cell_id,
                    found.frame_number_mod_8,
                    nsss_useful_start,
                )
            })
            .flatten();
        let sib1 = if decode_sib1 {
            broadcast
                .as_ref()
                .map(|broadcast| npdsch::search(channelized, found.cell_id, broadcast, stop))
        } else {
            None
        };
        let observations = chain
            .iter()
            .map(|peak| Observation {
                npss_useful_start_channel_sample: peak.useful_start(),
                npss_score: peak.score,
                carrier_offset_hz: peak.carrier_offset * 15_000.0,
            })
            .collect::<Vec<_>>();
        let cell = Cell {
            narrowband_cell_id: found.cell_id,
            frame_number_mod_8: found.frame_number_mod_8,
            nsss_score: found.score,
            longest_npss_run: observations.len(),
            observations,
            broadcast,
            sib1,
        };
        match cells_by_id.get(&found.cell_id) {
            Some(existing) if existing.nsss_score >= cell.nsss_score => {}
            _ => {
                cells_by_id.insert(found.cell_id, cell);
            }
        }
    }
    Ok(ChannelEvidence {
        npss_candidates: search.peaks.len(),
        omitted_npss_candidates: search.omitted_peaks,
        cells: cells_by_id.into_values().collect(),
    })
}

#[derive(Serialize)]
struct Report {
    schema_version: u32,
    operation: &'static str,
    sample_format: &'static str,
    center_frequency_hz: u64,
    channel_frequency_hz: u64,
    channelized_center_hz: u64,
    sample_rate_hz: u32,
    channel_sample_rate_hz: u32,
    channel_filter_delay_input_samples: usize,
    source_samples: u64,
    analyzed_samples: u64,
    analyzed_iq_sha256: String,
    channelized_samples: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    sib1_reports: Option<usize>,
    #[serde(flatten)]
    evidence: ChannelEvidence,
}

/// Identify NB-IoT FDD cells from repeated NPSS and an NSSS match.
///
/// # Errors
/// Rejects invalid channel geometry, incomplete or invalid IQ, changed input,
/// interruption, and publication failures.
pub(crate) fn identify(root: &Path, args: Args, stop: &AtomicBool) -> Result<()> {
    check_stop(stop)?;
    let channelized_center_hz = args
        .channel_hz
        .checked_add(7_500)
        .context("NB-IoT channelized center overflow")?;
    check_channel(args.center_hz, channelized_center_hz)?;
    ensure!(
        args.channel_hz > 0,
        "NB-IoT anchor frequency must be positive"
    );
    let mut channel = LteSyncChannel::new(channelized_center_hz as f64 - args.center_hz as f64)?;
    let mut capture = Capture::open(root.join(args.input))?;
    let analyzed_samples = capture.samples.min(args.max_samples);
    let mut channelized = Vec::with_capacity(super::channelized_count(analyzed_samples));
    let analyzed_iq_sha256 =
        receiver::read_q11_prefix(&mut capture.input, analyzed_samples, stop, |sample, _| {
            if let Some(iq) = channel.push(sample) {
                channelized.push(Complex32::new(iq.i as f32, iq.q as f32));
            }
            Ok(())
        })?;
    let evidence = analyze(
        &channelized,
        args.nb_pbch || args.nb_sib1,
        args.nb_sib1,
        stop,
    )?;
    let report = Report {
        schema_version: 1,
        operation: "identify_nb_iot_sync_in_saved_iq",
        sample_format: "SC16_Q11_LE",
        center_frequency_hz: args.center_hz,
        channel_frequency_hz: args.channel_hz,
        channelized_center_hz,
        sample_rate_hz: SAMPLE_RATE,
        channel_sample_rate_hz: LteSyncChannel::OUTPUT_RATE_HZ,
        channel_filter_delay_input_samples: LteSyncChannel::DELAY_INPUT_SAMPLES,
        source_samples: capture.samples,
        analyzed_samples,
        analyzed_iq_sha256,
        channelized_samples: channelized.len(),
        sib1_reports: args.nb_sib1.then(|| {
            evidence
                .cells
                .iter()
                .filter(|cell| {
                    cell.sib1
                        .as_ref()
                        .is_some_and(|evidence| evidence.sib1.is_some())
                })
                .count()
        }),
        evidence,
    };
    let output = root.join(args.output);
    private_output::publish_json_file(&output, &report, || {
        capture.verify()?;
        check_stop(stop)
    })?;
    println!(
        "Verified {} NB-IoT cells. Output: {}",
        report.evidence.cells.len(),
        output.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU as TAU32;
    use std::sync::atomic::AtomicBool;

    use super::*;

    fn add_symbol(
        input: &mut [Complex32],
        useful_start: usize,
        prefix: usize,
        tones: &[Complex32; NSSS_TONES],
    ) {
        for (position, output) in input
            .iter_mut()
            .enumerate()
            .skip(useful_start - prefix)
            .take(prefix + SYMBOL_SAMPLES)
        {
            let time = (position as f32 - useful_start as f32) / SYMBOL_SAMPLES as f32;
            let mut sample = Complex32::default();
            for (tone, &value) in tones.iter().enumerate() {
                let bin = tone as f32 - 6.0;
                let channel = Complex32::from_polar(0.65, 0.31)
                    + Complex32::from_polar(0.61, -TAU32 * bin * 5.0 / 128.0);
                sample += value * channel * Complex32::from_polar(1.0, TAU32 * bin * time);
            }
            *output += sample;
        }
    }

    fn add_block(
        input: &mut [Complex32],
        useful_start: usize,
        symbols: &[[Complex32; NSSS_TONES]; SYMBOLS_PER_BLOCK],
    ) {
        let offsets = symbol_useful_offsets();
        for (symbol, tones) in symbols.iter().enumerate() {
            let prefix = if symbol == 4 { 10 } else { 9 };
            add_symbol(input, useful_start + offsets[symbol], prefix, tones);
        }
    }

    fn npss_symbols() -> [[Complex32; NSSS_TONES]; SYMBOLS_PER_BLOCK] {
        std::array::from_fn(|symbol| {
            let mut tones = [Complex32::default(); NSSS_TONES];
            for (tone, value) in tones[..NPSS_TONES].iter_mut().enumerate() {
                *value = npss_chip(symbol, tone);
            }
            tones
        })
    }

    fn nsss_symbols(
        cell_id: u16,
        frame_phase: usize,
    ) -> [[Complex32; NSSS_TONES]; SYMBOLS_PER_BLOCK] {
        let q = usize::from(cell_id / 126);
        let u = f32::from(cell_id % 126 + 3);
        std::array::from_fn(|symbol| {
            std::array::from_fn(|tone| {
                let n = symbol * NSSS_TONES + tone;
                let root_phase = -PI * u * ((n % 131) * ((n % 131) + 1)) as f32 / 131.0;
                let rotation = -2.0 * PI * (frame_phase as f32 / 4.0) * n as f32;
                Complex32::from_polar(nsss_sign(q, n % 128), root_phase + rotation)
            })
        })
    }

    fn waveform(cell_id: u16) -> Vec<Complex32> {
        let frame_start = 1000;
        let mut input = vec![Complex32::default(); frame_start + 3 * FRAME_SAMPLES];
        let npss = npss_symbols();
        for frame in 0..3 {
            let useful = frame_start + frame * FRAME_SAMPLES + 5 * SUBFRAME_SAMPLES + 412;
            add_block(&mut input, useful, &npss);
        }
        let nsss_useful = frame_start + 9 * SUBFRAME_SAMPLES + 412;
        add_block(&mut input, nsss_useful, &nsss_symbols(cell_id, 3));
        input
    }

    #[test]
    fn nsss_binary_sequences_are_orthogonal() {
        for left in 0..4 {
            for right in 0..4 {
                let dot: i32 = (0..128)
                    .map(|m| (nsss_sign(left, m) * nsss_sign(right, m)) as i32)
                    .sum();
                assert_eq!(dot, if left == right { 128 } else { 0 });
            }
        }
    }

    #[test]
    fn analyze_recovers_repeated_npss_and_nsss_cell() -> Result<()> {
        let input = waveform(503);
        let evidence = analyze(&input, false, false, &AtomicBool::new(false))?;
        assert!(evidence.npss_candidates >= 3);
        assert_eq!(evidence.cells.len(), 1);
        let cell = &evidence.cells[0];
        assert_eq!(cell.narrowband_cell_id, 503);
        assert_eq!(cell.frame_number_mod_8, 6);
        assert_eq!(cell.longest_npss_run, 3);
        assert!(cell.nsss_score > 0.99);
        Ok(())
    }

    #[test]
    fn analyze_rejects_noise_without_sync() -> Result<()> {
        let mut state = 0x1234_5678_u32;
        let input: Vec<_> = (0..FRAME_SAMPLES * 2)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let sample = (f32::from((state >> 16) as u16) / 32768.0 - 1.0) * 0.1;
                Complex32::new(sample, -sample)
            })
            .collect();
        assert!(
            analyze(&input, false, false, &AtomicBool::new(false))?
                .cells
                .is_empty()
        );
        Ok(())
    }
}
