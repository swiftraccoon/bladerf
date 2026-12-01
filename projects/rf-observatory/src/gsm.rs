//! Passive GSM downlink FCCH/SCH synchronization and BCCH decoding.
//!
//! The receiver follows the burst and 51-multiframe structure in
//! TS 45.002, differential GMSK in TS 45.004, SCH/BCCH channel coding in
//! TS 45.003 §§4.1 and 4.7, and SI1-SI4 layouts in TS 44.018. It is a
//! single-carrier, timeslot-0 broadcast receiver: no paging identities,
//! traffic, uplink, ciphering, or dedicated signalling are decoded.

mod messages;

use std::f32::consts::TAU;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, ensure};
use rustfft::num_complex::Complex32;
use serde::Serialize;

use crate::dsp::GsmChannel;
use crate::{SAMPLE_RATE, private_output, receiver};

const SYMBOL_RATE_HZ: f64 = 1_625_000.0 / 6.0;
const OVERSAMPLE: usize = 4;
const FRAME_SYMBOLS: usize = 1250;
const BURST_BITS: usize = 148;
const DEFAULT_ANALYSIS_SAMPLES: u64 = 20_000_000;
const MAX_ANALYSIS_SAMPLES: u64 = 60_000_000;

const SCH_TRAINING: [u8; 64] = [
    1, 0, 1, 1, 1, 0, 0, 1, 0, 1, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1,
    0, 0, 1, 0, 1, 1, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 1, 1, 1, 0, 1, 1, 0, 0, 0, 0, 1, 1, 0, 1, 1,
];

const TSC_SET1: [[u8; 26]; 8] = [
    [
        0, 0, 1, 0, 0, 1, 0, 1, 1, 1, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 1, 0, 1, 1, 1,
    ],
    [
        0, 0, 1, 0, 1, 1, 0, 1, 1, 1, 0, 1, 1, 1, 1, 0, 0, 0, 1, 0, 1, 1, 0, 1, 1, 1,
    ],
    [
        0, 1, 0, 0, 0, 0, 1, 1, 1, 0, 1, 1, 1, 0, 1, 0, 0, 1, 0, 0, 0, 0, 1, 1, 1, 0,
    ],
    [
        0, 1, 0, 0, 0, 1, 1, 1, 1, 0, 1, 1, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 1, 1, 1, 0,
    ],
    [
        0, 0, 0, 1, 1, 0, 1, 0, 1, 1, 1, 0, 0, 1, 0, 0, 0, 0, 0, 1, 1, 0, 1, 0, 1, 1,
    ],
    [
        0, 1, 0, 0, 1, 1, 1, 0, 1, 0, 1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 1, 1, 1, 0, 1, 0,
    ],
    [
        1, 0, 1, 0, 0, 1, 1, 1, 1, 1, 0, 1, 1, 0, 0, 0, 1, 0, 1, 0, 0, 1, 1, 1, 1, 1,
    ],
    [
        1, 1, 1, 0, 1, 1, 1, 1, 0, 0, 0, 1, 0, 0, 1, 0, 1, 1, 1, 0, 1, 1, 1, 1, 0, 0,
    ],
];

/// Identify a GSM BCCH carrier in saved 20 MSps complex-int16 IQ.
#[derive(Debug, clap::Args)]
pub(crate) struct Args {
    /// Saved complex int16 IQ at 20 MSps.
    input: PathBuf,
    /// Saved-IQ center frequency in hertz.
    #[arg(long)]
    center_hz: u64,
    /// GSM BCCH downlink carrier frequency in hertz.
    #[arg(long)]
    channel_hz: u64,
    /// Optional GSM ARFCN associated with --channel-hz by the operator.
    #[arg(long)]
    arfcn: Option<u16>,
    /// Destination private JSON report; the file must not already exist.
    #[arg(long)]
    output: PathBuf,
    /// Maximum saved-IQ samples to inspect.
    #[arg(long, default_value_t = DEFAULT_ANALYSIS_SAMPLES, value_parser = clap::value_parser!(u64).range(1..=MAX_ANALYSIS_SAMPLES))]
    max_samples: u64,
}

/// Synchronization information recovered from SCH.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Synchronization {
    pub(crate) bsic: u8,
    pub(crate) ncc: u8,
    pub(crate) bcc: u8,
    pub(crate) t1: u16,
    pub(crate) t2: u8,
    pub(crate) t3: u8,
    pub(crate) frame_number: u32,
}

