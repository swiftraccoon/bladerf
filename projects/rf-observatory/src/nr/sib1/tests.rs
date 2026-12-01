//! Downlink control, schedule and transport conformance tests.

use super::system_information::{allocation_overlaps_candidate_ssb, nr_si_window_offset};
use super::*;
use crate::nr::polar;

include!("../polar_tables.inc");

fn crc24c_parity(payload: &[u8]) -> [u8; 24] {
    let mut remainder = 0_u32;
    let mut bits = vec![1_u8; 24];
    bits.extend_from_slice(payload);
    bits.extend([0_u8; 24]);
    for &bit in &bits {
        remainder = (remainder << 1) | u32::from(bit);
        if remainder & (1 << 24) != 0 {
            remainder ^= 0x01b2_b117;
        }
    }
    std::array::from_fn(|index| ((remainder >> (23 - index)) & 1) as u8)
}

fn polar_encode(payload: &[u8], e: usize) -> Vec<u8> {
    let k = payload.len();
    let mother = polar::mother_length(k, e).unwrap();
    let positions = polar::information_positions(k, e).unwrap();
    let offset = INPUT_INTERLEAVER_MAX.len() - k;
    let interleaver: Vec<usize> = INPUT_INTERLEAVER_MAX
        .iter()
        .filter(|&&value| value >= offset)
        .map(|&value| value - offset)
        .collect();
    let mut u = vec![0_u8; mother];
    for (index, &position) in positions.iter().enumerate() {
        u[position] = payload[interleaver[index]];
    }
    let mut d = u;
    let mut length = 1;
    while length < mother {
        for block in (0..mother).step_by(length * 2) {
            for offset in 0..length {
                d[block + offset] ^= d[block + offset + length];
            }
        }
        length *= 2;
    }
    const PATTERN: [usize; 32] = [
        0, 1, 2, 4, 3, 5, 6, 7, 8, 16, 9, 17, 10, 18, 11, 19, 12, 20, 13, 21, 14, 22, 15, 23, 24,
        25, 26, 28, 27, 29, 30, 31,
    ];
    let j = |n: usize| PATTERN[32 * n / mother] * (mother / 32) + n % (mother / 32);
    let y: Vec<u8> = (0..mother).map(|n| d[j(n)]).collect();
    let puncturing = e < mother && 16 * k <= 7 * e;
    (0..e)
        .map(|index| {
            if e >= mother {
                y[index % mother]
            } else if puncturing {
                y[index + mother - e]
            } else {
                y[index]
            }
        })
        .collect()
}

#[test]
fn blind_decodes_synthetic_type0_dci() {
    let pci = 321_u16;
    let candidates =
        super::super::coreset::sib1_search_candidates(631_350_000, 15_000, 15_000, 3, 5, 0, 0);
    let candidate = candidates[0].clone();
    let coreset = candidate.coreset;
    assert_eq!(coreset.cce_count, 12);
    // Payload: FDRA RIV 47 (9 bits), TDRA 0, VRB 0, MCS 5, RV 0, SI 0,
    // reserved 15 zeros.
    let mut payload = Vec::new();
    for shift in (0..9).rev() {
        payload.push(((47 >> shift) & 1) as u8);
    }
    payload.extend([0, 0, 0, 0]);
    payload.push(0);
    payload.extend([0, 0, 1, 0, 1]);
    payload.extend([0, 0]);
    payload.push(0);
    payload.extend([0; 15]);
    assert_eq!(payload.len(), 37);
    let parity = crc24c_parity(&payload);
    let mut attached = payload.clone();
    for (index, &bit) in parity.iter().enumerate() {
        attached.push(if index >= 8 { bit ^ 1 } else { bit });
    }
    let e = 864;
    let mut coded = polar_encode(&attached, e);
    for (bit, mask) in coded.iter_mut().zip(gold(u32::from(pci))) {
        *bit ^= mask;
    }
    let qpsk: Vec<Complex32> = coded
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            Complex32::new(0.5 - f32::from(pair[0]), 0.5 - f32::from(pair[1])) * 2.0_f32.sqrt()
        })
        .collect();
    // Place the aggregation-8 candidate at CCE 0 into a unit-channel grid.
    let tone_count = usize::from(coreset.resource_blocks) * 12;
    let mut grid_symbols =
        vec![vec![Complex32::default(); tone_count]; usize::from(coreset.symbols)];
    // TS 38.211 §7.3.2.2, PCI 321: the 8 selected 6-REG bundles
    // occupy RB pairs starting at 0, 6, 8, 10, 12, 18, 20 and 22.
    // Map in subcarrier-first transmission order, independently of the
    // receiver's CCE interleaver.
    let mut symbols = qpsk.into_iter();
    for ofdm_symbol in &mut grid_symbols {
        for (tone, value) in ofdm_symbol.iter_mut().enumerate() {
            if [0, 3, 4, 5, 6, 9, 10, 11].contains(&(tone / 24)) && tone % 4 != 1 {
                *value = symbols.next().unwrap();
            }
        }
    }
    assert!(symbols.next().is_none());
    let grid = SlotGrid {
        symbols: grid_symbols,
        channels: vec![vec![Complex32::new(1.0, 0.0); tone_count]; usize::from(coreset.symbols)],
    };
    let (dci, matched_rnti) = candidate
        .pdcch_candidates
        .iter()
        .find_map(|grant| {
            decode_pdcch(&grid, pci, &coreset, grant, 2).filter(|(_, rnti)| *rnti == 0xffff)
        })
        .unwrap();
    assert_eq!(matched_rnti, 0xffff);
    assert_eq!(dci.rb_start, 0);
    assert_eq!(dci.rb_length, 24);
    assert_eq!(dci.mcs, 5);
    assert_eq!(dci.aggregation, 8);
    assert_eq!(dci.first_cce, 0);
    assert_eq!(POLAR_SEQUENCE.len(), 1024);
    assert_eq!(transport_block_size(&dci, 2), Some(1928));
}

