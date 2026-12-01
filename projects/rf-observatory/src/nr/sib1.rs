//! NR SIB1 search from a synchronized SS/PBCH block.
//!
//! The first stage supports FR1 SSB/common SCS pairs whose CORESET0 fits in
//! the retained 20 MSps capture. CORESET and PDCCH procedures follow
//! TS 38.211 §§7.3.2/7.4.1.3 and TS 38.213 §§10.1/13; DCI format 1_0 with
//! SI-RNTI follows TS 38.212 §7.3.1.2.1.

mod pdcch;
mod pdsch;
mod system_information;

use pdcch::{Dci, DciKind, decode_pdcch};
use pdsch::{decode_pdsch_transport, pdsch_llrs, transport_block_size};
use std::collections::BTreeSet;
use std::f32::consts::FRAC_1_SQRT_2;
use std::f64::consts::TAU;
pub(super) use system_information::{SystemInformationEvidence, search_system_information};

use rustfft::num_complex::Complex32;
use sha2::{Digest, Sha256};

use super::coreset::Sib1SearchCandidate;
use crate::SAMPLE_RATE;
use crate::dsp::{Iq16, gold};

const WINDOW_ADVANCE_INPUT_SAMPLES: f64 = 8.0;

fn numerology(scs_hz: u32) -> Option<u32> {
    match scs_hz {
        15_000 => Some(0),
        30_000 => Some(1),
        _ => None,
    }
}

fn cp_ratio(global_symbol: usize, mu: u32) -> f64 {
    if global_symbol.is_multiple_of(7 << mu) {
        160.0 / 2048.0
    } else {
        144.0 / 2048.0
    }
}

/// Useful-symbol starts in input samples relative to a slot CP start.
/// `global_base` is the symbol index of the slot within its radio frame.
fn symbol_useful_starts(slot_cp_start: f64, scs_hz: u32, global_base: usize) -> Vec<f64> {
    let mu = numerology(scs_hz).unwrap_or(0);
    let useful_samples = f64::from(SAMPLE_RATE) / f64::from(scs_hz);
    let mut starts = Vec::with_capacity(14);
    let mut cursor = slot_cp_start;
    for symbol in 0..14 {
        cursor += cp_ratio(global_base + symbol, mu) * useful_samples;
        starts.push(cursor);
        cursor += useful_samples;
    }
    starts
}

/// Offset in seconds from a radio-frame CP start to a useful-symbol start.
fn useful_offset_sec(global_symbol: usize, scs_hz: u32) -> f64 {
    let mu = numerology(scs_hz).unwrap_or(0);
    let useful = 1.0 / f64::from(scs_hz);
    let mut offset = cp_ratio(global_symbol, mu) * useful;
    for symbol in 0..global_symbol {
        offset += useful * (1.0 + cp_ratio(symbol, mu));
    }
    offset
}

fn ssb_first_symbol_patterns(scs_hz: u32) -> Vec<[usize; 8]> {
    match scs_hz {
        15_000 => vec![[2, 8, 16, 22, 30, 36, 44, 50]],
        30_000 => vec![
            [4, 8, 16, 20, 32, 36, 44, 48],
            [2, 8, 30, 36, 58, 64, 86, 92],
        ],
        _ => Vec::new(),
    }
}

fn half_frame_cp_start_from_pss(
    pss_useful_start: f64,
    ssb_index: u8,
    scs_hz: u32,
    pattern: &[usize; 8],
) -> Option<f64> {
    let first_symbol = *pattern.get(usize::from(ssb_index))?;
    Some(pss_useful_start - useful_offset_sec(first_symbol, scs_hz) * f64::from(SAMPLE_RATE))
}

struct SlotGrid {
    // [symbol][tone]
    symbols: Vec<Vec<Complex32>>,
    channels: Vec<Vec<Complex32>>,
}

fn tones_within_capture(first_tone_hz: f64, scs_hz: u32, tone_count: usize) -> bool {
    if tone_count == 0 || !first_tone_hz.is_finite() {
        return false;
    }
    let half_sample_rate_hz = f64::from(SAMPLE_RATE) / 2.0;
    let last_tone_hz = first_tone_hz + f64::from(scs_hz) * (tone_count - 1) as f64;
    first_tone_hz >= -half_sample_rate_hz && last_tone_hz < half_sample_rate_hz
}

