//! Selective NR `SystemInformation` decoding for SIB2 through SIB5.
//!
//! The parser follows the root ASN.1 field order in TS 38.331 v17.1.0.
//! Extension CHOICE alternatives are length-delimited open types and are
//! skipped without retaining their contents. Root SIB6 through SIB9 are not
//! skipped: their inline bodies have no length delimiter, and SIB6/SIB7 are
//! warning messages, SIB8 is a warning area list, and SIB9 carries time.
//! A message containing one therefore fails closed in this version.

use serde::Serialize;

use super::sib1_uper::{Reader, parse_frequency_bands};

/// A decoded NR `SystemInformation` message with retained SIB2-SIB5 fields.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub(crate) struct SystemInformation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sib2: Option<Sib2>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sib3: Option<Sib3>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sib4: Option<Sib4>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sib5: Option<Sib5>,
}

impl SystemInformation {
    /// Retained SIB type names in numeric order.
    #[cfg(test)]
    pub(crate) fn retained_sib_types(&self) -> Vec<&'static str> {
        let mut types = Vec::new();
        if self.sib2.is_some() {
            types.push("sibType2");
        }
        if self.sib3.is_some() {
            types.push("sibType3");
        }
        if self.sib4.is_some() {
            types.push("sibType4");
        }
        if self.sib5.is_some() {
            types.push("sibType5");
        }
        types
    }
}

/// Measurements thresholds retained as raw ASN.1 integers.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct ThresholdNr {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) rsrp: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) rsrq: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sinr: Option<i64>,
}

/// Speed-state scale factors as ASN.1 indices.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct SpeedStateScaleFactors {
    pub(crate) medium_index: u8,
    pub(crate) high_index: u8,
}

/// Retained NR SIB2 reselection fields.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Sib2 {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) nrof_ss_blocks_to_average: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) abs_thresh_ss_blocks_consolidation: Option<ThresholdNr>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) range_to_best_cell_index: Option<u8>,
    pub(crate) q_hyst_index: u8,
    pub(crate) speed_state_reselection_present: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) serving_s_non_intra_search_p: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) serving_s_non_intra_search_q: Option<i64>,
    pub(crate) serving_thresh_low_p: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) serving_thresh_low_q: Option<i64>,
    pub(crate) serving_priority: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) serving_sub_priority_index: Option<u8>,
    pub(crate) intra_q_rx_lev_min: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) intra_q_rx_lev_min_sul: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) intra_q_qual_min: Option<i64>,
    pub(crate) intra_s_search_p: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) intra_s_search_q: Option<i64>,
    pub(crate) t_reselection: i64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) frequency_bands: Vec<u16>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) frequency_bands_sul: Vec<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) p_max: Option<i64>,
    pub(crate) derive_ssb_index_from_cell: bool,
    pub(crate) extension_additions_present: usize,
}

/// One unexpanded NR PCI range.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct PciRange {
    pub(crate) start: u16,
    pub(crate) count: u16,
}

/// One NR neighbour cell retained from SIB3 or SIB4.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct NeighbourCell {
    pub(crate) physical_cell_id: u16,
    pub(crate) q_offset_index: u8,
}

/// Retained NR SIB3 fields.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Sib3 {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) neighbour_cells: Option<Vec<NeighbourCell>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) excluded_cells: Option<Vec<PciRange>>,
    pub(crate) extension_additions_present: usize,
}

