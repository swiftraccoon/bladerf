//! Resolve FR1 CORESET0 and SearchSpace0 from NR MIB indices.
//!
//! Tables 13-1 through 13-6 and Table 13-11 in 3GPP TS 38.213 §13 define
//! the resource-block/symbol sets and Type0 monitoring parameters for the
//! SS/PBCH and CORESET multiplexing pattern 1 used in FR1.

use serde::Serialize;

/// Minimum-channel-bandwidth table family for an FR1 CORESET0 entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum MinimumChannelBandwidth {
    FiveOrTenMhz,
    FortyMhzOrNote17,
}

/// One possible CORESET0 configuration for an SSB/common SCS pair.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(super) struct CoresetZero {
    pub(super) table: u8,
    pub(super) minimum_channel_bandwidth: MinimumChannelBandwidth,
    pub(super) multiplexing_pattern: u8,
    pub(super) resource_blocks: u16,
    pub(super) symbols: u8,
    pub(super) cce_count: u16,
    pub(super) offset_resource_blocks: i16,
    pub(super) lowest_subcarrier_hz: u64,
    pub(super) upper_bound_hz: u64,
    pub(super) center_hz: u64,
}

#[derive(Clone, Copy)]
struct Entry {
    resource_blocks: u16,
    symbols: u8,
    offset_resource_blocks: i16,
}

const fn entry(resource_blocks: u16, symbols: u8, offset_resource_blocks: i16) -> Option<Entry> {
    Some(Entry {
        resource_blocks,
        symbols,
        offset_resource_blocks,
    })
}

fn table_entry(table: u8, index: u8) -> Option<Entry> {
    match (table, index) {
        (1, 0..=2) => entry(24, 2, i16::from(index) * 2),
        (1, 3..=5) => entry(24, 3, i16::from(index - 3) * 2),
        (1, 6..=7) => entry(48, 1, 12 + i16::from(index - 6) * 4),
        (1, 8..=9) => entry(48, 2, 12 + i16::from(index - 8) * 4),
        (1, 10..=11) => entry(48, 3, 12 + i16::from(index - 10) * 4),
        (1, 12) => entry(96, 1, 38),
        (1, 13) => entry(96, 2, 38),
        (1, 14) => entry(96, 3, 38),
        (2, 0..=3) => entry(24, 2, 5 + i16::from(index)),
        (2, 4..=7) => entry(24, 3, 5 + i16::from(index - 4)),
        (2, 8..=9) => entry(48, 1, 18 + i16::from(index - 8) * 2),
        (2, 10..=11) => entry(48, 2, 18 + i16::from(index - 10) * 2),
        (2, 12..=13) => entry(48, 3, 18 + i16::from(index - 12) * 2),
        (3, 0..=1) => entry(48, 1, 2 + i16::from(index) * 4),
        (3, 2..=3) => entry(48, 2, 2 + i16::from(index - 2) * 4),
        (3, 4..=5) => entry(48, 3, 2 + i16::from(index - 4) * 4),
        (3, 6) => entry(96, 1, 28),
        (3, 7) => entry(96, 2, 28),
        (3, 8) => entry(96, 3, 28),
        (4, 0..=4) => entry(24, 2, i16::from(index)),
        (4, 5..=9) => entry(24, 3, i16::from(index - 5)),
        (4, 10..=12) => entry(48, 1, 12 + i16::from(index - 10) * 2),
        (4, 13..=15) => entry(48, 2, 12 + i16::from(index - 13) * 2),
        (5, 0) => entry(48, 1, 4),
        (5, 1) => entry(48, 2, 4),
        (5, 2) => entry(48, 3, 4),
        (5, 3) => entry(96, 1, 0),
        (5, 4) => entry(96, 1, 56),
        (5, 5) => entry(96, 2, 0),
        (5, 6) => entry(96, 2, 56),
        (5, 7) => entry(96, 3, 0),
        (5, 8) => entry(96, 3, 56),
        (6, 0) => entry(24, 2, 0),
        (6, 1) => entry(24, 2, 4),
        (6, 2) => entry(24, 3, 0),
        (6, 3) => entry(24, 3, 4),
        (6, 4) => entry(48, 1, 0),
        (6, 5) => entry(48, 1, 28),
        (6, 6) => entry(48, 2, 0),
        (6, 7) => entry(48, 2, 28),
        (6, 8) => entry(48, 3, 0),
        (6, 9) => entry(48, 3, 28),
        _ => None,
    }
}