fn extract_symbol(
    iq: &[Iq16],
    first_tone_hz: f64,
    scs_hz: u32,
    useful_start: f64,
    tone_count: usize,
) -> Option<Vec<Complex32>> {
    if !tones_within_capture(first_tone_hz, scs_hz, tone_count) {
        return None;
    }
    let sample_rate = f64::from(SAMPLE_RATE);
    let duration = sample_rate / f64::from(scs_hz);
    let start = useful_start - WINDOW_ADVANCE_INPUT_SAMPLES;
    if start < 0.0 {
        return None;
    }
    let end = start + duration;
    let first = start.floor() as usize;
    let last = end.ceil() as usize;
    let samples = iq.get(first..last)?;
    let mut weighted: Vec<Complex32> = samples
        .iter()
        .map(|sample| Complex32::new(f32::from(sample.i), f32::from(sample.q)))
        .collect();
    *weighted.first_mut()? *= (first as f64 + 1.0 - start) as f32;
    *weighted.last_mut()? *= (end - (last - 1) as f64) as f32;
    let advance = -TAU / sample_rate;
    Some(
        (0..tone_count)
            .map(|tone| {
                let frequency = first_tone_hz + f64::from(scs_hz) * tone as f64;
                let step = Complex32::from_polar(1.0, (advance * frequency) as f32);
                let mut oscillator = Complex32::new(1.0, 0.0);
                let mut sum = Complex32::default();
                for &sample in &weighted {
                    sum += oscillator * sample;
                    oscillator *= step;
                }
                let window_phase = -TAU * frequency * (first as f64 - useful_start) / sample_rate;
                sum * Complex32::from_polar(1.0, window_phase as f32) / duration as f32
            })
            .collect(),
    )
}

fn interpolate_frequency(
    positions: &[usize],
    samples: &[Complex32],
    tone_count: usize,
) -> Vec<Complex32> {
    let phase_step = |left: usize, right: usize| {
        (samples[left].conj() * samples[right]).arg() / (positions[right] - positions[left]) as f32
    };
    (0..tone_count)
        .map(|tone| {
            if tone <= positions[0] {
                samples[0]
                    * Complex32::from_polar(
                        1.0,
                        phase_step(0, 1) * (tone as f32 - positions[0] as f32),
                    )
            } else if tone >= *positions.last().unwrap() {
                let last = positions.len() - 1;
                samples[last]
                    * Complex32::from_polar(
                        1.0,
                        phase_step(last - 1, last) * (tone as f32 - positions[last] as f32),
                    )
            } else {
                let upper = positions
                    .iter()
                    .position(|&position| tone <= position)
                    .unwrap_or(positions.len() - 1);
                let lower = upper - 1;
                let weight =
                    (tone - positions[lower]) as f32 / (positions[upper] - positions[lower]) as f32;
                samples[lower] * (1.0 - weight) + samples[upper] * weight
            }
        })
        .collect()
}

fn dmrs_reference(pci: u16, slot: usize, symbol: usize, count: usize) -> Vec<Complex32> {
    let cell = u64::from(pci);
    let seed = ((131_072 * (slot * 14 + symbol + 1) as u64 * (2 * cell + 1) + 2 * cell)
        & 0x7fff_ffff) as u32;
    let mut sequence = gold(seed);
    (0..count)
        .map(|_| {
            let re = 1.0 - 2.0 * f32::from(sequence.next().unwrap_or(0));
            let im = 1.0 - 2.0 * f32::from(sequence.next().unwrap_or(0));
            Complex32::new(re, im) * FRAC_1_SQRT_2
        })
        .collect()
}