/// One GSM cell synchronized on the analyzed carrier.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Cell {
    pub(crate) synchronization: Synchronization,
    pub(crate) carrier_offset_hz: f32,
    pub(crate) synchronization_score: f64,
    pub(crate) synchronization_training_errors: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) bcch_messages: Vec<messages::SystemInformation>,
}

#[derive(Serialize)]
struct Evidence {
    cells: Vec<Cell>,
}

impl Evidence {
    fn bcch_count(&self) -> usize {
        self.cells.iter().map(|cell| cell.bcch_messages.len()).sum()
    }
}

#[derive(Serialize)]
struct Report {
    schema_version: u32,
    operation: &'static str,
    sample_rate_hz: u32,
    center_frequency_hz: u64,
    channel_frequency_hz: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    arfcn: Option<u16>,
    analyzed_samples: u64,
    analyzed_iq_sha256: String,
    channelized_samples: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    bcch_reports: Option<usize>,
    #[serde(flatten)]
    evidence: Evidence,
}

fn check_stop(stop: &AtomicBool) -> Result<()> {
    ensure!(
        !stop.load(Ordering::Relaxed),
        "GSM identification interrupted"
    );
    Ok(())
}

fn resample_to_four_samples_per_symbol(samples: &[Complex32]) -> Vec<Complex32> {
    if samples.len() < 2 {
        return Vec::new();
    }
    let output_len = (samples.len() - 1) * 13 / 6 + 1;
    let mut output = Vec::with_capacity(output_len);
    for index in 0..output_len {
        let position = index as f64 * 6.0 / 13.0;
        let lower = position.floor() as usize;
        let fraction = (position - lower as f64) as f32;
        let first = samples[lower];
        let second = samples.get(lower + 1).copied().unwrap_or(first);
        output.push(first + (second - first) * fraction);
    }
    output
}

#[derive(Clone, Copy)]
struct FcchCandidate {
    sample: usize,
    carrier_offset_hz: f32,
    score: f32,
}

const FCCH_WINDOW_SYMBOLS: usize = 100;

fn find_fcch(samples: &[Complex32]) -> Option<FcchCandidate> {
    let mut best: Option<FcchCandidate> = None;
    for phase in 0..OVERSAMPLE {
        let mut products = Vec::new();
        let mut index = phase + OVERSAMPLE;
        while index < samples.len() {
            products.push(samples[index] * samples[index - OVERSAMPLE].conj());
            index += OVERSAMPLE;
        }
        if products.len() < FCCH_WINDOW_SYMBOLS {
            continue;
        }
        let mut sum: Complex32 = products[..FCCH_WINDOW_SYMBOLS].iter().copied().sum();
        let mut magnitude_sum: f32 = products[..FCCH_WINDOW_SYMBOLS]
            .iter()
            .map(|value| value.norm())
            .sum();
        for start in 0..=products.len() - FCCH_WINDOW_SYMBOLS {
            if start > 0 {
                sum -= products[start - 1];
                sum += products[start + FCCH_WINDOW_SYMBOLS - 1];
                magnitude_sum -= products[start - 1].norm();
                magnitude_sum += products[start + FCCH_WINDOW_SYMBOLS - 1].norm();
            }
            if magnitude_sum <= f32::EPSILON {
                continue;
            }
            let score = sum.norm() / magnitude_sum;
            if score < 0.75 {
                continue;
            }
            let phase_error = (sum.arg() - std::f32::consts::FRAC_PI_2 + std::f32::consts::PI)
                .rem_euclid(TAU)
                - std::f32::consts::PI;
            let carrier_offset_hz = phase_error as f64 * SYMBOL_RATE_HZ / std::f64::consts::TAU;
            if carrier_offset_hz.abs() > 25_000.0 {
                continue;
            }
            // products[start] is the differential product for burst bit
            // start+1 in symbol units relative to this phase.
            let sample = phase + OVERSAMPLE * start;
            let candidate = FcchCandidate {
                sample,
                carrier_offset_hz: carrier_offset_hz as f32,
                score,
            };
            if best.is_none_or(|current| candidate.sample < current.sample) {
                best = Some(candidate);
            }
            break;
        }
    }
    best
}