/// Resolve every applicable FR1 CORESET0 table entry and frequency range.
///
/// The MIB alone does not identify the band's minimum channel bandwidth, so
/// SCS pairs with two table families return both candidates.
pub(super) fn resolve(
    ss_ref_hz: u64,
    ssb_scs_hz: u32,
    common_scs_hz: u32,
    k_ssb: u8,
    control_resource_set_zero: u8,
) -> Vec<CoresetZero> {
    if k_ssb > 23 || control_resource_set_zero > 15 {
        return Vec::new();
    }
    let tables: &[(u8, MinimumChannelBandwidth)] = match (ssb_scs_hz, common_scs_hz) {
        (15_000, 15_000) => &[(1, MinimumChannelBandwidth::FiveOrTenMhz)],
        (15_000, 30_000) => &[(2, MinimumChannelBandwidth::FiveOrTenMhz)],
        (30_000, 15_000) => &[
            (3, MinimumChannelBandwidth::FiveOrTenMhz),
            (5, MinimumChannelBandwidth::FortyMhzOrNote17),
        ],
        (30_000, 30_000) => &[
            (4, MinimumChannelBandwidth::FiveOrTenMhz),
            (6, MinimumChannelBandwidth::FortyMhzOrNote17),
        ],
        _ => return Vec::new(),
    };
    let ssb_lowest_hz = ss_ref_hz.saturating_sub(120 * u64::from(ssb_scs_hz));
    let common_lowest_hz =
        ssb_lowest_hz.saturating_sub(u64::from(k_ssb % 12) * u64::from(common_scs_hz));
    tables
        .iter()
        .filter_map(|&(table, minimum_channel_bandwidth)| {
            let entry = table_entry(table, control_resource_set_zero)?;
            let rb_width_hz = 12 * u64::from(common_scs_hz);
            let lowest_subcarrier_hz = common_lowest_hz
                .checked_sub((entry.offset_resource_blocks as u64) * rb_width_hz)?;
            let width_hz = u64::from(entry.resource_blocks) * rb_width_hz;
            let upper_bound_hz = lowest_subcarrier_hz.checked_add(width_hz)?;
            let center_hz = lowest_subcarrier_hz
                + (u64::from(entry.resource_blocks) * 12 - 1) * u64::from(common_scs_hz) / 2;
            Some(CoresetZero {
                table,
                minimum_channel_bandwidth,
                multiplexing_pattern: 1,
                resource_blocks: entry.resource_blocks,
                symbols: entry.symbols,
                cce_count: entry.resource_blocks * u16::from(entry.symbols) / 6,
                offset_resource_blocks: entry.offset_resource_blocks,
                lowest_subcarrier_hz,
                upper_bound_hz,
                center_hz,
            })
        })
        .collect()
}

/// One distinct Type0 PDCCH candidate location within CORESET0.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(super) struct PdcchCandidate {
    pub(super) aggregation_level: u16,
    pub(super) first_cce: u16,
    pub(super) coded_bits: u16,
}

/// Distinct Type0 CSS candidates for one CORESET size. Duplicate starts
/// produced by the candidate formula in small CORESETs are removed.
pub(super) fn pdcch_candidates(cce_count: u16) -> Vec<PdcchCandidate> {
    let mut candidates = Vec::new();
    for (aggregation_level, candidate_count) in [(4_u16, 4_u16), (8, 2), (16, 1)] {
        if aggregation_level > cce_count {
            continue;
        }
        for candidate in 0..candidate_count {
            let first_cce = aggregation_level
                * ((candidate * cce_count / (aggregation_level * candidate_count))
                    % (cce_count / aggregation_level));
            let candidate = PdcchCandidate {
                aggregation_level,
                first_cce,
                coded_bits: aggregation_level * 108,
            };
            if !candidates.contains(&candidate) {
                candidates.push(candidate);
            }
        }
    }
    candidates
}