/// One retained NR inter-frequency carrier from SIB4.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct InterFrequency {
    pub(crate) dl_carrier_frequency: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) frequency_bands: Vec<u16>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) frequency_bands_sul: Vec<u16>,
    pub(crate) ssb_subcarrier_spacing_index: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ssb_subcarrier_spacing_hz: Option<u32>,
    pub(crate) derive_ssb_index_from_cell: bool,
    pub(crate) q_rx_lev_min: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) q_rx_lev_min_sul: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) q_qual_min: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) p_max: Option<i64>,
    pub(crate) t_reselection: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) t_reselection_sf: Option<SpeedStateScaleFactors>,
    pub(crate) thresh_x_high_p: i64,
    pub(crate) thresh_x_low_p: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) thresh_x_high_q: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) thresh_x_low_q: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cell_reselection_priority: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cell_reselection_sub_priority_index: Option<u8>,
    /// `None` means the ASN.1 DEFAULT dB0 applies.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) q_offset_frequency_index: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) neighbour_cells: Option<Vec<NeighbourCell>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) excluded_cells: Option<Vec<PciRange>>,
}

/// Retained NR SIB4 fields.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Sib4 {
    pub(crate) inter_frequencies: Vec<InterFrequency>,
    pub(crate) extension_additions_present: usize,
}

/// One E-UTRA neighbour retained from NR SIB5.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct EutraNeighbourCell {
    pub(crate) physical_cell_id: u16,
    pub(crate) q_offset_index: u8,
}

/// One unexpanded E-UTRA PCI range.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct EutraPciRange {
    pub(crate) start: u16,
    pub(crate) count: u16,
}

/// One retained E-UTRA carrier from NR SIB5.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct EutraCarrier {
    pub(crate) carrier_frequency: u32,
    pub(crate) multi_band_info_present: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) neighbour_cells: Option<Vec<EutraNeighbourCell>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) excluded_cells: Option<Vec<EutraPciRange>>,
    pub(crate) allowed_meas_bandwidth_index: u8,
    pub(crate) presence_antenna_port1: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cell_reselection_priority: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cell_reselection_sub_priority_index: Option<u8>,
    pub(crate) thresh_x_high: i64,
    pub(crate) thresh_x_low: i64,
    pub(crate) q_rx_lev_min: i64,
    pub(crate) q_qual_min: i64,
    pub(crate) p_max: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) thresh_x_high_q: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) thresh_x_low_q: Option<i64>,
}

/// Retained NR SIB5 fields.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Sib5 {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) eutra_carriers: Option<Vec<EutraCarrier>>,
    pub(crate) t_reselection: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) t_reselection_sf: Option<SpeedStateScaleFactors>,
    pub(crate) extension_additions_present: usize,
}

fn present<T>(
    presence: &[bool],
    index: usize,
    read: impl FnOnce() -> Option<T>,
) -> Option<Option<T>> {
    if *presence.get(index)? {
        read().map(Some)
    } else {
        Some(None)
    }
}

fn enum_index(reader: &mut Reader<'_>, count: usize) -> Option<u8> {
    u8::try_from(reader.index(count)?).ok()
}

fn integer(reader: &mut Reader<'_>, low: i64, high: i64) -> Option<i64> {
    reader.constrained(low, high)
}

fn scs_hz(index: u8) -> Option<u32> {
    match index {
        0 => Some(15_000),
        1 => Some(30_000),
        2 => Some(60_000),
        3 => Some(120_000),
        4 => Some(240_000),
        5 => Some(480_000),
        6 => Some(960_000),
        _ => None,
    }
}

fn parse_threshold_nr(reader: &mut Reader<'_>) -> Option<ThresholdNr> {
    let (_extension, presence) = reader.sequence_preamble(false, 3)?;
    Some(ThresholdNr {
        rsrp: present(&presence, 0, || integer(reader, 0, 127))?,
        rsrq: present(&presence, 1, || integer(reader, 0, 127))?,
        sinr: present(&presence, 2, || integer(reader, 0, 127))?,
    })
}

fn parse_speed_factors(reader: &mut Reader<'_>) -> Option<SpeedStateScaleFactors> {
    Some(SpeedStateScaleFactors {
        medium_index: enum_index(reader, 4)?,
        high_index: enum_index(reader, 4)?,
    })
}