fn derotate(samples: &mut [Complex32], carrier_offset_hz: f32) {
    let output_rate = OVERSAMPLE as f64 * SYMBOL_RATE_HZ;
    for (index, sample) in samples.iter_mut().enumerate() {
        let phase =
            -std::f64::consts::TAU * f64::from(carrier_offset_hz) * index as f64 / output_rate;
        *sample *= Complex32::from_polar(1.0, phase as f32);
    }
}

#[derive(Clone, Debug)]
struct BurstBits {
    hard: [u8; BURST_BITS],
    llrs: [f32; BURST_BITS],
}

fn demod_burst(samples: &[Complex32], start_sample: usize) -> Option<BurstBits> {
    if start_sample < OVERSAMPLE || start_sample + OVERSAMPLE * (BURST_BITS - 1) >= samples.len() {
        return None;
    }
    let mut alpha = [0.0_f32; BURST_BITS];
    for (index, value) in alpha.iter_mut().enumerate() {
        let sample = start_sample + OVERSAMPLE * index;
        let product = samples[sample] * samples[sample - OVERSAMPLE].conj();
        let norm = product.norm();
        if !norm.is_finite() || norm <= f32::EPSILON {
            return None;
        }
        *value = product.im / norm;
    }
    let mut hard = [0_u8; BURST_BITS];
    let mut llrs = [0.0_f32; BURST_BITS];
    let mut previous_data = 1_u8;
    for index in 0..BURST_BITS {
        let encoded = u8::from(alpha[index] < 0.0);
        let data = encoded ^ previous_data;
        hard[index] = data;
        let magnitude = if index == 0 {
            alpha[index].abs()
        } else {
            alpha[index].abs().min(alpha[index - 1].abs())
        } * 4.0;
        llrs[index] = if data == 0 { magnitude } else { -magnitude };
        previous_data = data;
    }
    Some(BurstBits { hard, llrs })
}

fn convolutional_outputs(state: usize, input: u8) -> [u8; 2] {
    // State bits are [u(k-1), u(k-2), u(k-3), u(k-4)] from MSB to LSB.
    let previous1 = ((state >> 3) & 1) as u8;
    let previous3 = ((state >> 1) & 1) as u8;
    let previous4 = (state & 1) as u8;
    [
        input ^ previous3 ^ previous4,
        input ^ previous1 ^ previous3 ^ previous4,
    ]
}

fn viterbi_rate_half(llrs: &[f32]) -> Option<Vec<u8>> {
    if llrs.is_empty() || !llrs.len().is_multiple_of(2) {
        return None;
    }
    let steps = llrs.len() / 2;
    let mut metrics = [f64::NEG_INFINITY; 16];
    metrics[0] = 0.0;
    let mut predecessors = Vec::with_capacity(steps);
    for step in 0..steps {
        let pair = [llrs[step * 2], llrs[step * 2 + 1]];
        let mut next_metrics = [f64::NEG_INFINITY; 16];
        let mut predecessor = [0_u8; 16];
        for (state, &state_metric) in metrics.iter().enumerate() {
            if !state_metric.is_finite() {
                continue;
            }
            for input in 0..2_u8 {
                let outputs = convolutional_outputs(state, input);
                let next = (usize::from(input) << 3) | (state >> 1);
                let branch: f64 = outputs
                    .iter()
                    .zip(pair)
                    .map(|(&expected, llr)| f64::from(if expected == 0 { llr } else { -llr }))
                    .sum();
                let metric = state_metric + branch;
                if metric > next_metrics[next] {
                    next_metrics[next] = metric;
                    predecessor[next] = state as u8;
                }
            }
        }
        let peak = next_metrics
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        if !peak.is_finite() {
            return None;
        }
        for metric in &mut next_metrics {
            if metric.is_finite() {
                *metric -= peak;
            }
        }
        metrics = next_metrics;
        predecessors.push(predecessor);
    }
    if !metrics[0].is_finite() {
        return None;
    }
    let mut bits = vec![0_u8; steps];
    let mut state = 0_usize;
    for step in (0..steps).rev() {
        bits[step] = (state >> 3) as u8;
        state = usize::from(predecessors[step][state]);
    }
    Some(bits)
}

