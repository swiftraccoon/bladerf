//! Check other-SI windows selected by the decoded SIB1.
use super::pdsch::{transport_block_size, vrb_to_prb};
use super::{
    Dci, DownlinkSlot, SlotOccasion, enumerate_frames, numerology, tones_within_capture, type0_slot,
};
use crate::SAMPLE_RATE;
use crate::dsp::Iq16;
use crate::nr::coreset::Sib1SearchCandidate;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};

/// Coverage state for one SIB1-scheduled NR SI entry in a finite dwell.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::nr) enum SiCoverage {
    Decoded,
    WindowOutsideDwell,
    OutsideCaptureBand,
    UnsupportedSearchSpace,
    UnsupportedPdschAllocation,
    SsbOverlapNotAttempted,
    NoEligibleSlot,
    DecodeFailed,
    UnsupportedSchedule,
    AttemptLimit,
}

/// One distinct CRC- and UPER-confirmed NR other-SI message.
#[derive(Clone, Debug, serde::Serialize)]
pub(in crate::nr) struct SystemInformationOccurrence {
    pub(in crate::nr) physical_cell_id: u16,
    pub(in crate::nr) system_frame_number: u16,
    pub(in crate::nr) slot: usize,
    pub(in crate::nr) window_offset_slots: usize,
    pub(in crate::nr) mcs: u8,
    pub(in crate::nr) transport_block_bits: usize,
    pub(in crate::nr) aggregation: u16,
    pub(in crate::nr) first_cce: u16,
    pub(in crate::nr) system_information_indicator: u8,
    pub(in crate::nr) system_information: crate::nr::si::SystemInformation,
}

/// Evidence for one entry in SIB1 `schedulingInfoList` order.
#[derive(Clone, Debug, serde::Serialize)]
pub(in crate::nr) struct SystemInformationEvidence {
    pub(in crate::nr) physical_cell_id: u16,
    pub(in crate::nr) scheduling_entry_number: usize,
    pub(in crate::nr) expected_sib_types: Vec<String>,
    pub(in crate::nr) broadcasting: bool,
    pub(in crate::nr) coverage: SiCoverage,
    pub(in crate::nr) decode_attempts: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(in crate::nr) occurrences: Vec<SystemInformationOccurrence>,
}

const MAX_SI_DECODE_ATTEMPTS: usize = 512;

pub(super) fn nr_si_window_offset(
    entry_zero_based: usize,
    window_slots: usize,
    period_frames: usize,
    slots_per_frame: usize,
    sfn: usize,
    slot: usize,
) -> Option<usize> {
    if window_slots == 0 || period_frames == 0 || slots_per_frame == 0 {
        return None;
    }
    let start = entry_zero_based.checked_mul(window_slots)?;
    if start / slots_per_frame >= period_frames {
        return None;
    }
    let period_slots = period_frames * slots_per_frame;
    let cycle_position = (sfn % period_frames) * slots_per_frame + slot;
    let offset = (cycle_position + period_slots - start) % period_slots;
    (offset < window_slots).then_some(offset)
}

pub(super) fn allocation_overlaps_candidate_ssb(
    dci: &Dci,
    candidate: &Sib1SearchCandidate,
    ss_ref_hz: u64,
    ssb_scs_hz: u32,
    common_scs_hz: u32,
    slot_index: usize,
    pattern: &[usize; 8],
) -> bool {
    let resource_blocks = usize::from(candidate.coreset.resource_blocks);
    let physical_rbs: Vec<usize> = (dci.rb_start..dci.rb_start + dci.rb_length)
        .map(|vrb| vrb_to_prb(vrb, resource_blocks, dci.vrb_interleaved))
        .collect();
    let Some((&pdsch_first_rb, &pdsch_last_rb)) =
        physical_rbs.iter().min().zip(physical_rbs.iter().max())
    else {
        return true;
    };
    let ssb_lowest_hz = ss_ref_hz as i64 - 120 * i64::from(ssb_scs_hz);
    let rb_width_hz = 12 * i64::from(common_scs_hz);
    let ssb_first_rb =
        (ssb_lowest_hz - candidate.coreset.lowest_subcarrier_hz as i64).div_euclid(rb_width_hz);
    let ssb_width_hz = 240 * i64::from(ssb_scs_hz);
    let ssb_rb_count = (ssb_width_hz + rb_width_hz - 1) / rb_width_hz;
    let ssb_last_rb = ssb_first_rb + ssb_rb_count - 1;
    if i64::try_from(pdsch_last_rb).unwrap_or(i64::MAX) < ssb_first_rb
        || i64::try_from(pdsch_first_rb).unwrap_or(i64::MAX) > ssb_last_rb
    {
        return false;
    }
    let half_frame_symbols = match common_scs_hz {
        15_000 => 70,
        30_000 => 140,
        _ => return true,
    };
    let allocation_start = slot_index * 14 + dci.start_symbol;
    let allocation_end = allocation_start + dci.symbol_length;
    for half in 0..2 {
        for &ssb_first_symbol in pattern {
            let ssb_start = half * half_frame_symbols + ssb_first_symbol;
            if allocation_start < ssb_start + 4 && ssb_start < allocation_end {
                return true;
            }
        }
    }
    false
}

