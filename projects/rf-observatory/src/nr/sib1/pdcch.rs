//! Decode CORESET0 control candidates and recover the grant and its RNTI.

use super::SlotGrid;
use crate::dsp::gold;
use crate::nr::coreset::{CoresetZero, PdcchCandidate};
use crate::nr::polar;

/// DCI format 1_0 scheduling fields needed for SIB1 PDSCH.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Dci {
    pub(super) rb_start: usize,
    pub(super) rb_length: usize,
    pub(super) time_index: u8,
    pub(super) start_symbol: usize,
    pub(super) symbol_length: usize,
    pub(super) vrb_interleaved: bool,
    pub(super) mcs: u8,
    pub(super) redundancy_version: usize,
    pub(super) aggregation: u16,
    pub(super) first_cce: u16,
    pub(super) tb_scaling: u8,
    pub(super) system_information_indicator: Option<u8>,
    pub(super) short_message_indicator: Option<u8>,
    pub(super) short_message: Option<u8>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum DciKind {
    Si,
    Paging,
    Ra,
}

fn reg_bundle_interleaver(x: usize, bundles: usize, shift: usize) -> usize {
    // R = 2 for CORESET0; C = bundles / R. x = c*R + r.
    let r = 2;
    let c = bundles / r;
    let (column, row) = (x / r, x % r);
    (row * c + column + shift) % bundles
}

fn candidate_llrs(
    grid: &SlotGrid,
    coreset: &CoresetZero,
    pci: u16,
    first_cce: u16,
    aggregation: u16,
) -> Vec<f32> {
    let rb_count = usize::from(coreset.resource_blocks);
    let symbol_count = usize::from(coreset.symbols);
    let reg_count = rb_count * symbol_count;
    let bundles = reg_count / 6;
    // TS 38.211 numbers REGs by symbol within a resource block.
    let mut selected = vec![false; reg_count];
    for cce in first_cce..first_cce + aggregation {
        let bundle = reg_bundle_interleaver(usize::from(cce), bundles, usize::from(pci));
        selected[bundle * 6..bundle * 6 + 6].fill(true);
    }
    // Modulation symbols advance in frequency first within each OFDM symbol.
    let mut llrs = Vec::with_capacity(usize::from(aggregation) * 108);
    for symbol in 0..symbol_count {
        for tone in 0..rb_count * 12 {
            if selected[(tone / 12) * symbol_count + symbol] && tone % 4 != 1 {
                let value = grid.symbols[symbol][tone] * grid.channels[symbol][tone].conj();
                llrs.extend([value.re, value.im]);
            }
        }
    }
    for (llr, bit) in llrs.iter_mut().zip(gold(u32::from(pci))) {
        if bit == 1 {
            *llr = -*llr;
        }
    }
    llrs
}

fn dci_payload_bits(resource_blocks: u16) -> usize {
    let rb = usize::from(resource_blocks);
    let combinations = rb * (rb + 1) / 2;
    let fdra_bits = usize::BITS as usize - (combinations - 1).leading_zeros() as usize;
    fdra_bits + 4 + 1 + 5 + 2 + 1 + 15
}

fn parse_dci(
    bits: &[u8],
    resource_blocks: u16,
    dmrs_type_a_position: u8,
    kind: DciKind,
) -> Option<Dci> {
    let rb = usize::from(resource_blocks);
    let combinations = rb * (rb + 1) / 2;
    let fdra_bits = usize::BITS as usize - (combinations - 1).leading_zeros() as usize;
    let mut position = 0;
    let mut take = |count: usize| -> Option<usize> {
        let value = bits
            .get(position..position + count)?
            .iter()
            .fold(0_usize, |value, &bit| (value << 1) | usize::from(bit));
        position += count;
        Some(value)
    };
    let (short_message_indicator, short_message) = if kind == DciKind::Paging {
        (Some(take(2)? as u8), Some(take(8)? as u8))
    } else {
        (None, None)
    };
    let riv = take(fdra_bits)?;
    if riv >= combinations {
        return None;
    }
    let length = riv / rb + 1;
    let start = riv % rb;
    let (rb_start, rb_length) = if length + start <= rb {
        (start, length)
    } else {
        (rb - 1 - start, rb + 2 - length)
    };
    let tdra = take(4)?;
    // Default time-domain allocation A rows 1..16 (index = field value).
    let (start_symbol, symbol_length) = match (tdra, dmrs_type_a_position) {
        (0, 2) => (2, 12),
        (0, _) => (3, 11),
        (1, 2) => (2, 10),
        (1, _) => (3, 9),
        (2, 2) => (2, 9),
        (2, _) => (3, 8),
        (3, 2) => (2, 7),
        (3, _) => (3, 6),
        (4, 2) => (2, 5),
        (4, _) => (3, 4),
        (5, 2) => (9, 4),
        (5, _) => (10, 4),
        (6, 2) => (4, 4),
        (6, _) => (6, 4),
        (7, _) => (5, 7),
        (8, _) => (5, 2),
        (9, _) => (9, 2),
        (10, _) => (12, 2),
        (11, _) => (1, 13),
        (12, _) => (1, 6),
        (13, _) => (2, 4),
        (14, _) => (4, 7),
        (15, _) => (8, 4),
        _ => return None,
    };
    let vrb_interleaved = take(1)? == 1;
    let mcs = take(5)? as u8;
    let (redundancy_version, tb_scaling, system_information_indicator) = if kind == DciKind::Si {
        let rv_index = take(2)?;
        let indicator = take(1)? as u8;
        (rv_index, 0, Some(indicator))
    } else {
        let scaling = take(2)? as u8;
        if scaling == 3 {
            return None;
        }
        (0, scaling, None)
    };
    Some(Dci {
        rb_start,
        rb_length,
        time_index: tdra as u8,
        start_symbol,
        symbol_length,
        vrb_interleaved,
        mcs,
        redundancy_version,
        aggregation: 0,
        first_cce: 0,
        tb_scaling,
        system_information_indicator,
        short_message_indicator,
        short_message,
    })
}

impl DciKind {
    pub(super) fn from_rnti(rnti: u16) -> Option<Self> {
        // TS 38.321 §5.1.3: 14 starting symbols, 80 slots, eight
        // frequency occasions and the choice of UL or supplementary UL.
        match rnti {
            0xffff => Some(Self::Si),
            0xfffe => Some(Self::Paging),
            1..=17_920 => Some(Self::Ra),
            _ => None,
        }
    }
}

/// Decode one Type0 candidate once, recovering the RNTI from CRC parity.
pub(super) fn decode_pdcch(
    grid: &SlotGrid,
    pci: u16,
    coreset: &CoresetZero,
    candidate: &PdcchCandidate,
    dmrs_type_a_position: u8,
) -> Option<(Dci, u16)> {
    let payload_bits = dci_payload_bits(coreset.resource_blocks);
    let llrs = candidate_llrs(
        grid,
        coreset,
        pci,
        candidate.first_cce,
        candidate.aggregation_level,
    );
    if llrs.len() != usize::from(candidate.coded_bits) {
        return None;
    }
    let bits = polar::decode(&llrs, payload_bits + 24)?;
    let rnti = polar::dci_recover_rnti(&bits)?;
    let mut dci = parse_dci(
        &bits[..payload_bits],
        coreset.resource_blocks,
        dmrs_type_a_position,
        DciKind::from_rnti(rnti)?,
    )?;
    dci.aggregation = candidate.aggregation_level;
    dci.first_cce = candidate.first_cce;
    Some((dci, rnti))
}