fn cyclic_remainder_is_all_ones(bits: &[u8], data_len: usize, taps: &[usize]) -> bool {
    let parity_len = taps.iter().copied().max().unwrap_or(0);
    if bits.len() < data_len + parity_len {
        return false;
    }
    let mut work = bits[..data_len + parity_len].to_vec();
    for index in 0..data_len {
        if work[index] == 1 {
            for &tap in taps {
                work[index + tap] ^= 1;
            }
        }
    }
    work[data_len..].iter().all(|&bit| bit == 1)
}

fn decode_sch(burst: &BurstBits) -> Option<Synchronization> {
    let mut llrs = Vec::with_capacity(78);
    llrs.extend_from_slice(&burst.llrs[3..42]);
    llrs.extend_from_slice(&burst.llrs[106..145]);
    let decoded = viterbi_rate_half(&llrs)?;
    if decoded.len() != 39
        || decoded[35..] != [0, 0, 0, 0]
        || !cyclic_remainder_is_all_ones(&decoded, 25, &[0, 2, 4, 5, 6, 8, 10])
    {
        return None;
    }
    let bit = |index: usize| u32::from(decoded[index]);
    let ncc = ((bit(7) << 2) | (bit(6) << 1) | bit(5)) as u8;
    let bcc = ((bit(4) << 2) | (bit(3) << 1) | bit(2)) as u8;
    let t1 = ((bit(1) << 10)
        | (bit(0) << 9)
        | (bit(15) << 8)
        | (bit(14) << 7)
        | (bit(13) << 6)
        | (bit(12) << 5)
        | (bit(11) << 4)
        | (bit(10) << 3)
        | (bit(9) << 2)
        | (bit(8) << 1)
        | bit(23)) as u16;
    let t2 = ((bit(22) << 4) | (bit(21) << 3) | (bit(20) << 2) | (bit(19) << 1) | bit(18)) as u8;
    let t3p = ((bit(17) << 2) | (bit(16) << 1) | bit(24)) as u8;
    if t2 > 25 || t3p > 4 {
        return None;
    }
    let t3 = t3p * 10 + 1;
    let frame_number = 51 * ((i32::from(t3) - i32::from(t2)).rem_euclid(26) as u32)
        + u32::from(t3)
        + 51 * 26 * u32::from(t1);
    Some(Synchronization {
        bsic: (ncc << 3) | bcc,
        ncc,
        bcc,
        t1,
        t2,
        t3,
        frame_number,
    })
}

struct SyncResult {
    burst_start_sample: usize,
    info: Synchronization,
    carrier_offset_hz: f32,
    score: f64,
    training_errors: usize,
    samples: Vec<Complex32>,
}

fn find_synchronization(
    channelized: &[Complex32],
    stop: &AtomicBool,
) -> Result<Option<SyncResult>> {
    let mut samples = resample_to_four_samples_per_symbol(channelized);
    let mut cursor = 0;
    let frame = OVERSAMPLE * FRAME_SYMBOLS;
    // A sliding FCCH window that straddles a chunk boundary is checked in full.
    let overlap = OVERSAMPLE * (FCCH_WINDOW_SYMBOLS + 1);
    while cursor + frame < samples.len() {
        check_stop(stop)?;
        let end = (cursor + frame + overlap).min(samples.len());
        let Some(candidate) = find_fcch(&samples[cursor..end]) else {
            cursor += frame;
            continue;
        };
        let sample = cursor + candidate.sample;
        let expected = sample + frame;
        let first = expected.saturating_sub(OVERSAMPLE * 181);
        let end = (expected + OVERSAMPLE * (180 + BURST_BITS)).min(samples.len());
        if first >= end {
            break;
        }
        // Apply each frequency hypothesis only to the SCH search window.
        let mut window = samples[first..end].to_vec();
        derotate(&mut window, candidate.carrier_offset_hz);
        if let Some((offset, info, training_errors)) = search_sch(&window, stop)? {
            derotate(&mut samples, candidate.carrier_offset_hz);
            return Ok(Some(SyncResult {
                burst_start_sample: first + offset,
                info,
                carrier_offset_hz: candidate.carrier_offset_hz,
                score: f64::from(candidate.score),
                training_errors,
                samples,
            }));
        }
        // Neighboring windows over the same burst predict the same SCH.
        cursor = sample + OVERSAMPLE * BURST_BITS;
    }
    Ok(None)
}