/// Search Type0 occasions for SIB1-scheduled other system information.
///
/// Other-SI decoding requires SearchSpace#0 to be explicitly
/// configured on the initial BWP, the default PDSCH time-domain table,
/// and a PDSCH allocation that cannot overlap any candidate SSB position.
/// Unsupported configurations are reported per scheduling entry rather than
/// decoded under the wrong rate-matching assumption.
#[allow(
    clippy::too_many_arguments,
    reason = "physical-layer inputs are distinct quantities"
)]
pub(in crate::nr) fn search_system_information(
    iq: &[Iq16],
    center_hz: u64,
    ss_ref_hz: u64,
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
    sib1: &crate::nr::sib1_uper::Sib1,
    stop: &AtomicBool,
) -> Vec<SystemInformationEvidence> {
    let Some(scheduling) = sib1.si_scheduling.as_ref() else {
        return Vec::new();
    };
    let mut evidence: Vec<SystemInformationEvidence> = scheduling
        .entries
        .iter()
        .enumerate()
        .map(|(index, entry)| SystemInformationEvidence {
            physical_cell_id: pci,
            scheduling_entry_number: index + 1,
            expected_sib_types: entry
                .sib_types
                .iter()
                .map(|item| item.sib_type.clone())
                .collect(),
            broadcasting: entry.broadcasting,
            coverage: SiCoverage::UnsupportedSchedule,
            decode_attempts: 0,
            occurrences: Vec::new(),
        })
        .collect();
    if evidence.is_empty() {
        return evidence;
    }

    let first_tone_hz = candidate.coreset.lowest_subcarrier_hz as f64 - center_hz as f64
        + f64::from(carrier_offset_hz);
    if !tones_within_capture(
        first_tone_hz,
        common_scs_hz,
        usize::from(candidate.coreset.resource_blocks) * 12,
    ) {
        for entry in &mut evidence {
            entry.coverage = SiCoverage::OutsideCaptureBand;
        }
        return evidence;
    }
    let Some(downlink) = sib1.downlink_config_common.as_ref() else {
        for entry in &mut evidence {
            entry.coverage = SiCoverage::UnsupportedSearchSpace;
        }
        return evidence;
    };
    let pdcch = downlink.initial_downlink_bwp.pdcch_config_common.as_ref();
    let search_space_id = pdcch.and_then(|config| config.search_space_other_system_information);
    if search_space_id != Some(0) {
        for entry in &mut evidence {
            entry.coverage = SiCoverage::UnsupportedSearchSpace;
        }
        return evidence;
    }
    if downlink
        .initial_downlink_bwp
        .pdsch_time_domain_allocations
        .as_ref()
        .is_some_and(|allocations| !allocations.is_empty())
    {
        for entry in &mut evidence {
            entry.coverage = SiCoverage::UnsupportedPdschAllocation;
        }
        return evidence;
    }

    let Some(mu_common) = numerology(common_scs_hz) else {
        return evidence;
    };
    let slots_per_frame = 10_usize << mu_common;
    let window_slots = usize::try_from(scheduling.window_length_slots).unwrap_or(usize::MAX);
    let valid_schedule: Vec<bool> = scheduling
        .entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            window_slots > 0
                && entry.periodicity_frames > 0
                && index * window_slots / slots_per_frame < usize::from(entry.periodicity_frames)
        })
        .collect();
    let mut window_seen = vec![false; evidence.len()];
    let mut eligible_seen = vec![false; evidence.len()];
    let mut ssb_gated = vec![false; evidence.len()];
    let mut seen_bytes: Vec<BTreeSet<Vec<u8>>> = vec![BTreeSet::new(); evidence.len()];
    let frame_samples = f64::from(SAMPLE_RATE) / 100.0;
    let slot_samples = frame_samples / slots_per_frame as f64;
    let mut total_attempts = 0_usize;
    let mut scan_incomplete = false;

    'frames: for (mut frame_start, mut sfn, pattern) in enumerate_frames(
        pss_start_input,
        ssb_index,
        ssb_scs_hz,
        system_frame_number,
        half_frame,
    ) {
        while frame_start < iq.len() as f64 {
            for slot in 0..slots_per_frame {
                if stop.load(Ordering::Relaxed) {
                    scan_incomplete = true;
                    break 'frames;
                }
                let slot_cp_start = frame_start + slot as f64 * slot_samples;
                if slot_cp_start + slot_samples <= 0.0 || slot_cp_start >= iq.len() as f64 {
                    continue;
                }
                for index in 0..evidence.len() {
                    if !valid_schedule[index] {
                        continue;
                    }
                    let Some(window_offset) = nr_si_window_offset(
                        index,
                        window_slots,
                        usize::from(scheduling.entries[index].periodicity_frames),
                        slots_per_frame,
                        sfn as usize,
                        slot,
                    ) else {
                        continue;
                    };
                    window_seen[index] = true;
                    if !type0_slot(candidate, sfn, slot, slots_per_frame) {
                        continue;
                    }
                    eligible_seen[index] = true;
                    if total_attempts >= MAX_SI_DECODE_ATTEMPTS {
                        scan_incomplete = true;
                        break 'frames;
                    }
                    let downlink_slot = DownlinkSlot {
                        iq,
                        first_tone_hz,
                        scs_hz: common_scs_hz,
                        occasion: SlotOccasion {
                            start: slot_cp_start,
                            index: slot,
                            sfn: sfn as u16,
                        },
                        pci,
                        candidate,
                        dmrs_type_a_position,
                    };
                    let Some(grid) = downlink_slot.control_grid() else {
                        continue;
                    };
                    total_attempts += 1;
                    evidence[index].decode_attempts += 1;
                    for (dci, rnti) in downlink_slot.grants(&grid) {
                        if rnti != 0xffff || dci.system_information_indicator != Some(1) {
                            continue;
                        }
                        if allocation_overlaps_candidate_ssb(
                            &dci,
                            candidate,
                            ss_ref_hz,
                            ssb_scs_hz,
                            common_scs_hz,
                            slot,
                            &pattern,
                        ) {
                            ssb_gated[index] = true;
                            continue;
                        }
                        let Some(bytes) = downlink_slot.transport(&dci, rnti) else {
                            continue;
                        };
                        if !seen_bytes[index].insert(bytes.clone()) {
                            continue;
                        }
                        if let Some(system_information) = crate::nr::si::parse(&bytes) {
                            evidence[index]
                                .occurrences
                                .push(SystemInformationOccurrence {
                                    physical_cell_id: pci,
                                    system_frame_number: sfn as u16,
                                    slot,
                                    window_offset_slots: window_offset,
                                    mcs: dci.mcs,
                                    transport_block_bits: transport_block_size(
                                        &dci,
                                        dmrs_type_a_position,
                                    )
                                    .unwrap_or(0),
                                    aggregation: dci.aggregation,
                                    first_cce: dci.first_cce,
                                    system_information_indicator: 1,
                                    system_information,
                                });
                        }
                    }
                }
            }
            frame_start += frame_samples;
            sfn = (sfn + 1) % 1024;
        }
    }

    for (index, entry) in evidence.iter_mut().enumerate() {
        entry.coverage = if !valid_schedule[index] {
            SiCoverage::UnsupportedSchedule
        } else if !entry.occurrences.is_empty() {
            SiCoverage::Decoded
        } else if scan_incomplete {
            SiCoverage::AttemptLimit
        } else if !window_seen[index] {
            SiCoverage::WindowOutsideDwell
        } else if !eligible_seen[index] {
            SiCoverage::NoEligibleSlot
        } else if ssb_gated[index] {
            SiCoverage::SsbOverlapNotAttempted
        } else {
            SiCoverage::DecodeFailed
        };
    }
    evidence
}