fn skip_ssb_mtc(reader: &mut Reader<'_>) -> Option<()> {
    let choice = reader.index(6)?;
    let maximum = [4, 9, 19, 39, 79, 159][choice];
    reader.constrained(0, maximum)?;
    reader.index(5)?;
    Some(())
}

fn skip_ss_rssi(reader: &mut Reader<'_>) -> Option<()> {
    let bit_count = reader.length(1, 80)?;
    reader.skip_bit_string_fixed(bit_count)?;
    reader.constrained(0, 3)?;
    Some(())
}

fn skip_ssb_to_measure(reader: &mut Reader<'_>) -> Option<()> {
    let bit_count = [4, 8, 64][reader.index(3)?];
    reader.skip_bit_string_fixed(bit_count)
}

fn skip_late_non_critical(reader: &mut Reader<'_>) -> Option<()> {
    let length = reader.general_length()?;
    reader.skip_bits(length.checked_mul(8)?)
}

fn parse_sib2(reader: &mut Reader<'_>) -> Option<Sib2> {
    let (root_extension, _root_presence) = reader.sequence_preamble(true, 0)?;

    let (common_extension, common_presence) = reader.sequence_preamble(true, 4)?;
    let nrof_ss_blocks_to_average = present(&common_presence, 0, || integer(reader, 2, 16))?;
    let abs_thresh_ss_blocks_consolidation =
        present(&common_presence, 1, || parse_threshold_nr(reader))?;
    let range_to_best_cell_index = present(&common_presence, 2, || enum_index(reader, 31))?;
    let q_hyst_index = enum_index(reader, 16)?;
    let speed_state_reselection_present = common_presence[3];
    if speed_state_reselection_present {
        reader.index(8)?; // t-Evaluation
        reader.index(8)?; // t-HystNormal
        integer(reader, 1, 16)?;
        integer(reader, 1, 16)?;
        parse_speed_factors(reader)?;
    }
    reader.skip_extension_additions(common_extension)?;

    let (serving_extension, serving_presence) = reader.sequence_preamble(true, 4)?;
    let serving_s_non_intra_search_p = present(&serving_presence, 0, || integer(reader, 0, 31))?;
    let serving_s_non_intra_search_q = present(&serving_presence, 1, || integer(reader, 0, 31))?;
    let serving_thresh_low_p = integer(reader, 0, 31)?;
    let serving_thresh_low_q = present(&serving_presence, 2, || integer(reader, 0, 31))?;
    let serving_priority = integer(reader, 0, 7)?;
    let serving_sub_priority_index = present(&serving_presence, 3, || enum_index(reader, 4))?;
    reader.skip_extension_additions(serving_extension)?;

    let (intra_extension, intra_presence) = reader.sequence_preamble(true, 9)?;
    let intra_q_rx_lev_min = integer(reader, -70, -22)?;
    let intra_q_rx_lev_min_sul = present(&intra_presence, 0, || integer(reader, -70, -22))?;
    let intra_q_qual_min = present(&intra_presence, 1, || integer(reader, -43, -12))?;
    let intra_s_search_p = integer(reader, 0, 31)?;
    let intra_s_search_q = present(&intra_presence, 2, || integer(reader, 0, 31))?;
    let t_reselection = integer(reader, 0, 7)?;
    let frequency_bands = if intra_presence[3] {
        parse_frequency_bands(reader)?
    } else {
        Vec::new()
    };
    let frequency_bands_sul = if intra_presence[4] {
        parse_frequency_bands(reader)?
    } else {
        Vec::new()
    };
    let p_max = present(&intra_presence, 5, || integer(reader, -30, 33))?;
    if intra_presence[6] {
        skip_ssb_mtc(reader)?;
    }
    if intra_presence[7] {
        skip_ss_rssi(reader)?;
    }
    if intra_presence[8] {
        skip_ssb_to_measure(reader)?;
    }
    let derive_ssb_index_from_cell = reader.boolean()?;
    reader.skip_extension_additions(intra_extension)?;
    let extension_additions_present = reader.skip_extension_additions(root_extension)?;

    Some(Sib2 {
        nrof_ss_blocks_to_average,
        abs_thresh_ss_blocks_consolidation,
        range_to_best_cell_index,
        q_hyst_index,
        speed_state_reselection_present,
        serving_s_non_intra_search_p,
        serving_s_non_intra_search_q,
        serving_thresh_low_p,
        serving_thresh_low_q,
        serving_priority,
        serving_sub_priority_index,
        intra_q_rx_lev_min,
        intra_q_rx_lev_min_sul,
        intra_q_qual_min,
        intra_s_search_p,
        intra_s_search_q,
        t_reselection,
        frequency_bands,
        frequency_bands_sul,
        p_max,
        derive_ssb_index_from_cell,
        extension_additions_present,
    })
}