fn search_sch(
    samples: &[Complex32],
    stop: &AtomicBool,
) -> Result<Option<(usize, Synchronization, usize)>> {
    let mut candidates: Vec<(usize, f32, usize)> = Vec::new();
    for start in OVERSAMPLE..samples.len().saturating_sub(OVERSAMPLE * (BURST_BITS - 1)) {
        if start % 512 == 0 {
            check_stop(stop)?;
        }
        let Some(burst) = demod_burst(samples, start) else {
            continue;
        };
        let errors = burst.hard[42..106]
            .iter()
            .zip(SCH_TRAINING)
            .filter(|pair| *pair.0 != pair.1)
            .count();
        if errors <= 10 {
            let score: f32 = burst.llrs[42..106]
                .iter()
                .zip(SCH_TRAINING)
                .map(|(&llr, expected)| if expected == 0 { llr } else { -llr })
                .sum();
            candidates.push((errors, score, start));
        }
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.total_cmp(&a.1)));
    for (errors, _score, start) in candidates.into_iter().take(32) {
        let Some(burst) = demod_burst(samples, start) else {
            continue;
        };
        if let Some(info) = decode_sch(&burst) {
            return Ok(Some((start, info, errors)));
        }
    }
    Ok(None)
}

fn decode_bcch_burst(samples: &[Complex32], start_sample: usize, bcc: u8) -> Option<[f32; 114]> {
    let burst = demod_burst(samples, start_sample)?;
    let training_errors = burst.hard[61..87]
        .iter()
        .zip(TSC_SET1[usize::from(bcc & 7)])
        .filter(|pair| *pair.0 != pair.1)
        .count();
    if training_errors > 6 {
        return None;
    }
    let mut data = [0.0_f32; 114];
    data[..57].copy_from_slice(&burst.llrs[3..60]);
    data[57..].copy_from_slice(&burst.llrs[88..145]);
    Some(data)
}

fn decode_bcch_block(bursts: [[f32; 114]; 4]) -> Option<[u8; 23]> {
    let mut coded = [0.0_f32; 456];
    for (k, value) in coded.iter_mut().enumerate() {
        let burst = k % 4;
        let j = 2 * ((49 * k) % 57) + ((k % 8) / 4);
        *value = bursts[burst][j];
    }
    let decoded = viterbi_rate_half(&coded)?;
    if decoded.len() != 228
        || decoded[224..] != [0, 0, 0, 0]
        || !cyclic_remainder_is_all_ones(&decoded, 184, &[0, 14, 17, 23, 37, 40])
    {
        return None;
    }
    let mut bytes = [0_u8; 23];
    for (byte_index, byte) in bytes.iter_mut().enumerate() {
        for bit in 0..8 {
            *byte |= decoded[byte_index * 8 + bit] << bit;
        }
    }
    Some(bytes)
}

fn decode_bcch_messages(
    sync: &SyncResult,
    stop: &AtomicBool,
) -> Result<Vec<messages::SystemInformation>> {
    let mut by_type: std::collections::BTreeMap<String, messages::SystemInformation> =
        std::collections::BTreeMap::new();
    let sch_frame = i64::from(sync.info.frame_number % 51);
    let delta_to_bcch = (2 - sch_frame).rem_euclid(51);
    let mut multiframe_start =
        sync.burst_start_sample as i64 + delta_to_bcch * (OVERSAMPLE * FRAME_SYMBOLS) as i64;
    while multiframe_start >= (51 * OVERSAMPLE * FRAME_SYMBOLS) as i64 {
        multiframe_start -= (51 * OVERSAMPLE * FRAME_SYMBOLS) as i64;
    }
    while multiframe_start < sync.samples.len() as i64 {
        check_stop(stop)?;
        let mut bursts = [[0.0_f32; 114]; 4];
        let mut complete = true;
        for (index, burst) in bursts.iter_mut().enumerate() {
            let start = multiframe_start + (index * OVERSAMPLE * FRAME_SYMBOLS) as i64;
            if start < OVERSAMPLE as i64 {
                complete = false;
                break;
            }
            let Some(decoded) = decode_bcch_burst(&sync.samples, start as usize, sync.info.bcc)
            else {
                complete = false;
                break;
            };
            *burst = decoded;
        }
        if complete
            && let Some(bytes) = decode_bcch_block(bursts)
            && let Some(message) = messages::parse_bcch(&bytes)
        {
            by_type.insert(message.message_type.clone(), message);
        }
        multiframe_start += (51 * OVERSAMPLE * FRAME_SYMBOLS) as i64;
    }
    Ok(by_type.into_values().collect())
}

