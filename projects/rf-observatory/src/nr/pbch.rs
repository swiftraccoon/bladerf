//! Verify public FR1 broadcast blocks associated with admitted synchronization.

mod demod;
mod payload;
mod polar;

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;

use anyhow::Result;
use serde::Serialize;

use crate::SAMPLE_RATE;
use crate::dsp::Iq16;

use super::sib1_uper::InitialDownlinkBwp;
use super::{Cell, Observation, Profile, channel::Channelizer, check_stop, coreset, sib1};

/// Upper bound on public broadcast observations examined per replayed profile.
pub(crate) const MAX_OBSERVATIONS: usize = 64;

#[derive(Serialize)]
struct Interpretation {
    dmrs_index: u8,
    dmrs_score: f32,
    l_max: u8,
    mib: payload::Mib,
    sib1_search_candidates: Vec<coreset::Sib1SearchCandidate>,
}

#[derive(Serialize)]
pub(super) struct Frame {
    physical_cell_id: u16,
    pss_start_channel_sample: usize,
    interpretations: Vec<Interpretation>,
}

/// Aggregate CRC-valid interpretations for one candidate SSB position.
/// A frame with both `L_max` interpretations contributes to each group.
#[derive(Clone, Copy, Serialize)]
pub(super) struct SsbMeasurement {
    physical_cell_id: u16,
    ssb_index: u8,
    l_max: u8,
    interpretation_count: usize,
    strongest_dmrs_score: f32,
    mean_dmrs_score: f32,
}

fn select_candidates<'a>(
    candidates: Vec<(u16, &'a Observation)>,
    limit: usize,
) -> Vec<(u16, &'a Observation)> {
    if candidates.len() <= limit {
        return candidates;
    }
    let mut by_cell: BTreeMap<u16, Vec<&'a Observation>> = BTreeMap::new();
    for (physical_cell_id, observation) in candidates {
        by_cell
            .entry(physical_cell_id)
            .or_default()
            .push(observation);
    }
    for observations in by_cell.values_mut() {
        observations
            .sort_by(|a, b| (b.pss_score * b.sss_score).total_cmp(&(a.pss_score * a.sss_score)));
        observations.reverse();
    }
    let mut selected = Vec::with_capacity(limit);
    while selected.len() < limit {
        let mut advanced = false;
        for (&physical_cell_id, observations) in by_cell.iter_mut() {
            if selected.len() == limit {
                break;
            }
            if let Some(observation) = observations.pop() {
                selected.push((physical_cell_id, observation));
                advanced = true;
            }
        }
        if !advanced {
            break;
        }
    }
    selected
}

fn ssb_measurements(frames: &[Frame]) -> Vec<SsbMeasurement> {
    let mut groups: BTreeMap<(u16, u8, u8), (usize, f64, f32)> = BTreeMap::new();
    for frame in frames {
        for interpretation in &frame.interpretations {
            let entry = groups
                .entry((
                    frame.physical_cell_id,
                    interpretation.mib.ssb_index(),
                    interpretation.l_max,
                ))
                .or_default();
            entry.0 += 1;
            entry.1 += f64::from(interpretation.dmrs_score);
            entry.2 = entry.2.max(interpretation.dmrs_score);
        }
    }
    groups
        .into_iter()
        .map(
            |((physical_cell_id, ssb_index, l_max), (count, total, strongest))| SsbMeasurement {
                physical_cell_id,
                ssb_index,
                l_max,
                interpretation_count: count,
                strongest_dmrs_score: strongest,
                mean_dmrs_score: (total / count as f64) as f32,
            },
        )
        .collect()
}

/// Duration of distinct slots actually inspected for the respective control grants.
#[derive(Serialize)]
pub(super) struct ActivityExposure {
    physical_cell_id: u16,
    paging_slots: usize,
    rar_slots: usize,
    slot_duration_us: u32,
}