const PCI_RANGE_COUNTS: [u16; 15] = [
    4, 8, 12, 16, 24, 32, 48, 64, 84, 96, 128, 168, 252, 504, 1008,
];

fn parse_pci_range(reader: &mut Reader<'_>) -> Option<PciRange> {
    let (_extension, presence) = reader.sequence_preamble(false, 1)?;
    let start = u16::try_from(integer(reader, 0, 1007)?).ok()?;
    let count = present(&presence, 0, || {
        let index = usize::from(enum_index(reader, 16)?);
        PCI_RANGE_COUNTS.get(index).copied()
    })?
    .unwrap_or(1);
    if u32::from(start) + u32::from(count) > 1008 {
        return None;
    }
    Some(PciRange { start, count })
}

fn parse_neighbour_cell(reader: &mut Reader<'_>) -> Option<NeighbourCell> {
    let (extension, presence) = reader.sequence_preamble(true, 3)?;
    let cell = NeighbourCell {
        physical_cell_id: u16::try_from(integer(reader, 0, 1007)?).ok()?,
        q_offset_index: enum_index(reader, 31)?,
    };
    for is_present in presence {
        if is_present {
            integer(reader, 1, 8)?;
        }
    }
    reader.skip_extension_additions(extension)?;
    Some(cell)
}

fn parse_sib3(reader: &mut Reader<'_>) -> Option<Sib3> {
    let (extension, presence) = reader.sequence_preamble(true, 3)?;
    let neighbour_cells = present(&presence, 0, || {
        let count = reader.length(1, 16)?;
        let mut cells = Vec::new();
        for _ in 0..count {
            cells.push(parse_neighbour_cell(reader)?);
        }
        Some(cells)
    })?;
    let excluded_cells = present(&presence, 1, || {
        let count = reader.length(1, 16)?;
        let mut cells = Vec::new();
        for _ in 0..count {
            cells.push(parse_pci_range(reader)?);
        }
        Some(cells)
    })?;
    if presence[2] {
        skip_late_non_critical(reader)?;
    }
    let extension_additions_present = reader.skip_extension_additions(extension)?;
    Some(Sib3 {
        neighbour_cells,
        excluded_cells,
        extension_additions_present,
    })
}