#[expect(
    clippy::too_many_arguments,
    reason = "physical-layer inputs are distinct quantities"
)]
fn extract_slot(
    iq: &[Iq16],
    first_tone_hz: f64,
    scs_hz: u32,
    slot_cp_start: f64,
    slot_index: usize,
    pci: u16,
    tone_count: usize,
    symbols: &[usize],
) -> Option<SlotGrid> {
    let starts = symbol_useful_starts(slot_cp_start, scs_hz, slot_index * 14);
    let mut grid_symbols = Vec::with_capacity(symbols.len());
    let mut channels = Vec::with_capacity(symbols.len());
    for &symbol in symbols {
        let tones = extract_symbol(iq, first_tone_hz, scs_hz, starts[symbol], tone_count)?;
        let pilots: Vec<usize> = (0..tone_count).filter(|tone| tone % 4 == 1).collect();
        let references = dmrs_reference(pci, slot_index, symbol, pilots.len());
        let samples: Vec<Complex32> = pilots
            .iter()
            .zip(&references)
            .map(|(&tone, reference)| tones[tone] * reference.conj())
            .collect();
        channels.push(interpolate_frequency(&pilots, &samples, tone_count));
        grid_symbols.push(tones);
    }
    Some(SlotGrid {
        symbols: grid_symbols,
        channels,
    })
}

/// One CRC-confirmed NR SIB1 with its scheduling DCI.
#[derive(Clone, Debug, serde::Serialize)]
pub(super) struct Sib1Evidence {
    pub(super) physical_cell_id: u16,
    pub(super) sib1: super::sib1_uper::Sib1,
    pub(super) transport_sha256: String,
    pub(super) mcs: u8,
    pub(super) transport_block_bits: usize,
    pub(super) aggregation: u16,
    pub(super) first_cce: u16,
}

/// FR1 timing hypotheses derived from one synchronized SS/PBCH block.
struct MonitoringGeometry {
    pss_start_input: f64,
    ssb_index: u8,
    ssb_scs_hz: u32,
    system_frame_number: u16,
    half_frame: bool,
    common_scs_hz: u32,
}
#[derive(Clone, Copy)]
struct SlotOccasion {
    start: f64,
    sfn: u16,
    index: usize,
}
impl MonitoringGeometry {
    fn slots(&self, candidate: &Sib1SearchCandidate, input_samples: usize) -> Vec<SlotOccasion> {
        let mut occasions = Vec::new();
        let Some(mu) = numerology(self.common_scs_hz) else {
            return occasions;
        };
        let slots_per_frame = 10 << mu;
        let frame_samples = f64::from(SAMPLE_RATE) / 100.0;
        let slot_samples = frame_samples / slots_per_frame as f64;
        for (mut start, mut sfn, _) in enumerate_frames(
            self.pss_start_input,
            self.ssb_index,
            self.ssb_scs_hz,
            self.system_frame_number,
            self.half_frame,
        ) {
            while start < input_samples as f64 {
                for slot in 0..slots_per_frame {
                    let slot_start = start + slot as f64 * slot_samples;
                    if slot_start < -slot_samples
                        || slot_start >= input_samples as f64
                        || !type0_slot(candidate, sfn, slot, slots_per_frame)
                    {
                        continue;
                    }
                    occasions.push(SlotOccasion {
                        start: slot_start,
                        sfn: sfn as u16,
                        index: slot,
                    });
                }
                start += frame_samples;
                sfn = (sfn + 1) % 1024;
            }
        }
        occasions
    }
}
/// Pattern 1 spans the first slot and its successor, including frame wrap.
fn type0_slot(
    candidate: &Sib1SearchCandidate,
    sfn: i64,
    slot: usize,
    slots_per_frame: usize,
) -> bool {
    let first = usize::from(candidate.search_space.frame_parity) * slots_per_frame
        + usize::from(candidate.search_space.first_slot);
    let now = (sfn as usize % 2) * slots_per_frame + slot;
    now == first || now == (first + 1) % (2 * slots_per_frame)
}
/// Search Type0 occasions for SIB1 starting from one SSB observation.
/// At 30 kHz both Case B and Case C first-symbol patterns are tried.
#[allow(
    clippy::too_many_arguments,
    reason = "physical-layer inputs are distinct quantities"
)]
pub(super) fn search(
    iq: &[Iq16],
    center_hz: u64,
    pci: u16,
    pss_start_input: f64,
    carrier_offset_hz: f32,
    ssb_scs_hz: u32,
    common_scs_hz: u32,
    ssb_index: u8,
    system_frame_number: u16,
    half_frame: bool,
    dmrs_type_a_position: u8,
    candidate: &Sib1SearchCandidate,
    attach_system_information_tail: bool,
) -> Option<Sib1Evidence> {
    let first_tone_hz = candidate.coreset.lowest_subcarrier_hz as f64 - center_hz as f64
        + f64::from(carrier_offset_hz);
    let geometry = MonitoringGeometry {
        pss_start_input,
        ssb_index,
        ssb_scs_hz,
        system_frame_number,
        half_frame,
        common_scs_hz,
    };
    for occasion in geometry.slots(candidate, iq.len()) {
        let slot = DownlinkSlot {
            iq,
            first_tone_hz,
            scs_hz: common_scs_hz,
            occasion,
            pci,
            candidate,
            dmrs_type_a_position,
        };
        let Some(grid) = slot.control_grid() else {
            continue;
        };
        for (dci, rnti) in slot.grants(&grid) {
            if rnti != 0xffff || dci.system_information_indicator != Some(0) {
                continue;
            }
            let Some(bytes) = slot.transport(&dci, rnti) else {
                continue;
            };
            let Some(mut sib1) = super::sib1_uper::parse(&bytes) else {
                continue;
            };
            if attach_system_information_tail {
                super::sib1_uper::attach_system_information(&mut sib1, &bytes);
            }
            return Some(Sib1Evidence {
                physical_cell_id: pci,
                sib1,
                transport_sha256: format!("{:x}", Sha256::digest(&bytes)),
                mcs: dci.mcs,
                transport_block_bits: bytes.len() * 8,
                aggregation: dci.aggregation,
                first_cce: dci.first_cce,
            });
        }
    }
    None
}