impl ActivityExposure {
    fn type_zero(
        physical_cell_id: u16,
        spacing_hz: u32,
        checked_slots: usize,
        bwp: Option<&InitialDownlinkBwp>,
    ) -> Self {
        // With a decoded BWP the UE receives paging/RAR only on the
        // explicitly selected search space (TS 38.331 PDCCH-ConfigCommon).
        // Before configuration is available the count describes blind checks.
        let pdcch = bwp.and_then(|b| b.pdcch_config_common.as_ref());
        let slots = |space| {
            if bwp.is_none() || space == Some(0) {
                checked_slots
            } else {
                0
            }
        };
        Self {
            physical_cell_id,
            slot_duration_us: 15_000_000 / spacing_hz,
            paging_slots: slots(pdcch.and_then(|p| p.paging_search_space)),
            rar_slots: slots(pdcch.and_then(|p| p.ra_search_space)),
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(super) enum Evidence {
    OutsideGuardedSideband,
    Checked {
        examined_observations: usize,
        omitted_observations: usize,
        ssb_measurements: Vec<SsbMeasurement>,
        frames: Vec<Frame>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        sib1: Vec<sib1::Sib1Evidence>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        activity_exposure: Vec<ActivityExposure>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        system_information: Vec<sib1::SystemInformationEvidence>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        paging: Vec<sib1::PagingEvidence>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        rar: Vec<sib1::RarEvidence>,
    },
}

impl Evidence {
    pub(super) fn sib1_count(&self) -> usize {
        match self {
            Self::Checked { sib1, .. } => sib1.len(),
            Self::OutsideGuardedSideband => 0,
        }
    }

    pub(super) fn system_information_count(&self) -> usize {
        match self {
            Self::Checked {
                system_information, ..
            } => system_information
                .iter()
                .map(|entry| entry.occurrences.len())
                .sum(),
            Self::OutsideGuardedSideband => 0,
        }
    }

    pub(super) fn paging_count(&self) -> usize {
        match self {
            Self::Checked { paging, .. } => paging.len(),
            Self::OutsideGuardedSideband => 0,
        }
    }

    pub(super) fn rar_count(&self) -> usize {
        match self {
            Self::Checked { rar, .. } => rar.len(),
            Self::OutsideGuardedSideband => 0,
        }
    }

    pub(super) fn frame_count(&self) -> usize {
        match self {
            Self::OutsideGuardedSideband => 0,
            Self::Checked { frames, .. } => frames.len(),
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "decoder selections are independent replay options"
)]
pub(super) fn examine(
    iq: &[Iq16],
    center_hz: u64,
    profile: Profile,
    cells: &[Cell],
    decode_sib1: bool,
    decode_paging: bool,
    decode_system_information: bool,
    stop: &AtomicBool,
) -> Result<Evidence> {
    if !profile.sideband_covers(center_hz, true) {
        return Ok(Evidence::OutsideGuardedSideband);
    }
    let candidates: Vec<_> = cells
        .iter()
        .flat_map(|cell| {
            cell.observations
                .iter()
                .map(move |item| (cell.physical_cell_id, item))
        })
        .collect();
    let omitted_observations = candidates.len().saturating_sub(MAX_OBSERVATIONS);
    let mut candidates = select_candidates(candidates, MAX_OBSERVATIONS);
    candidates.sort_unstable_by_key(|(pci, item)| (item.pss_start_channel_sample, *pci));

    let samples_per_channel_sample = f64::from(SAMPLE_RATE) / f64::from(profile.sample_rate());
    let offset_hz = profile.ss_ref_hz() as f64 - center_hz as f64;
    let mut frames = Vec::new();
    let mut sib1_evidence = BTreeMap::new();
    let mut activity_by_cell: BTreeMap<(u16, u32), sib1::Activity> = BTreeMap::new();
    let mut system_information_evidence: Vec<sib1::SystemInformationEvidence> = Vec::new();
    for &(physical_cell_id, observation) in &candidates {
        check_stop(stop)?;
        // Translate the resampler's output interval end back to its original
        // sample clock and remove the causal FIR delay.
        let start = (observation.pss_start_channel_sample + 1) as f64 * samples_per_channel_sample
            - 1.0
            - Channelizer::DELAY_INPUT_SAMPLES as f64;
        let mut interpretations = Vec::new();
        for hypothesis in demod::hypotheses(
            iq,
            offset_hz,
            profile.subcarrier_spacing_hz,
            start,
            observation.carrier_offset_hz,
            physical_cell_id,
        ) {
            check_stop(stop)?;
            if let Some(bits) = polar::decode(&hypothesis.llrs)
                && let Some(mib) = payload::decode(
                    bits,
                    physical_cell_id,
                    hypothesis.l_max,
                    hypothesis.dmrs_index,
                )
            {
                let sib1_search_candidates = if mib.sib1_associated() {
                    coreset::sib1_search_candidates(
                        profile.ss_ref_hz(),
                        profile.subcarrier_spacing_hz,
                        mib.common_subcarrier_spacing_hz(),
                        mib.k_ssb(),
                        mib.control_resource_set_zero(),
                        mib.search_space_zero(),
                        mib.ssb_index(),
                    )
                } else {
                    Vec::new()
                };
                interpretations.push(Interpretation {
                    dmrs_index: hypothesis.dmrs_index,
                    dmrs_score: hypothesis.score,
                    l_max: hypothesis.l_max,
                    mib,
                    sib1_search_candidates,
                });
            }
        }
        if decode_sib1 && !sib1_evidence.contains_key(&physical_cell_id) {
            for interpretation in &interpretations {
                for candidate in &interpretation.sib1_search_candidates {
                    check_stop(stop)?;
                    if let Some(found) = sib1::search(
                        iq,
                        center_hz,
                        physical_cell_id,
                        start,
                        observation.carrier_offset_hz,
                        profile.subcarrier_spacing_hz,
                        interpretation.mib.common_subcarrier_spacing_hz(),
                        interpretation.mib.ssb_index(),
                        interpretation.mib.system_frame_number(),
                        interpretation.mib.half_frame(),
                        interpretation.mib.dmrs_type_a_position(),
                        candidate,
                        decode_system_information || decode_paging,
                    ) {
                        if decode_system_information {
                            system_information_evidence.extend(sib1::search_system_information(
                                iq,
                                center_hz,
                                profile.ss_ref_hz(),
                                physical_cell_id,
                                start,
                                observation.carrier_offset_hz,
                                profile.subcarrier_spacing_hz,
                                interpretation.mib.common_subcarrier_spacing_hz(),
                                interpretation.mib.ssb_index(),
                                interpretation.mib.system_frame_number(),
                                interpretation.mib.half_frame(),
                                interpretation.mib.dmrs_type_a_position(),
                                candidate,
                                &found.sib1,
                                stop,
                            ));
                        }
                        sib1_evidence.insert(physical_cell_id, found);
                        break;
                    }
                }
                if sib1_evidence.contains_key(&physical_cell_id) {
                    break;
                }
            }
        }
        if decode_paging && let Some(interpretation) = interpretations.first() {
            for candidate in &interpretation.sib1_search_candidates {
                check_stop(stop)?;
                let common_scs = interpretation.mib.common_subcarrier_spacing_hz();
                let activity = activity_by_cell
                    .entry((physical_cell_id, common_scs))
                    .or_default();
                sib1::search_activity(
                    iq,
                    center_hz,
                    physical_cell_id,
                    start,
                    observation.carrier_offset_hz,
                    profile.subcarrier_spacing_hz,
                    common_scs,
                    interpretation.mib.ssb_index(),
                    interpretation.mib.system_frame_number(),
                    interpretation.mib.half_frame(),
                    interpretation.mib.dmrs_type_a_position(),
                    candidate,
                    activity,
                );
            }
        }
        if !interpretations.is_empty() {
            frames.push(Frame {
                physical_cell_id,
                pss_start_channel_sample: observation.pss_start_channel_sample,
                interpretations,
            });
        }
    }
    let mut paging_evidence = Vec::new();
    let mut rar_evidence = Vec::new();
    let mut activity_exposure = Vec::new();
    for ((physical_cell_id, spacing), activity) in activity_by_cell {
        let bwp = sib1_evidence
            .get(&physical_cell_id)
            .and_then(|sib1| sib1.sib1.downlink_config_common.as_ref())
            .map(|downlink| &downlink.initial_downlink_bwp);
        let exposure =
            ActivityExposure::type_zero(physical_cell_id, spacing, activity.checked.len(), bwp);
        if exposure.paging_slots != 0 {
            paging_evidence.extend(activity.paging.into_values());
        }
        if exposure.rar_slots != 0 {
            rar_evidence.extend(activity.rar.into_values());
        }
        activity_exposure.push(exposure);
    }
    let ssb_measurements = ssb_measurements(&frames);
    Ok(Evidence::Checked {
        examined_observations: candidates.len(),
        omitted_observations,
        ssb_measurements,
        frames,
        sib1: sib1_evidence.into_values().collect(),
        activity_exposure,
        system_information: system_information_evidence,
        paging: paging_evidence,
        rar: rar_evidence,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(word: u32) -> [u8; 32] {
        std::array::from_fn(|index| ((word >> (31 - index)) & 1) as u8)
    }

    #[test]
    fn type_zero_exposure_follows_each_configured_search_space() {
        let check = |bwp: Option<&InitialDownlinkBwp>| {
            let report = ActivityExposure::type_zero(11, 30_000, 6, bwp);
            assert_eq!(report.slot_duration_us, 500);
            (report.paging_slots, report.rar_slots)
        };
        assert_eq!(check(None), (6, 6));
        let mut bwp = InitialDownlinkBwp {
            location_and_bandwidth: 0,
            subcarrier_spacing_index: 1,
            subcarrier_spacing_hz: Some(30_000),
            cyclic_prefix_extended: false,
            pdcch_config_common: None,
            pdsch_time_domain_allocations: None,
        };
        assert_eq!(check(Some(&bwp)), (0, 0));
        bwp.pdcch_config_common = Some(crate::nr::sib1_uper::PdcchConfigCommon {
            control_resource_set_zero: None,
            common_control_resource_set: None,
            search_space_zero: None,
            common_search_spaces: vec![],
            search_space_sib1: Some(0),
            search_space_other_system_information: None,
            paging_search_space: Some(1),
            ra_search_space: Some(0),
            extension_additions_present: 0,
        });
        assert_eq!(check(Some(&bwp)), (0, 6));
        let config = bwp.pdcch_config_common.as_mut().unwrap();
        config.paging_search_space = Some(0);
        config.ra_search_space = None;
        assert_eq!(check(Some(&bwp)), (6, 0));
    }

    #[test]
    fn candidate_selection_reserves_attempts_for_each_cell() {
        let strong: Vec<_> = (0..MAX_OBSERVATIONS + 10)
            .map(|index| Observation {
                pss_start_channel_sample: index,
                pss_score: 1.0,
                sss_score: 1.0,
                carrier_offset_hz: 0.0,
            })
            .collect();
        let weak = Observation {
            pss_start_channel_sample: 10_000,
            pss_score: 0.5,
            sss_score: 0.5,
            carrier_offset_hz: 0.0,
        };
        let mut candidates: Vec<_> = strong.iter().map(|item| (1, item)).collect();
        candidates.push((2, &weak));
        let selected = select_candidates(candidates, MAX_OBSERVATIONS);
        assert_eq!(selected.len(), MAX_OBSERVATIONS);
        assert_eq!(selected.iter().filter(|(pci, _)| *pci == 1).count(), 63);
        assert_eq!(selected.iter().filter(|(pci, _)| *pci == 2).count(), 1);
    }

    #[test]
    fn ssb_measurements_group_by_cell_index_and_candidate_count() {
        let first_mib = payload::decode(bits(0xe909_f98b), 321, 4, 7).unwrap();
        let second_mib = payload::decode(bits(0xd7b1_5fed), 500, 8, 2).unwrap();
        let frames = [
            Frame {
                physical_cell_id: 321,
                pss_start_channel_sample: 10,
                interpretations: vec![Interpretation {
                    dmrs_index: 7,
                    dmrs_score: 0.8,
                    l_max: 4,
                    mib: first_mib,
                    sib1_search_candidates: Vec::new(),
                }],
            },
            Frame {
                physical_cell_id: 321,
                pss_start_channel_sample: 20,
                interpretations: vec![Interpretation {
                    dmrs_index: 7,
                    dmrs_score: 0.6,
                    l_max: 4,
                    mib: first_mib,
                    sib1_search_candidates: Vec::new(),
                }],
            },
            Frame {
                physical_cell_id: 500,
                pss_start_channel_sample: 30,
                interpretations: vec![Interpretation {
                    dmrs_index: 2,
                    dmrs_score: 0.9,
                    l_max: 8,
                    mib: second_mib,
                    sib1_search_candidates: Vec::new(),
                }],
            },
        ];
        let measurements = ssb_measurements(&frames);
        assert_eq!(measurements.len(), 2);
        assert_eq!(measurements[0].physical_cell_id, 321);
        assert_eq!(measurements[0].ssb_index, 3);
        assert_eq!(measurements[0].interpretation_count, 2);
        assert_eq!(measurements[0].strongest_dmrs_score, 0.8);
        assert!((measurements[0].mean_dmrs_score - 0.7).abs() < 1e-6);
        assert_eq!(measurements[1].physical_cell_id, 500);
        assert_eq!(measurements[1].ssb_index, 2);
    }
}