/// One CORESET0 frequency candidate with its Type0 monitoring occasion.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(super) struct Sib1SearchCandidate {
    #[serde(flatten)]
    pub(super) coreset: CoresetZero,
    pub(super) search_space: SearchSpaceZero,
    pub(super) pdcch_candidates: Vec<PdcchCandidate>,
}

/// Resolve all CORESET0 candidates and monitoring occasions for one MIB.
#[allow(
    clippy::too_many_arguments,
    reason = "MIB and SSB inputs are distinct physical quantities"
)]
pub(super) fn sib1_search_candidates(
    ss_ref_hz: u64,
    ssb_scs_hz: u32,
    common_scs_hz: u32,
    k_ssb: u8,
    control_resource_set_zero: u8,
    search_space_zero_index: u8,
    ssb_index: u8,
) -> Vec<Sib1SearchCandidate> {
    resolve(
        ss_ref_hz,
        ssb_scs_hz,
        common_scs_hz,
        k_ssb,
        control_resource_set_zero,
    )
    .into_iter()
    .filter_map(|coreset| {
        search_space_zero(
            search_space_zero_index,
            ssb_index,
            common_scs_hz,
            coreset.symbols,
        )
        .map(|search_space| Sib1SearchCandidate {
            coreset,
            search_space,
            pdcch_candidates: pdcch_candidates(coreset.cce_count),
        })
    })
    .collect()
}

/// Type0 monitoring parameters from TS 38.213 Table 13-11.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(super) struct SearchSpaceZero {
    pub(super) offset_slots: u8,
    pub(super) search_space_sets_per_slot: u8,
    pub(super) m_numerator: u8,
    pub(super) m_denominator: u8,
    pub(super) frame_parity: u8,
    pub(super) first_slot: u8,
    pub(super) first_symbol: u8,
}

struct SearchSpaceParameters {
    offset_slots: u8,
    search_space_sets_per_slot: u8,
    m_numerator: u8,
    m_denominator: u8,
    first_symbol: FirstSymbol,
}

#[derive(Clone, Copy)]
enum FirstSymbol {
    Fixed(u8),
    SsbParity,
}

const fn search_space_parameters(index: u8) -> Option<SearchSpaceParameters> {
    let (offset_slots, sets, numerator, denominator, symbol) = match index {
        0 => (0, 1, 1, 1, FirstSymbol::Fixed(0)),
        1 => (0, 2, 1, 2, FirstSymbol::SsbParity),
        2 => (2, 1, 1, 1, FirstSymbol::Fixed(0)),
        3 => (2, 2, 1, 2, FirstSymbol::SsbParity),
        4 => (5, 1, 1, 1, FirstSymbol::Fixed(0)),
        5 => (5, 2, 1, 2, FirstSymbol::SsbParity),
        6 => (7, 1, 1, 1, FirstSymbol::Fixed(0)),
        7 => (7, 2, 1, 2, FirstSymbol::SsbParity),
        8 => (0, 1, 2, 1, FirstSymbol::Fixed(0)),
        9 => (5, 1, 2, 1, FirstSymbol::Fixed(0)),
        10 => (0, 1, 1, 1, FirstSymbol::Fixed(1)),
        11 => (0, 1, 1, 1, FirstSymbol::Fixed(2)),
        12 => (2, 1, 1, 1, FirstSymbol::Fixed(1)),
        13 => (2, 1, 1, 1, FirstSymbol::Fixed(2)),
        14 => (5, 1, 1, 1, FirstSymbol::Fixed(1)),
        15 => (5, 1, 1, 1, FirstSymbol::Fixed(2)),
        _ => return None,
    };
    Some(SearchSpaceParameters {
        offset_slots,
        search_space_sets_per_slot: sets,
        m_numerator: numerator,
        m_denominator: denominator,
        first_symbol: symbol,
    })
}