/// One count-only paging decode (or short-message-only occasion).
#[derive(Clone, Debug, serde::Serialize)]
pub(super) struct PagingEvidence {
    #[serde(flatten)]
    occasion: Occasion,
    pub(super) physical_cell_id: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) summary: Option<super::paging_uper::PagingSummary>,
    pub(super) short_message_indicator: u8,
    pub(super) short_message: u8,
}

/// One MAC RAR decode with recovered RA-RNTI.
#[derive(Clone, Debug, serde::Serialize)]
pub(super) struct RarEvidence {
    #[serde(flatten)]
    occasion: Occasion,
    pub(super) physical_cell_id: u16,
    pub(super) ra_rnti: u16,
    pub(super) summary: super::mac_rar::RarSummary,
}

/// A scheduled downlink slot, sharing one CORESET and synchronization origin.
struct DownlinkSlot<'a> {
    iq: &'a [Iq16],
    first_tone_hz: f64,
    scs_hz: u32,
    occasion: SlotOccasion,
    pci: u16,
    candidate: &'a Sib1SearchCandidate,
    dmrs_type_a_position: u8,
}

impl DownlinkSlot<'_> {
    fn control_grid(&self) -> Option<SlotGrid> {
        let first = usize::from(self.candidate.search_space.first_symbol);
        let coreset = &self.candidate.coreset;
        let symbols: Vec<_> = (first..first + usize::from(coreset.symbols)).collect();
        extract_slot(
            self.iq,
            self.first_tone_hz,
            self.scs_hz,
            self.occasion.start,
            self.occasion.index,
            self.pci,
            usize::from(coreset.resource_blocks) * 12,
            &symbols,
        )
    }

    fn grants<'a>(&'a self, grid: &'a SlotGrid) -> impl Iterator<Item = (Dci, u16)> + 'a {
        self.candidate
            .pdcch_candidates
            .iter()
            .filter_map(move |grant| {
                decode_pdcch(
                    grid,
                    self.pci,
                    &self.candidate.coreset,
                    grant,
                    self.dmrs_type_a_position,
                )
            })
    }

    fn transport(&self, dci: &Dci, matched_rnti: u16) -> Option<Vec<u8>> {
        let transport_bits = transport_block_size(dci, self.dmrs_type_a_position)?;
        let llrs = pdsch_llrs(self, dci, matched_rnti)?;
        llrs.iter().find_map(|candidate| {
            decode_pdsch_transport(candidate, transport_bits, dci.redundancy_version)
        })
    }
}