fn parse_inter_frequency(reader: &mut Reader<'_>) -> Option<InterFrequency> {
    let (extension, presence) = reader.sequence_preamble(true, 17)?;
    let dl_carrier_frequency = u32::try_from(reader.constrained(0, 3_279_165)?).ok()?;
    let frequency_bands = if presence[0] {
        parse_frequency_bands(reader)?
    } else {
        Vec::new()
    };
    let frequency_bands_sul = if presence[1] {
        parse_frequency_bands(reader)?
    } else {
        Vec::new()
    };
    if presence[2] {
        integer(reader, 2, 16)?;
    }
    if presence[3] {
        parse_threshold_nr(reader)?;
    }
    if presence[4] {
        skip_ssb_mtc(reader)?;
    }
    let ssb_subcarrier_spacing_index = enum_index(reader, 8)?;
    if presence[5] {
        skip_ssb_to_measure(reader)?;
    }
    let derive_ssb_index_from_cell = reader.boolean()?;
    if presence[6] {
        skip_ss_rssi(reader)?;
    }
    let q_rx_lev_min = integer(reader, -70, -22)?;
    let q_rx_lev_min_sul = present(&presence, 7, || integer(reader, -70, -22))?;
    let q_qual_min = present(&presence, 8, || integer(reader, -43, -12))?;
    let p_max = present(&presence, 9, || integer(reader, -30, 33))?;
    let t_reselection = integer(reader, 0, 7)?;
    let t_reselection_sf = present(&presence, 10, || parse_speed_factors(reader))?;
    let thresh_x_high_p = integer(reader, 0, 31)?;
    let thresh_x_low_p = integer(reader, 0, 31)?;
    let (thresh_x_high_q, thresh_x_low_q) = if presence[11] {
        (Some(integer(reader, 0, 31)?), Some(integer(reader, 0, 31)?))
    } else {
        (None, None)
    };
    let cell_reselection_priority = present(&presence, 12, || integer(reader, 0, 7))?;
    let cell_reselection_sub_priority_index = present(&presence, 13, || enum_index(reader, 4))?;
    let q_offset_frequency_index = present(&presence, 14, || enum_index(reader, 31))?;
    let neighbour_cells = present(&presence, 15, || {
        let count = reader.length(1, 16)?;
        let mut cells = Vec::new();
        for _ in 0..count {
            cells.push(parse_neighbour_cell(reader)?);
        }
        Some(cells)
    })?;
    let excluded_cells = present(&presence, 16, || {
        let count = reader.length(1, 16)?;
        let mut cells = Vec::new();
        for _ in 0..count {
            cells.push(parse_pci_range(reader)?);
        }
        Some(cells)
    })?;
    reader.skip_extension_additions(extension)?;
    Some(InterFrequency {
        dl_carrier_frequency,
        frequency_bands,
        frequency_bands_sul,
        ssb_subcarrier_spacing_index,
        ssb_subcarrier_spacing_hz: scs_hz(ssb_subcarrier_spacing_index),
        derive_ssb_index_from_cell,
        q_rx_lev_min,
        q_rx_lev_min_sul,
        q_qual_min,
        p_max,
        t_reselection,
        t_reselection_sf,
        thresh_x_high_p,
        thresh_x_low_p,
        thresh_x_high_q,
        thresh_x_low_q,
        cell_reselection_priority,
        cell_reselection_sub_priority_index,
        q_offset_frequency_index,
        neighbour_cells,
        excluded_cells,
    })
}

fn parse_sib4(reader: &mut Reader<'_>) -> Option<Sib4> {
    let (extension, presence) = reader.sequence_preamble(true, 1)?;
    let count = reader.length(1, 8)?;
    let mut inter_frequencies = Vec::new();
    for _ in 0..count {
        inter_frequencies.push(parse_inter_frequency(reader)?);
    }
    if presence[0] {
        skip_late_non_critical(reader)?;
    }
    let extension_additions_present = reader.skip_extension_additions(extension)?;
    Some(Sib4 {
        inter_frequencies,
        extension_additions_present,
    })
}

fn skip_eutra_multi_band_list(reader: &mut Reader<'_>) -> Option<()> {
    let count = reader.length(1, 8)?;
    for _ in 0..count {
        let (_extension, presence) = reader.sequence_preamble(false, 1)?;
        reader.constrained(1, 256)?;
        if presence[0] {
            let values = reader.length(1, 8)?;
            for _ in 0..values {
                let (_value_extension, value_presence) = reader.sequence_preamble(false, 2)?;
                if value_presence[0] {
                    reader.constrained(-30, 33)?;
                }
                if value_presence[1] {
                    reader.constrained(1, 288)?;
                }
            }
        }
    }
    Some(())
}