fn analyze(channelized: &[Complex32], stop: &AtomicBool) -> Result<Evidence> {
    let Some(sync) = find_synchronization(channelized, stop)? else {
        return Ok(Evidence { cells: Vec::new() });
    };
    let bcch_messages = decode_bcch_messages(&sync, stop)?;
    Ok(Evidence {
        cells: vec![Cell {
            synchronization: sync.info,
            carrier_offset_hz: sync.carrier_offset_hz,
            synchronization_score: sync.score,
            synchronization_training_errors: sync.training_errors,
            bcch_messages,
        }],
    })
}

impl Args {
    pub(crate) fn run(self, root: &Path, stop: &AtomicBool) -> Result<()> {
        let offset_hz = self.channel_hz as f64 - self.center_hz as f64;
        ensure!(
            offset_hz.is_finite() && offset_hz.abs() <= f64::from(SAMPLE_RATE) / 2.0 - 250_000.0,
            "GSM channel must leave a 250 kHz guard inside the saved-IQ band"
        );
        if let Some(arfcn) = self.arfcn {
            ensure!(arfcn <= 1023, "GSM ARFCN must not exceed 1023");
        }
        let input = root.join(&self.input);
        let (mut input_file, source_samples) = receiver::input(&input)?;
        let analyzed_samples = source_samples.min(self.max_samples);
        let mut channel = GsmChannel::new(offset_hz)?;
        let mut channelized = Vec::new();
        let analyzed_iq_sha256 =
            receiver::read_q11_prefix(&mut input_file, analyzed_samples, stop, |sample, _| {
                if let Some(value) = channel.push(sample) {
                    channelized.push(Complex32::new(value.i as f32, value.q as f32));
                }
                Ok(())
            })?;
        let evidence = if channelized.len() >= 10_000 {
            analyze(&channelized, stop)?
        } else {
            Evidence { cells: Vec::new() }
        };
        let bcch_reports = evidence.bcch_count();
        let report = Report {
            schema_version: 1,
            operation: "identify_gsm_bcch_in_saved_iq",
            sample_rate_hz: SAMPLE_RATE,
            center_frequency_hz: self.center_hz,
            channel_frequency_hz: self.channel_hz,
            arfcn: self.arfcn,
            analyzed_samples,
            analyzed_iq_sha256,
            channelized_samples: channelized.len(),
            bcch_reports: Some(bcch_reports),
            evidence,
        };
        private_output::publish_json_file(&root.join(&self.output), &report, || check_stop(stop))?;
        println!(
            "Verified {} GSM cells; decoded {} BCCH system-information messages.",
            report.evidence.cells.len(),
            bcch_reports
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parity_bits(data: &[u8], taps: &[usize]) -> Vec<u8> {
        let parity_len = taps.iter().copied().max().unwrap();
        let mut work = data.to_vec();
        work.resize(data.len() + parity_len, 0);
        for index in 0..data.len() {
            if work[index] == 1 {
                for &tap in taps {
                    work[index + tap] ^= 1;
                }
            }
        }
        work[data.len()..].iter().map(|bit| bit ^ 1).collect()
    }

    fn conv_encode(bits: &[u8]) -> Vec<u8> {
        let mut coded = Vec::with_capacity(bits.len() * 2);
        let at = |index: i32| -> u8 {
            if index < 0 {
                0
            } else {
                bits[usize::try_from(index).unwrap()]
            }
        };
        for index in 0..bits.len() as i32 {
            coded.push(at(index) ^ at(index - 3) ^ at(index - 4));
            coded.push(at(index) ^ at(index - 1) ^ at(index - 3) ^ at(index - 4));
        }
        coded
    }

    fn sch_burst(bsic: u8, t1: u16, t2: u8, t3p: u8) -> [u8; BURST_BITS] {
        let mut data = [0_u8; 25];
        let ncc = bsic >> 3;
        let bcc = bsic & 7;
        data[7] = (ncc >> 2) & 1;
        data[6] = (ncc >> 1) & 1;
        data[5] = ncc & 1;
        data[4] = (bcc >> 2) & 1;
        data[3] = (bcc >> 1) & 1;
        data[2] = bcc & 1;
        data[1] = ((t1 >> 10) & 1) as u8;
        data[0] = ((t1 >> 9) & 1) as u8;
        for (offset, index) in [15, 14, 13, 12, 11, 10, 9, 8].into_iter().enumerate() {
            data[index] = ((t1 >> (8 - offset)) & 1) as u8;
        }
        data[23] = (t1 & 1) as u8;
        for (offset, index) in [22, 21, 20, 19, 18].into_iter().enumerate() {
            data[index] = (t2 >> (4 - offset)) & 1;
        }
        data[17] = (t3p >> 2) & 1;
        data[16] = (t3p >> 1) & 1;
        data[24] = t3p & 1;
        let mut block = data.to_vec();
        block.extend(parity_bits(&data, &[0, 2, 4, 5, 6, 8, 10]));
        block.extend([0; 4]);
        let coded = conv_encode(&block);
        let mut burst = [0_u8; BURST_BITS];
        burst[3..42].copy_from_slice(&coded[..39]);
        burst[42..106].copy_from_slice(&SCH_TRAINING);
        burst[106..145].copy_from_slice(&coded[39..]);
        burst
    }

    fn bcch_bursts(bytes: &[u8; 23], bcc: u8) -> [[u8; BURST_BITS]; 4] {
        let mut bits = Vec::new();
        for byte in bytes {
            for shift in 0..8 {
                bits.push((byte >> shift) & 1);
            }
        }
        let mut block = bits.clone();
        block.extend(parity_bits(&bits, &[0, 14, 17, 23, 37, 40]));
        block.extend([0; 4]);
        let coded = conv_encode(&block);
        let mut interleaved = [[0_u8; 114]; 4];
        for (k, &bit) in coded.iter().enumerate() {
            let burst = k % 4;
            let j = 2 * ((49 * k) % 57) + ((k % 8) / 4);
            interleaved[burst][j] = bit;
        }
        std::array::from_fn(|burst| {
            let mut bits = [0_u8; BURST_BITS];
            bits[3..60].copy_from_slice(&interleaved[burst][..57]);
            bits[61..87].copy_from_slice(&TSC_SET1[usize::from(bcc & 7)]);
            bits[88..145].copy_from_slice(&interleaved[burst][57..]);
            bits
        })
    }

    fn add_burst(samples: &mut [Complex32], start_center: f64, bits: &[u8; BURST_BITS]) {
        let samples_per_symbol = 24.0 / 13.0;
        let mut alphas = Vec::with_capacity(BURST_BITS);
        let mut previous = 1_u8;
        for &bit in bits {
            let encoded = bit ^ previous;
            alphas.push(if encoded == 0 { 1.0_f32 } else { -1.0 });
            previous = bit;
        }
        let mut phases = Vec::with_capacity(BURST_BITS + 2);
        phases.push(0.0_f32);
        let mut phase = 0.0_f32;
        for alpha in &alphas {
            phase += alpha * std::f32::consts::FRAC_PI_2;
            phases.push(phase);
        }
        let dummy_alpha = if (1 ^ previous) == 0 { 1.0 } else { -1.0 };
        phases.push(phase + dummy_alpha * std::f32::consts::FRAC_PI_2);
        // phases[0] is the dummy center before bit 0; phases[i+1] is bit i.
        for segment in 0..phases.len() - 1 {
            let segment_start = start_center + (segment as f64 - 1.0) * samples_per_symbol;
            let segment_end = start_center + segment as f64 * samples_per_symbol;
            let first = segment_start.ceil() as i64;
            let last = segment_end.floor() as i64;
            for sample in first..=last {
                if sample < 0 || sample as usize >= samples.len() {
                    continue;
                }
                let fraction = ((sample as f64 - segment_start) / samples_per_symbol) as f32;
                let value = phases[segment] + (phases[segment + 1] - phases[segment]) * fraction;
                samples[sample as usize] += Complex32::from_polar(1.0, value);
            }
        }
    }

    #[test]
    fn retries_after_an_fcch_with_a_missing_sch() {
        let frame = FRAME_SYMBOLS as f64 * 24.0 / 13.0;
        let first = 1000.0;
        let later = first + 10.0 * frame;
        let mut samples = vec![Complex32::default(); (later + 2.0 * frame) as usize];
        add_burst(&mut samples, first, &[0; BURST_BITS]);
        add_burst(&mut samples, later, &[0; BURST_BITS]);
        add_burst(&mut samples, later + frame, &sch_burst(0o25, 1, 1, 0));
        let result = find_synchronization(&samples, &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        assert_eq!(result.info.bsic, 0o25);
    }

    #[test]
    fn recovers_sch_and_si3_from_synthetic_waveform() {
        let samples_per_symbol = 24.0 / 13.0;
        let fcch_start = 1000.0;
        let sch_start = fcch_start + FRAME_SYMBOLS as f64 * samples_per_symbol;
        let total_symbols = 6 * FRAME_SYMBOLS + 200;
        let mut samples =
            vec![Complex32::default(); (total_symbols as f64 * samples_per_symbol) as usize + 1000];
        add_burst(&mut samples, fcch_start, &[0; BURST_BITS]);
        // FN 1327 gives T1=1, T2=1, T3=1 (SCH frame in the 51-multiframe).
        add_burst(&mut samples, sch_start, &sch_burst(0o25, 1, 1, 0));

        let mut si3 = [0_u8; 23];
        si3[0] = (18 << 2) | 1;
        si3[1] = 6;
        si3[2] = 0x1b;
        si3[3] = 0x12;
        si3[4] = 0x34;
        si3[5] = 0x13;
        si3[6] = 0x00;
        si3[7] = 0x62;
        si3[8] = 0x12;
        si3[9] = 0x34;
        for (index, burst) in bcch_bursts(&si3, 5).iter().enumerate() {
            let start = sch_start + ((index + 1) * FRAME_SYMBOLS) as f64 * samples_per_symbol;
            add_burst(&mut samples, start, burst);
        }

        let resampled = resample_to_four_samples_per_symbol(&samples);
        let expected_sch = (sch_start * 13.0 / 6.0).round() as usize;
        let burst = demod_burst(&resampled, expected_sch).unwrap();
        let training_errors = burst.hard[42..106]
            .iter()
            .zip(SCH_TRAINING)
            .filter(|pair| *pair.0 != pair.1)
            .count();
        assert_eq!(training_errors, 0);
        assert_eq!(decode_sch(&burst).unwrap().frame_number, 1327);
        let fcch = find_fcch(&resampled).expect("FCCH candidate");
        assert!(
            fcch.sample
                .abs_diff((fcch_start * 13.0 / 6.0).round() as usize)
                < 500,
            "FCCH sample {} score {} CFO {}",
            fcch.sample,
            fcch.score,
            fcch.carrier_offset_hz
        );

        let mut derotated = resampled.clone();
        derotate(&mut derotated, fcch.carrier_offset_hz);
        let derotated_burst = demod_burst(&derotated, expected_sch).unwrap();
        let derotated_errors = derotated_burst.hard[42..106]
            .iter()
            .zip(SCH_TRAINING)
            .filter(|pair| *pair.0 != pair.1)
            .count();
        assert_eq!(derotated_errors, 0);
        assert!(decode_sch(&derotated_burst).is_some());
        let mut best = (usize::MAX, 0_usize);
        for start in expected_sch.saturating_sub(720)..=expected_sch + 720 {
            let Some(candidate) = demod_burst(&derotated, start) else {
                continue;
            };
            let errors = candidate.hard[42..106]
                .iter()
                .zip(SCH_TRAINING)
                .filter(|pair| *pair.0 != pair.1)
                .count();
            if errors < best.0 {
                best = (errors, start);
            }
        }
        assert_eq!(
            best.0, 0,
            "best SCH start {} expected {}",
            best.1, expected_sch
        );
        let evidence = analyze(&samples, &AtomicBool::new(false)).unwrap();
        assert_eq!(evidence.cells.len(), 1);
        let cell = &evidence.cells[0];
        assert_eq!(cell.synchronization.bsic, 0o25);
        assert_eq!(cell.synchronization.ncc, 2);
        assert_eq!(cell.synchronization.bcc, 5);
        assert_eq!(cell.synchronization.frame_number, 1327);
        assert_eq!(cell.bcch_messages.len(), 1);
        assert_eq!(cell.bcch_messages[0].cell_identity, Some(0x1234));
        assert_eq!(
            cell.bcch_messages[0].location_area.as_ref().unwrap().lac,
            0x1234
        );
    }
}