fn enumerate_frames(
    pss_start_input: f64,
    ssb_index: u8,
    ssb_scs_hz: u32,
    system_frame_number: u16,
    half_frame: bool,
) -> Vec<(f64, i64, [usize; 8])> {
    let mut frames = Vec::new();
    for pattern in ssb_first_symbol_patterns(ssb_scs_hz) {
        let Some(half_frame_cp_start) =
            half_frame_cp_start_from_pss(pss_start_input, ssb_index, ssb_scs_hz, &pattern)
        else {
            continue;
        };
        let frame_samples = f64::from(SAMPLE_RATE) / 100.0;
        let mut frame_start =
            half_frame_cp_start - if half_frame { frame_samples / 2.0 } else { 0.0 };
        let mut sfn = i64::from(system_frame_number);
        while frame_start >= 0.0 {
            frame_start -= frame_samples;
            sfn = (sfn + 1023) % 1024;
        }

        frames.push((frame_start, sfn, pattern));
    }
    frames
}

/// Radio occasions identify duplicate hypotheses without merging separate messages.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, serde::Serialize)]
pub(super) struct Occasion {
    pub(super) system_frame_number: u16,
    pub(super) slot: usize,
}
/// Unique admitted monitoring slots for each decoder. A valid grant without a
/// transport block still counts as an examined occasion.
#[derive(Default)]
pub(super) struct Activity {
    pub(super) paging: std::collections::BTreeMap<(Occasion, u16), PagingEvidence>,
    pub(super) rar: std::collections::BTreeMap<(Occasion, u16, u16), RarEvidence>,
    pub(super) checked: BTreeSet<Occasion>,
}
#[expect(
    clippy::too_many_arguments,
    reason = "The observed SSB fixes timing and numerology, while the MIB selects the Type0 search space"
)]
pub(super) fn search_activity(
    iq: &[Iq16],
    center_hz: u64,
    pci: u16,
    pss_start_input: f64,
    carrier_offset_hz: f32,
    ssb_scs_hz: u32,
    common_scs_hz: u32,
    ssb_index: u8,
    system_frame_number: u16,
    half_frame: bool,
    dmrs_type_a_position: u8,
    candidate: &Sib1SearchCandidate,
    activity: &mut Activity,
) {
    let Some(mu) = numerology(common_scs_hz) else {
        return;
    };
    let first_tone_hz = candidate.coreset.lowest_subcarrier_hz as f64 - center_hz as f64
        + f64::from(carrier_offset_hz);
    let geometry = MonitoringGeometry {
        pss_start_input,
        ssb_index,
        ssb_scs_hz,
        system_frame_number,
        half_frame,
        common_scs_hz,
    };
    for occasion in geometry.slots(candidate, iq.len()) {
        let slot = DownlinkSlot {
            iq,
            first_tone_hz,
            scs_hz: common_scs_hz,
            occasion,
            pci,
            candidate,
            dmrs_type_a_position,
        };
        let Some(grid) = slot.control_grid() else {
            continue;
        };
        let occasion = Occasion {
            system_frame_number: occasion.sfn,
            slot: occasion.index,
        };
        activity.checked.insert(occasion);
        for (dci, rnti) in slot.grants(&grid) {
            if rnti == 0xfffe {
                let std::collections::btree_map::Entry::Vacant(entry) =
                    activity.paging.entry((occasion, dci.first_cce))
                else {
                    continue;
                };
                let indicator = dci.short_message_indicator.unwrap_or(0);
                let summary = match indicator {
                    2 => None,
                    1 | 3 => {
                        let Some(summary) = slot
                            .transport(&dci, rnti)
                            .and_then(|bytes| super::paging_uper::parse(&bytes))
                        else {
                            continue;
                        };
                        Some(summary)
                    }
                    _ => continue,
                };
                entry.insert(PagingEvidence {
                    physical_cell_id: pci,
                    occasion,
                    summary,
                    short_message_indicator: indicator,
                    short_message: dci.short_message.unwrap_or(0),
                });
            } else if DciKind::from_rnti(rnti) == Some(DciKind::Ra) {
                let ra_rnti = rnti;
                let std::collections::btree_map::Entry::Vacant(entry) =
                    activity.rar.entry((occasion, dci.first_cce, ra_rnti))
                else {
                    continue;
                };
                if let Some(summary) = slot
                    .transport(&dci, ra_rnti)
                    .and_then(|bytes| super::mac_rar::parse(&bytes, mu))
                {
                    entry.insert(RarEvidence {
                        physical_cell_id: pci,
                        occasion,
                        ra_rnti,
                        summary,
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