const EUTRA_RANGE_COUNTS: [u16; 14] = [4, 8, 12, 16, 24, 32, 48, 64, 84, 96, 128, 168, 252, 504];

fn parse_eutra_range(reader: &mut Reader<'_>) -> Option<EutraPciRange> {
    let (_extension, presence) = reader.sequence_preamble(false, 1)?;
    let start = u16::try_from(integer(reader, 0, 503)?).ok()?;
    let count = present(&presence, 0, || {
        let index = usize::from(enum_index(reader, 16)?);
        EUTRA_RANGE_COUNTS.get(index).copied()
    })?
    .unwrap_or(1);
    if u32::from(start) + u32::from(count) > 504 {
        return None;
    }
    Some(EutraPciRange { start, count })
}

fn parse_eutra_carrier(reader: &mut Reader<'_>) -> Option<EutraCarrier> {
    let (_extension, presence) = reader.sequence_preamble(false, 6)?;
    let carrier_frequency = u32::try_from(reader.constrained(0, 262_143)?).ok()?;
    let multi_band_info_present = presence[0];
    if multi_band_info_present {
        skip_eutra_multi_band_list(reader)?;
    }
    let neighbour_cells = present(&presence, 1, || {
        let count = reader.length(1, 8)?;
        let mut cells = Vec::new();
        for _ in 0..count {
            let (_cell_extension, cell_presence) = reader.sequence_preamble(false, 2)?;
            let physical_cell_id = u16::try_from(integer(reader, 0, 503)?).ok()?;
            let q_offset_index = enum_index(reader, 31)?;
            for is_present in cell_presence {
                if is_present {
                    integer(reader, 1, 8)?;
                }
            }
            cells.push(EutraNeighbourCell {
                physical_cell_id,
                q_offset_index,
            });
        }
        Some(cells)
    })?;
    let excluded_cells = present(&presence, 2, || {
        let count = reader.length(1, 16)?;
        let mut cells = Vec::new();
        for _ in 0..count {
            cells.push(parse_eutra_range(reader)?);
        }
        Some(cells)
    })?;
    let allowed_meas_bandwidth_index = enum_index(reader, 6)?;
    let presence_antenna_port1 = reader.boolean()?;
    let cell_reselection_priority = present(&presence, 3, || integer(reader, 0, 7))?;
    let cell_reselection_sub_priority_index = present(&presence, 4, || enum_index(reader, 4))?;
    let thresh_x_high = integer(reader, 0, 31)?;
    let thresh_x_low = integer(reader, 0, 31)?;
    let q_rx_lev_min = integer(reader, -70, -22)?;
    let q_qual_min = integer(reader, -34, -3)?;
    let p_max = integer(reader, -30, 33)?;
    let (thresh_x_high_q, thresh_x_low_q) = if presence[5] {
        (Some(integer(reader, 0, 31)?), Some(integer(reader, 0, 31)?))
    } else {
        (None, None)
    };
    Some(EutraCarrier {
        carrier_frequency,
        multi_band_info_present,
        neighbour_cells,
        excluded_cells,
        allowed_meas_bandwidth_index,
        presence_antenna_port1,
        cell_reselection_priority,
        cell_reselection_sub_priority_index,
        thresh_x_high,
        thresh_x_low,
        q_rx_lev_min,
        q_qual_min,
        p_max,
        thresh_x_high_q,
        thresh_x_low_q,
    })
}

fn parse_sib5(reader: &mut Reader<'_>) -> Option<Sib5> {
    let (extension, presence) = reader.sequence_preamble(true, 3)?;
    let eutra_carriers = present(&presence, 0, || {
        let count = reader.length(1, 8)?;
        let mut carriers = Vec::new();
        for _ in 0..count {
            carriers.push(parse_eutra_carrier(reader)?);
        }
        Some(carriers)
    })?;
    let t_reselection = integer(reader, 0, 7)?;
    let t_reselection_sf = present(&presence, 1, || parse_speed_factors(reader))?;
    if presence[2] {
        skip_late_non_critical(reader)?;
    }
    let extension_additions_present = reader.skip_extension_additions(extension)?;
    Some(Sib5 {
        eutra_carriers,
        t_reselection,
        t_reselection_sf,
        extension_additions_present,
    })
}