#[test]
fn reference_seed_keeps_high_cell_and_slot_bits() {
    // TS 38.211 §7.4.1.3.1 gives c_init = 1_346_765_800; the first
    // sixteen chips below come from the two length-31 bit recurrences.
    let chips = dmrs_reference(500, 3, 0, 8)
        .into_iter()
        .flat_map(|z| [u8::from(z.re < 0.0), u8::from(z.im < 0.0)])
        .collect::<Vec<_>>();
    assert_eq!(chips, [0, 1, 0, 1, 1, 1, 0, 1, 1, 1, 1, 0, 1, 1, 1, 0]);
}

#[test]
fn type_zero_monitors_both_slots_across_frame_wrap() {
    let mut candidate =
        super::super::coreset::sib1_search_candidates(631_350_000, 15_000, 15_000, 3, 5, 0, 0)
            .remove(0);
    candidate.search_space.first_slot = 9;
    candidate.search_space.frame_parity = 1;
    assert!(type0_slot(&candidate, 1023, 9, 10));
    assert!(type0_slot(&candidate, 0, 0, 10));
    assert!(!type0_slot(&candidate, 0, 1, 10));
    assert!(!type0_slot(&candidate, 1022, 9, 10));
}

#[test]
fn ra_rnti_bounds_cover_ordinary_and_supplementary_uplink() {
    assert_eq!(DciKind::from_rnti(71), Some(DciKind::Ra));
    assert_eq!(DciKind::from_rnti(17_920), Some(DciKind::Ra));
    assert_eq!(DciKind::from_rnti(0), None);
    assert_eq!(DciKind::from_rnti(17_921), None);
}

#[test]
fn si_window_offsets_wrap_and_reject_unsupported_schedules() {
    assert_eq!(nr_si_window_offset(0, 20, 16, 10, 32, 0), Some(0));
    assert_eq!(nr_si_window_offset(0, 20, 16, 10, 33, 9), Some(19));
    assert_eq!(nr_si_window_offset(0, 20, 16, 10, 34, 0), None);
    // Entry 3 starts 40 slots into a 128-frame period at 30 kHz.
    assert_eq!(nr_si_window_offset(2, 20, 128, 20, 2, 0), Some(0));
    assert_eq!(nr_si_window_offset(2, 20, 128, 20, 2, 19), Some(19));
    assert_eq!(nr_si_window_offset(9, 40, 16, 10, 0, 0), None);
}

#[test]
fn candidate_ssb_overlap_gate_matches_symbol_and_rb_intervals() {
    let candidates =
        super::super::coreset::sib1_search_candidates(631_350_000, 15_000, 15_000, 3, 5, 0, 0);
    let candidate = candidates[0].clone();
    let dci = Dci {
        rb_start: 0,
        rb_length: usize::from(candidate.coreset.resource_blocks),
        time_index: 0,
        start_symbol: 2,
        symbol_length: 12,
        vrb_interleaved: false,
        mcs: 0,
        redundancy_version: 0,
        aggregation: 4,
        first_cce: 0,
        tb_scaling: 0,
        system_information_indicator: Some(1),
        short_message_indicator: None,
        short_message: None,
    };
    let pattern = [2, 8, 16, 22, 30, 36, 44, 50];
    assert!(allocation_overlaps_candidate_ssb(
        &dci,
        &candidate,
        631_350_000,
        15_000,
        15_000,
        0,
        &pattern,
    ));
    assert!(!allocation_overlaps_candidate_ssb(
        &dci,
        &candidate,
        631_350_000,
        15_000,
        15_000,
        4,
        &pattern,
    ));
}

#[test]
fn capture_tone_gate_rejects_aliases_outside_the_sampled_band() {
    assert!(tones_within_capture(-9_000_000.0, 15_000, 1200));
    assert!(!tones_within_capture(-10_010_000.0, 15_000, 12));
    assert!(!tones_within_capture(9_990_000.0, 15_000, 12));
    assert!(!tones_within_capture(0.0, 15_000, 0));
}

#[test]
fn pdsch_excludes_the_actual_coreset_symbol_interval() {
    let iq = vec![Iq16 { i: 0, q: 0 }; 30_000];
    let dci = Dci {
        rb_start: 0,
        rb_length: 2,
        time_index: 0,
        start_symbol: 0,
        symbol_length: 14,
        vrb_interleaved: false,
        mcs: 0,
        redundancy_version: 0,
        aggregation: 4,
        first_cce: 0,
        tb_scaling: 0,
        system_information_indicator: None,
        short_message_indicator: None,
        short_message: None,
    };
    let mut candidate =
        super::super::coreset::sib1_search_candidates(631_350_000, 15_000, 15_000, 3, 5, 0, 0)
            .remove(0);
    candidate.search_space.first_symbol = 2;
    candidate.coreset.symbols = 2;
    candidate.coreset.resource_blocks = 2;
    let slot = DownlinkSlot {
        iq: &iq,
        first_tone_hz: -180_000.0,
        scs_hz: 15_000,
        occasion: SlotOccasion {
            start: 1_000.0,
            index: 0,
            sfn: 0,
        },
        pci: 1,
        candidate: &candidate,
        dmrs_type_a_position: 2,
    };
    let llrs = pdsch_llrs(&slot, &dci, 0xffff).unwrap();
    // CORESET covers symbols 2 and 3. Additional DM-RS at 7 and 11
    // reserve both CDM groups, leaving ten symbols carrying data.
    assert_eq!(llrs[0].len(), 10 * 24 * 2);
}