/// Determine the first Type0 monitoring slot and symbol for one SSB index.
pub(super) fn search_space_zero(
    index: u8,
    ssb_index: u8,
    common_scs_hz: u32,
    coreset_symbols: u8,
) -> Option<SearchSpaceZero> {
    let parameters = search_space_parameters(index)?;
    let mu = match common_scs_hz {
        15_000 => 0,
        30_000 => 1,
        _ => return None,
    };
    let slots_per_frame = 10_u32 << mu;
    let total = u32::from(parameters.offset_slots) * (1 << mu)
        + u32::from(ssb_index) * u32::from(parameters.m_numerator)
            / u32::from(parameters.m_denominator);
    let first_symbol = match parameters.first_symbol {
        FirstSymbol::Fixed(symbol) => symbol,
        FirstSymbol::SsbParity => {
            if ssb_index.is_multiple_of(2) {
                0
            } else {
                coreset_symbols
            }
        }
    };
    Some(SearchSpaceZero {
        offset_slots: parameters.offset_slots,
        search_space_sets_per_slot: parameters.search_space_sets_per_slot,
        m_numerator: parameters.m_numerator,
        m_denominator: parameters.m_denominator,
        frame_parity: ((total / slots_per_frame) % 2) as u8,
        first_slot: (total % slots_per_frame) as u8,
        first_symbol,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_15_khz_coreset_and_frequency_range() {
        let candidates = resolve(631_350_000, 15_000, 15_000, 3, 5);
        assert_eq!(candidates.len(), 1);
        let candidate = candidates[0];
        assert_eq!(candidate.table, 1);
        assert_eq!(candidate.resource_blocks, 24);
        assert_eq!(candidate.symbols, 3);
        assert_eq!(candidate.offset_resource_blocks, 4);
        // SSB lowest is 629.55 MHz; kSSB=3 places the common RB at 629.505
        // MHz, and CORESET0 starts four RBs (720 kHz) below it.
        assert_eq!(candidate.lowest_subcarrier_hz, 628_785_000);
        assert_eq!(candidate.upper_bound_hz, 633_105_000);
        assert_eq!(candidate.center_hz, 630_937_500);
    }

    #[test]
    fn preserves_both_minimum_bandwidth_families() {
        let candidates = resolve(3_600_000_000, 30_000, 30_000, 0, 5);
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].table, 4);
        assert_eq!(candidates[0].resource_blocks, 24);
        assert_eq!(candidates[1].table, 6);
        assert_eq!(candidates[1].resource_blocks, 48);
        assert!(resolve(631_350_000, 15_000, 15_000, 0, 15).is_empty());
        assert!(resolve(631_350_000, 15_000, 15_000, 24, 0).is_empty());
    }

    #[test]
    fn derives_distinct_type0_pdcch_candidates() {
        assert_eq!(
            pdcch_candidates(12),
            [
                PdcchCandidate {
                    aggregation_level: 4,
                    first_cce: 0,
                    coded_bits: 432
                },
                PdcchCandidate {
                    aggregation_level: 4,
                    first_cce: 4,
                    coded_bits: 432
                },
                PdcchCandidate {
                    aggregation_level: 4,
                    first_cce: 8,
                    coded_bits: 432
                },
                PdcchCandidate {
                    aggregation_level: 8,
                    first_cce: 0,
                    coded_bits: 864
                },
            ]
        );
        assert_eq!(
            pdcch_candidates(8),
            [
                PdcchCandidate {
                    aggregation_level: 4,
                    first_cce: 0,
                    coded_bits: 432
                },
                PdcchCandidate {
                    aggregation_level: 4,
                    first_cce: 4,
                    coded_bits: 432
                },
                PdcchCandidate {
                    aggregation_level: 8,
                    first_cce: 0,
                    coded_bits: 864
                },
            ]
        );
        assert!(pdcch_candidates(3).is_empty());
    }

    #[test]
    fn derives_type0_monitoring_slot_and_symbol() {
        let even = search_space_zero(1, 2, 15_000, 3).unwrap();
        assert_eq!(
            (even.frame_parity, even.first_slot, even.first_symbol),
            (0, 1, 0)
        );
        let odd = search_space_zero(1, 3, 15_000, 3).unwrap();
        assert_eq!(
            (odd.frame_parity, odd.first_slot, odd.first_symbol),
            (0, 1, 3)
        );
        let wrapped = search_space_zero(9, 7, 30_000, 2).unwrap();
        assert_eq!((wrapped.frame_parity, wrapped.first_slot), (1, 4));
        assert_eq!(wrapped.m_numerator, 2);
    }
}