/// Parse one NR BCCH-DL-SCH `SystemInformation` transport block.
///
/// Root SIB6 through SIB9 abort the whole message because their inline
/// bodies cannot be skipped safely. Extension alternatives are skipped as
/// open types.
pub(crate) fn parse(bytes: &[u8]) -> Option<SystemInformation> {
    let mut reader = Reader::new(bytes);
    if reader.index(2)? != 0 || reader.index(2)? != 0 {
        return None;
    }
    if reader.boolean()? {
        return None;
    }
    let (_extension, _presence) = reader.sequence_preamble(false, 2)?;
    let count = reader.length(1, 32)?;
    let mut information = SystemInformation::default();
    for _ in 0..count {
        let (is_extension, index) = reader.extensible_index(8)?;
        if is_extension {
            reader.skip_open_type()?;
            continue;
        }
        match index {
            0 => {
                if information.sib2.is_some() {
                    return None;
                }
                information.sib2 = Some(parse_sib2(&mut reader)?);
            }
            1 => {
                if information.sib3.is_some() {
                    return None;
                }
                information.sib3 = Some(parse_sib3(&mut reader)?);
            }
            2 => {
                if information.sib4.is_some() {
                    return None;
                }
                information.sib4 = Some(parse_sib4(&mut reader)?);
            }
            3 => {
                if information.sib5.is_some() {
                    return None;
                }
                information.sib5 = Some(parse_sib5(&mut reader)?);
            }
            _ => return None,
        }
    }
    Some(information)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Writer {
        bits: Vec<u8>,
    }

    impl Writer {
        fn new() -> Self {
            Self { bits: Vec::new() }
        }

        fn push(&mut self, value: u64, width: u32) {
            for shift in (0..width).rev() {
                self.bits.push(((value >> shift) & 1) as u8);
            }
        }

        fn flag(&mut self, value: bool) {
            self.push(u64::from(value), 1);
        }

        fn integer(&mut self, value: i64, low: i64, width: u32) {
            self.push(u64::try_from(value - low).unwrap(), width);
        }

        fn bytes(&self) -> Vec<u8> {
            let mut bytes = Vec::new();
            for chunk in self.bits.chunks(8) {
                let mut byte = 0_u8;
                for index in 0..8 {
                    byte = (byte << 1) | chunk.get(index).copied().unwrap_or(0);
                }
                bytes.push(byte);
            }
            bytes
        }
    }

    fn message(count: u64, write: impl FnOnce(&mut Writer)) -> Vec<u8> {
        let mut writer = Writer::new();
        writer.push(0, 1); // c1
        writer.push(0, 1); // systemInformation
        writer.flag(false); // systemInformation-r16 branch
        writer.flag(false); // no lateNonCriticalExtension
        writer.flag(false); // no nonCriticalExtension
        writer.push(count - 1, 5);
        write(&mut writer);
        writer.bytes()
    }

    fn root_choice(writer: &mut Writer, index: u64) {
        writer.flag(false);
        writer.push(index, 3);
    }

    fn write_sib2(writer: &mut Writer) {
        writer.flag(false); // root extension absent
        writer.flag(false); // common extension absent
        for _ in 0..4 {
            writer.flag(false);
        }
        writer.push(1, 4); // q-Hyst
        writer.flag(false); // serving extension absent
        for _ in 0..4 {
            writer.flag(false);
        }
        writer.integer(3, 0, 5);
        writer.integer(2, 0, 3);
        writer.flag(false); // intra extension absent
        for _ in 0..9 {
            writer.flag(false);
        }
        writer.integer(-60, -70, 6);
        writer.integer(4, 0, 5);
        writer.integer(2, 0, 3);
        writer.flag(true); // deriveSSB-IndexFromCell
    }

    fn write_sib3(writer: &mut Writer) {
        writer.flag(false);
        writer.flag(true); // neighbour list
        writer.flag(false);
        writer.flag(false);
        writer.push(0, 4); // one cell
        writer.flag(false); // entry extension absent
        for _ in 0..3 {
            writer.flag(false);
        }
        writer.integer(321, 0, 10);
        writer.push(15, 5);
    }

    fn write_sib4(writer: &mut Writer) {
        writer.flag(false);
        writer.flag(false); // no late extension
        writer.push(0, 3); // one frequency
        writer.flag(false); // entry extension absent
        for _ in 0..17 {
            writer.flag(false);
        }
        writer.push(123_456, 22);
        writer.integer(-60, -70, 6);
        writer.push(1, 3); // SSB 30 kHz
        writer.flag(false);
        writer.integer(2, 0, 3);
        writer.integer(10, 0, 5);
        writer.integer(5, 0, 5);
    }

    fn write_sib5(writer: &mut Writer) {
        writer.flag(false);
        writer.flag(true); // E-UTRA carrier list
        writer.flag(false); // no speed factors
        writer.flag(false); // no late extension
        writer.push(0, 3); // one carrier
        for _ in 0..6 {
            writer.flag(false);
        }
        writer.push(5230, 18);
        writer.push(4, 3); // allowed measurement bandwidth
        writer.flag(true);
        writer.integer(10, 0, 5);
        writer.integer(5, 0, 5);
        writer.integer(-60, -70, 6);
        writer.integer(-10, -34, 5);
        writer.integer(23, -30, 6);
        writer.integer(3, 0, 3);
    }

    #[test]
    fn parses_sib2_through_sib5_in_one_message() {
        let bytes = message(4, |writer| {
            root_choice(writer, 0);
            write_sib2(writer);
            root_choice(writer, 1);
            write_sib3(writer);
            root_choice(writer, 2);
            write_sib4(writer);
            root_choice(writer, 3);
            write_sib5(writer);
        });
        let parsed = parse(&bytes).unwrap();
        assert_eq!(parsed.sib2.as_ref().unwrap().intra_q_rx_lev_min, -60);
        assert_eq!(
            parsed
                .sib3
                .as_ref()
                .unwrap()
                .neighbour_cells
                .as_ref()
                .unwrap()[0]
                .physical_cell_id,
            321
        );
        assert_eq!(
            parsed.sib4.as_ref().unwrap().inter_frequencies[0].dl_carrier_frequency,
            123_456
        );
        assert_eq!(
            parsed.sib4.as_ref().unwrap().inter_frequencies[0].ssb_subcarrier_spacing_hz,
            Some(30_000)
        );
        assert_eq!(
            parsed
                .sib5
                .as_ref()
                .unwrap()
                .eutra_carriers
                .as_ref()
                .unwrap()[0]
                .carrier_frequency,
            5230
        );
        assert_eq!(
            parsed.retained_sib_types(),
            vec!["sibType2", "sibType3", "sibType4", "sibType5"]
        );
    }

    #[test]
    fn extension_sib_is_skipped_without_pre_alignment_and_warning_root_aborts() {
        let bytes = message(2, |writer| {
            writer.flag(true); // extension CHOICE
            writer.flag(false); // normally-small short form
            writer.push(0, 6);
            writer.flag(false); // short open-type length
            writer.push(2, 7);
            writer.push(0xab, 8);
            writer.push(0xcd, 8);
            root_choice(writer, 1);
            write_sib3(writer);
        });
        assert_eq!(
            parse(&bytes).unwrap().retained_sib_types(),
            vec!["sibType3"]
        );

        let warning = message(1, |writer| root_choice(writer, 4)); // SIB6
        assert!(parse(&warning).is_none());
    }
}
