//! Selective LTE `SystemInformation` decoding for SIB2 through SIB8.
//!
//! The parser follows the root ASN.1 field order in TS 36.331. Root SIB
//! bodies are encoded inline in UPER, so an unknown root SIB9, SIB10 or SIB11
//! makes the whole message unsupported rather than being skipped. Extension
//! CHOICE alternatives are length-delimited open types and are skipped
//! without retaining their contents. SIB8 system-time and long-code fields
//! are traversed only; they are not represented in the returned types.

use serde::Serialize;

use super::sib1::uper::Reader;

/// A decoded LTE `SystemInformation` message containing only the retained
/// root SIB2 through SIB8 evidence.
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sib6: Option<Sib6>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sib7: Option<Sib7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sib8: Option<Sib8>,
}

impl SystemInformation {
    /// SIB type names retained from this message, in numeric order.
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
        if self.sib6.is_some() {
            types.push("sibType6");
        }
        if self.sib7.is_some() {
            types.push("sibType7");
        }
        if self.sib8.is_some() {
            types.push("sibType8");
        }
        types
    }
}

/// One access-class barring configuration from SIB2.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct AcBarringConfig {
    pub(crate) factor_index: u8,
    pub(crate) time_index: u8,
    pub(crate) special_ac_barring: u8,
}

/// SIB2 access-class barring information.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct AcBarringInfo {
    pub(crate) emergency_call_barred: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) signalling: Option<AcBarringConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) data: Option<AcBarringConfig>,
}

/// Retained SIB2 random-access supervision fields.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct RachConfig {
    pub(crate) number_of_ra_preambles_index: u8,
    pub(crate) preamble_trans_max_index: u8,
    pub(crate) ra_response_window_size_index: u8,
    pub(crate) mac_contention_resolution_timer_index: u8,
    pub(crate) max_harq_msg3_transmissions: u8,
}

/// SIB2 paging-channel configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct PcchConfig {
    pub(crate) default_paging_cycle_frames: u16,
    /// ASN.1 index into `fourT, twoT, T, halfT, quarterT, oneEighthT,
    /// oneSixteenthT, oneThirtySecondT`.
    pub(crate) n_b_index: u8,
}

/// SIB2 UE timers and constants, as ASN.1 enumeration indices.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct UeTimers {
    pub(crate) t300_index: u8,
    pub(crate) t301_index: u8,
    pub(crate) t310_index: u8,
    pub(crate) n310_index: u8,
    pub(crate) t311_index: u8,
    pub(crate) n311_index: u8,
}

/// One retained MBSFN subframe allocation from SIB2.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct MbsfnSubframeConfig {
    pub(crate) radioframe_allocation_period_index: u8,
    pub(crate) radioframe_allocation_offset: u8,
    /// The one-frame (6-bit) or four-frame (24-bit) allocation bitmap.
    pub(crate) subframe_allocation_bits: usize,
    pub(crate) subframe_allocation: Vec<u8>,
}

/// Retained SIB2 fields.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Sib2 {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ac_barring_info: Option<AcBarringInfo>,
    pub(crate) rach_config: RachConfig,
    pub(crate) modification_period_coeff_index: u8,
    pub(crate) pcch_config: PcchConfig,
    pub(crate) ue_timers: UeTimers,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ul_carrier_frequency: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ul_bandwidth: Option<i64>,
    pub(crate) additional_spectrum_emission: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) mbsfn_subframe_configs: Option<Vec<MbsfnSubframeConfig>>,
    pub(crate) time_alignment_timer_index: u8,
    pub(crate) extension_additions_present: usize,
}

/// Speed-state reselection scale factors as ASN.1 indices.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct SpeedStateScaleFactors {
    pub(crate) medium_index: u8,
    pub(crate) high_index: u8,
}

/// Retained SIB3 reselection fields.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Sib3 {
    pub(crate) q_hyst_index: u8,
    pub(crate) speed_state_reselection_present: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) serving_s_non_intra_search: Option<i64>,
    pub(crate) serving_thresh_low: i64,
    pub(crate) serving_priority: i64,
    pub(crate) intra_q_rx_lev_min: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) intra_p_max: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) intra_s_search: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) allowed_meas_bandwidth_index: Option<u8>,
    pub(crate) presence_antenna_port1: bool,
    pub(crate) neighbour_cell_config: u8,
    pub(crate) t_reselection: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) t_reselection_sf: Option<SpeedStateScaleFactors>,
    pub(crate) extension_additions_present: usize,
}

/// One unexpanded physical-cell-ID range.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct PhysCellRange {
    pub(crate) start: u16,
    pub(crate) count: u16,
}

/// One retained intra- or inter-frequency neighbour cell.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct NeighbourCell {
    pub(crate) physical_cell_id: u16,
    pub(crate) q_offset_index: u8,
}

/// Retained SIB4 fields.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Sib4 {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) intra_neighbour_cells: Option<Vec<NeighbourCell>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) intra_excluded_cells: Option<Vec<PhysCellRange>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) csg_physical_cell_range: Option<PhysCellRange>,
    pub(crate) extension_additions_present: usize,
}

/// One retained SIB5 inter-frequency carrier.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct InterFrequency {
    pub(crate) dl_carrier_frequency: u32,
    pub(crate) q_rx_lev_min: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) p_max: Option<i64>,
    pub(crate) t_reselection: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) t_reselection_sf: Option<SpeedStateScaleFactors>,
    pub(crate) thresh_x_high: i64,
    pub(crate) thresh_x_low: i64,
    pub(crate) allowed_meas_bandwidth_index: u8,
    pub(crate) presence_antenna_port1: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cell_reselection_priority: Option<i64>,
    pub(crate) neighbour_cell_config: u8,
    /// `None` means the ASN.1 DEFAULT dB0 applies.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) q_offset_frequency_index: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) neighbour_cells: Option<Vec<NeighbourCell>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) excluded_cells: Option<Vec<PhysCellRange>>,
}

/// Retained SIB5 fields.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Sib5 {
    pub(crate) inter_frequencies: Vec<InterFrequency>,
    pub(crate) extension_additions_present: usize,
}

/// One retained UTRA carrier from SIB6.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct UtraCarrier {
    pub(crate) carrier_frequency: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cell_reselection_priority: Option<i64>,
    pub(crate) thresh_x_high: i64,
    pub(crate) thresh_x_low: i64,
    pub(crate) q_rx_lev_min: i64,
    pub(crate) p_max_utra: i64,
    /// FDD only; TDD carriers have no q-QualMin field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) q_qual_min: Option<i64>,
}

/// Retained SIB6 fields.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Sib6 {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) utra_fdd_carriers: Option<Vec<UtraCarrier>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) utra_tdd_carriers: Option<Vec<UtraCarrier>>,
    pub(crate) t_reselection: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) t_reselection_sf: Option<SpeedStateScaleFactors>,
    pub(crate) extension_additions_present: usize,
}

/// How following GERAN ARFCNs are encoded in SIB7.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum GeranFollowingArfcns {
    Explicit,
    EquallySpaced,
    VariableBitmap,
}

/// One retained GERAN frequency group from SIB7.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct GeranFrequencyGroup {
    pub(crate) starting_arfcn: u16,
    pub(crate) band_indicator_index: u8,
    pub(crate) following_arfcns: GeranFollowingArfcns,
    /// Explicit values, spacing/count, or bitmap bytes according to the
    /// encoding named by `following_arfcns`. Equally-spaced values are not
    /// expanded here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) explicit_arfcns: Option<Vec<u16>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) arfcn_spacing: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) following_arfcn_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) arfcn_bitmap: Option<Vec<u8>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cell_reselection_priority: Option<i64>,
    pub(crate) ncc_permitted: u8,
    pub(crate) q_rx_lev_min: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) p_max_geran: Option<i64>,
    pub(crate) thresh_x_high: i64,
    pub(crate) thresh_x_low: i64,
}

/// Retained SIB7 fields.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Sib7 {
    pub(crate) t_reselection: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) t_reselection_sf: Option<SpeedStateScaleFactors>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) frequency_groups: Option<Vec<GeranFrequencyGroup>>,
    pub(crate) extension_additions_present: usize,
}

/// One CDMA2000 band-class reselection entry from SIB8.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct CdmaBandClass {
    pub(crate) band_class_index: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cell_reselection_priority: Option<i64>,
    pub(crate) thresh_x_high: i64,
    pub(crate) thresh_x_low: i64,
}

/// One CDMA2000 frequency and its retained pilot PN offsets.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct CdmaFrequencyCells {
    pub(crate) arfcn: u16,
    pub(crate) physical_cell_ids: Vec<u16>,
}

/// CDMA2000 neighbours in one band class.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct CdmaBandClassCells {
    pub(crate) band_class_index: u8,
    pub(crate) frequencies: Vec<CdmaFrequencyCells>,
}

/// Retained reselection parameters for one CDMA2000 system.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct CdmaReselection {
    pub(crate) band_classes: Vec<CdmaBandClass>,
    pub(crate) neighbour_cells: Vec<CdmaBandClassCells>,
    pub(crate) t_reselection: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) t_reselection_sf: Option<SpeedStateScaleFactors>,
}

/// Retained SIB8 fields. CDMA system time, HRPD/1xRTT registration data and
/// long-code state are traversed only and deliberately have no fields here.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Sib8 {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) search_window_size: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) hrpd_reselection: Option<CdmaReselection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) one_x_rtt_reselection: Option<CdmaReselection>,
    pub(crate) extension_additions_present: usize,
}

fn enum_index(reader: &mut Reader<'_>, count: usize) -> Option<u8> {
    u8::try_from(reader.index(count)?).ok()
}

fn integer(reader: &mut Reader<'_>, low: i64, high: i64) -> Option<i64> {
    reader.constrained(low, high)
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

fn parse_ac_barring_config(reader: &mut Reader<'_>) -> Option<AcBarringConfig> {
    Some(AcBarringConfig {
        factor_index: enum_index(reader, 16)?,
        time_index: enum_index(reader, 8)?,
        special_ac_barring: u8::try_from(reader.bits(5)?).ok()?,
    })
}

fn parse_ac_barring_info(reader: &mut Reader<'_>) -> Option<AcBarringInfo> {
    let (_extension, presence) = reader.sequence_preamble(false, 2)?;
    let emergency_call_barred = reader.boolean()?;
    let signalling = present(&presence, 0, || parse_ac_barring_config(reader))?;
    let data = present(&presence, 1, || parse_ac_barring_config(reader))?;
    Some(AcBarringInfo {
        emergency_call_barred,
        signalling,
        data,
    })
}

fn parse_rach_config(reader: &mut Reader<'_>) -> Option<RachConfig> {
    let (extension, _presence) = reader.sequence_preamble(true, 0)?;
    let (_preamble_extension, group_a_present) = reader.sequence_preamble(false, 1)?;
    let number_of_ra_preambles_index = enum_index(reader, 16)?;
    if group_a_present[0] {
        let (group_extension, _presence) = reader.sequence_preamble(true, 0)?;
        reader.index(15)?;
        reader.index(4)?;
        reader.index(8)?;
        reader.skip_extension_additions(group_extension)?;
    }
    reader.index(4)?; // power-ramping step
    reader.index(16)?; // initial received target power
    let preamble_trans_max_index = enum_index(reader, 11)?;
    let ra_response_window_size_index = enum_index(reader, 8)?;
    let mac_contention_resolution_timer_index = enum_index(reader, 8)?;
    let max_harq_msg3_transmissions = u8::try_from(integer(reader, 1, 8)?).ok()?;
    reader.skip_extension_additions(extension)?;
    Some(RachConfig {
        number_of_ra_preambles_index,
        preamble_trans_max_index,
        ra_response_window_size_index,
        mac_contention_resolution_timer_index,
        max_harq_msg3_transmissions,
    })
}

fn skip_radio_resource_remainder(reader: &mut Reader<'_>) -> Option<()> {
    // PRACH-ConfigSIB: root sequence index, PRACH index, high-speed flag,
    // zero-correlation-zone config and frequency offset.
    integer(reader, 0, 837)?;
    integer(reader, 0, 63)?;
    reader.boolean()?;
    integer(reader, 0, 15)?;
    integer(reader, 0, 94)?;
    // PDSCH-ConfigCommon.
    integer(reader, -60, 50)?;
    integer(reader, 0, 3)?;
    // PUSCH-ConfigCommon and UL reference-signal config.
    integer(reader, 1, 4)?;
    reader.index(2)?;
    integer(reader, 0, 98)?;
    reader.boolean()?;
    reader.boolean()?;
    integer(reader, 0, 29)?;
    reader.boolean()?;
    integer(reader, 0, 7)?;
    // PUCCH-ConfigCommon.
    reader.index(3)?;
    integer(reader, 0, 98)?;
    integer(reader, 0, 7)?;
    integer(reader, 0, 2047)?;
    // SoundingRS-UL-ConfigCommon.
    if reader.boolean()? {
        let (_extension, presence) = reader.sequence_preamble(false, 1)?;
        reader.index(8)?;
        reader.index(16)?;
        reader.boolean()?;
        let _max_up_pts_present = presence[0]; // ENUMERATED {true}: zero bits
    }
    // UplinkPowerControlCommon.
    integer(reader, -126, 24)?;
    reader.index(8)?;
    integer(reader, -127, -96)?;
    reader.index(3)?;
    reader.index(3)?;
    reader.index(4)?;
    reader.index(3)?;
    reader.index(3)?;
    integer(reader, -1, 6)?;
    // UL cyclic-prefix length.
    reader.index(2)?;
    Some(())
}

fn parse_ue_timers(reader: &mut Reader<'_>) -> Option<UeTimers> {
    let (extension, _presence) = reader.sequence_preamble(true, 0)?;
    let timers = UeTimers {
        t300_index: enum_index(reader, 8)?,
        t301_index: enum_index(reader, 8)?,
        t310_index: enum_index(reader, 7)?,
        n310_index: enum_index(reader, 8)?,
        t311_index: enum_index(reader, 7)?,
        n311_index: enum_index(reader, 8)?,
    };
    reader.skip_extension_additions(extension)?;
    Some(timers)
}

fn parse_sib2(reader: &mut Reader<'_>) -> Option<Sib2> {
    let (extension, presence) = reader.sequence_preamble(true, 2)?;
    let ac_barring_info = present(&presence, 0, || parse_ac_barring_info(reader))?;

    let (radio_extension, _radio_presence) = reader.sequence_preamble(true, 0)?;
    let rach_config = parse_rach_config(reader)?;
    let modification_period_coeff_index = enum_index(reader, 4)?;
    let pcch_config = PcchConfig {
        default_paging_cycle_frames: [32, 64, 128, 256][usize::from(enum_index(reader, 4)?)],
        n_b_index: enum_index(reader, 8)?,
    };
    skip_radio_resource_remainder(reader)?;
    reader.skip_extension_additions(radio_extension)?;

    let ue_timers = parse_ue_timers(reader)?;
    let (_frequency_extension, frequency_presence) = reader.sequence_preamble(false, 2)?;
    let ul_carrier_frequency = present(&frequency_presence, 0, || {
        u32::try_from(reader.bits(16)?).ok()
    })?;
    let ul_bandwidth = present(&frequency_presence, 1, || integer(reader, 0, 5))?;
    let additional_spectrum_emission = integer(reader, 1, 32)?;

    let mbsfn_subframe_configs = present(&presence, 1, || {
        let count = reader.length(1, 8)?;
        let mut configs = Vec::new();
        for _ in 0..count {
            let radioframe_allocation_period_index = enum_index(reader, 6)?;
            let radioframe_allocation_offset = u8::try_from(integer(reader, 0, 7)?).ok()?;
            let bit_count = if reader.boolean()? { 24 } else { 6 };
            let subframe_allocation = reader.bit_string_fixed(bit_count)?;
            configs.push(MbsfnSubframeConfig {
                radioframe_allocation_period_index,
                radioframe_allocation_offset,
                subframe_allocation_bits: bit_count,
                subframe_allocation,
            });
        }
        Some(configs)
    })?;

    let time_alignment_timer_index = enum_index(reader, 8)?;
    let extension_additions_present = reader.skip_extension_additions(extension)?;
    Some(Sib2 {
        ac_barring_info,
        rach_config,
        modification_period_coeff_index,
        pcch_config,
        ue_timers,
        ul_carrier_frequency,
        ul_bandwidth,
        additional_spectrum_emission,
        mbsfn_subframe_configs,
        time_alignment_timer_index,
        extension_additions_present,
    })
}

fn parse_speed_scale_factors(reader: &mut Reader<'_>) -> Option<SpeedStateScaleFactors> {
    Some(SpeedStateScaleFactors {
        medium_index: enum_index(reader, 4)?,
        high_index: enum_index(reader, 4)?,
    })
}

fn parse_sib3(reader: &mut Reader<'_>) -> Option<Sib3> {
    let (extension, _presence) = reader.sequence_preamble(true, 0)?;

    let (_common_extension, speed_state_present) = reader.sequence_preamble(false, 1)?;
    let q_hyst_index = enum_index(reader, 16)?;
    let speed_state_reselection_present = speed_state_present[0];
    if speed_state_reselection_present {
        // MobilityStateParameters, then Q-HystSF.
        reader.index(8)?;
        reader.index(8)?;
        integer(reader, 1, 16)?;
        integer(reader, 1, 16)?;
        parse_speed_scale_factors(reader)?;
    }

    let (_serving_extension, serving_presence) = reader.sequence_preamble(false, 1)?;
    let serving_s_non_intra_search = present(&serving_presence, 0, || integer(reader, 0, 31))?;
    let serving_thresh_low = integer(reader, 0, 31)?;
    let serving_priority = integer(reader, 0, 7)?;

    let (_intra_extension, intra_presence) = reader.sequence_preamble(false, 4)?;
    let intra_q_rx_lev_min = integer(reader, -70, -22)?;
    let intra_p_max = present(&intra_presence, 0, || integer(reader, -30, 33))?;
    let intra_s_search = present(&intra_presence, 1, || integer(reader, 0, 31))?;
    let allowed_meas_bandwidth_index = present(&intra_presence, 2, || enum_index(reader, 6))?;
    let presence_antenna_port1 = reader.boolean()?;
    let neighbour_cell_config = u8::try_from(reader.bits(2)?).ok()?;
    let t_reselection = integer(reader, 0, 7)?;
    let t_reselection_sf = present(&intra_presence, 3, || parse_speed_scale_factors(reader))?;

    let extension_additions_present = reader.skip_extension_additions(extension)?;
    Some(Sib3 {
        q_hyst_index,
        speed_state_reselection_present,
        serving_s_non_intra_search,
        serving_thresh_low,
        serving_priority,
        intra_q_rx_lev_min,
        intra_p_max,
        intra_s_search,
        allowed_meas_bandwidth_index,
        presence_antenna_port1,
        neighbour_cell_config,
        t_reselection,
        t_reselection_sf,
        extension_additions_present,
    })
}

const PHYS_CELL_RANGE_COUNTS: [u16; 14] =
    [4, 8, 12, 16, 24, 32, 48, 64, 84, 96, 128, 168, 252, 504];

fn parse_phys_cell_range(reader: &mut Reader<'_>) -> Option<PhysCellRange> {
    let (_extension, presence) = reader.sequence_preamble(false, 1)?;
    let start = u16::try_from(integer(reader, 0, 503)?).ok()?;
    let count = present(&presence, 0, || {
        let index = usize::from(enum_index(reader, 16)?);
        PHYS_CELL_RANGE_COUNTS.get(index).copied()
    })?
    .unwrap_or(1);
    if u32::from(start) + u32::from(count) > 504 {
        return None;
    }
    Some(PhysCellRange { start, count })
}

fn parse_neighbour_cell(reader: &mut Reader<'_>) -> Option<NeighbourCell> {
    let (extension, _presence) = reader.sequence_preamble(true, 0)?;
    let cell = NeighbourCell {
        physical_cell_id: u16::try_from(integer(reader, 0, 503)?).ok()?,
        q_offset_index: enum_index(reader, 31)?,
    };
    reader.skip_extension_additions(extension)?;
    Some(cell)
}

fn parse_sib4(reader: &mut Reader<'_>) -> Option<Sib4> {
    let (extension, presence) = reader.sequence_preamble(true, 3)?;
    let intra_neighbour_cells = present(&presence, 0, || {
        let count = reader.length(1, 16)?;
        let mut cells = Vec::new();
        for _ in 0..count {
            cells.push(parse_neighbour_cell(reader)?);
        }
        Some(cells)
    })?;
    let intra_excluded_cells = present(&presence, 1, || {
        let count = reader.length(1, 16)?;
        let mut cells = Vec::new();
        for _ in 0..count {
            cells.push(parse_phys_cell_range(reader)?);
        }
        Some(cells)
    })?;
    let csg_physical_cell_range = present(&presence, 2, || parse_phys_cell_range(reader))?;
    let extension_additions_present = reader.skip_extension_additions(extension)?;
    Some(Sib4 {
        intra_neighbour_cells,
        intra_excluded_cells,
        csg_physical_cell_range,
        extension_additions_present,
    })
}

fn parse_inter_frequency(reader: &mut Reader<'_>) -> Option<InterFrequency> {
    // Optional/DEFAULT preamble order: p-Max, SF, priority,
    // q-OffsetFreq (DEFAULT), neighbour list, excluded list.
    let (extension, presence) = reader.sequence_preamble(true, 6)?;
    let dl_carrier_frequency = u32::try_from(reader.bits(16)?).ok()?;
    let q_rx_lev_min = integer(reader, -70, -22)?;
    let p_max = present(&presence, 0, || integer(reader, -30, 33))?;
    let t_reselection = integer(reader, 0, 7)?;
    let t_reselection_sf = present(&presence, 1, || parse_speed_scale_factors(reader))?;
    let thresh_x_high = integer(reader, 0, 31)?;
    let thresh_x_low = integer(reader, 0, 31)?;
    let allowed_meas_bandwidth_index = enum_index(reader, 6)?;
    let presence_antenna_port1 = reader.boolean()?;
    let cell_reselection_priority = present(&presence, 2, || integer(reader, 0, 7))?;
    let neighbour_cell_config = u8::try_from(reader.bits(2)?).ok()?;
    let q_offset_frequency_index = present(&presence, 3, || enum_index(reader, 31))?;
    let neighbour_cells = present(&presence, 4, || {
        let count = reader.length(1, 16)?;
        let mut cells = Vec::new();
        for _ in 0..count {
            cells.push(parse_neighbour_cell(reader)?);
        }
        Some(cells)
    })?;
    let excluded_cells = present(&presence, 5, || {
        let count = reader.length(1, 16)?;
        let mut cells = Vec::new();
        for _ in 0..count {
            cells.push(parse_phys_cell_range(reader)?);
        }
        Some(cells)
    })?;
    reader.skip_extension_additions(extension)?;
    Some(InterFrequency {
        dl_carrier_frequency,
        q_rx_lev_min,
        p_max,
        t_reselection,
        t_reselection_sf,
        thresh_x_high,
        thresh_x_low,
        allowed_meas_bandwidth_index,
        presence_antenna_port1,
        cell_reselection_priority,
        neighbour_cell_config,
        q_offset_frequency_index,
        neighbour_cells,
        excluded_cells,
    })
}

fn parse_sib5(reader: &mut Reader<'_>) -> Option<Sib5> {
    let (extension, _presence) = reader.sequence_preamble(true, 0)?;
    let count = reader.length(1, 8)?;
    let mut inter_frequencies = Vec::new();
    for _ in 0..count {
        inter_frequencies.push(parse_inter_frequency(reader)?);
    }
    let extension_additions_present = reader.skip_extension_additions(extension)?;
    Some(Sib5 {
        inter_frequencies,
        extension_additions_present,
    })
}

fn parse_utra_carrier(reader: &mut Reader<'_>, fdd: bool) -> Option<UtraCarrier> {
    let (extension, presence) = reader.sequence_preamble(true, 1)?;
    let carrier_frequency = u16::try_from(integer(reader, 0, 16383)?).ok()?;
    let cell_reselection_priority = present(&presence, 0, || integer(reader, 0, 7))?;
    let thresh_x_high = integer(reader, 0, 31)?;
    let thresh_x_low = integer(reader, 0, 31)?;
    let q_rx_lev_min = integer(reader, -60, -13)?;
    let p_max_utra = integer(reader, -50, 33)?;
    let q_qual_min = if fdd {
        Some(integer(reader, -24, 0)?)
    } else {
        None
    };
    reader.skip_extension_additions(extension)?;
    Some(UtraCarrier {
        carrier_frequency,
        cell_reselection_priority,
        thresh_x_high,
        thresh_x_low,
        q_rx_lev_min,
        p_max_utra,
        q_qual_min,
    })
}

fn parse_sib6(reader: &mut Reader<'_>) -> Option<Sib6> {
    let (extension, presence) = reader.sequence_preamble(true, 3)?;
    let utra_fdd_carriers = present(&presence, 0, || {
        let count = reader.length(1, 16)?;
        let mut carriers = Vec::new();
        for _ in 0..count {
            carriers.push(parse_utra_carrier(reader, true)?);
        }
        Some(carriers)
    })?;
    let utra_tdd_carriers = present(&presence, 1, || {
        let count = reader.length(1, 16)?;
        let mut carriers = Vec::new();
        for _ in 0..count {
            carriers.push(parse_utra_carrier(reader, false)?);
        }
        Some(carriers)
    })?;
    let t_reselection = integer(reader, 0, 7)?;
    let t_reselection_sf = present(&presence, 2, || parse_speed_scale_factors(reader))?;
    let extension_additions_present = reader.skip_extension_additions(extension)?;
    Some(Sib6 {
        utra_fdd_carriers,
        utra_tdd_carriers,
        t_reselection,
        t_reselection_sf,
        extension_additions_present,
    })
}

fn parse_geran_group(reader: &mut Reader<'_>) -> Option<GeranFrequencyGroup> {
    let (extension, _presence) = reader.sequence_preamble(true, 0)?;
    let starting_arfcn = u16::try_from(integer(reader, 0, 1023)?).ok()?;
    let band_indicator_index = enum_index(reader, 2)?;
    let mut group = GeranFrequencyGroup {
        starting_arfcn,
        band_indicator_index,
        following_arfcns: GeranFollowingArfcns::Explicit,
        explicit_arfcns: None,
        arfcn_spacing: None,
        following_arfcn_count: None,
        arfcn_bitmap: None,
        cell_reselection_priority: None,
        ncc_permitted: 0,
        q_rx_lev_min: 0,
        p_max_geran: None,
        thresh_x_high: 0,
        thresh_x_low: 0,
    };
    match reader.index(3)? {
        0 => {
            let count = reader.length(0, 31)?;
            let mut arfcns = Vec::new();
            for _ in 0..count {
                arfcns.push(u16::try_from(integer(reader, 0, 1023)?).ok()?);
            }
            group.explicit_arfcns = Some(arfcns);
        }
        1 => {
            group.following_arfcns = GeranFollowingArfcns::EquallySpaced;
            group.arfcn_spacing = Some(integer(reader, 1, 8)?);
            group.following_arfcn_count = Some(integer(reader, 0, 31)?);
        }
        2 => {
            group.following_arfcns = GeranFollowingArfcns::VariableBitmap;
            group.arfcn_bitmap = Some(reader.octet_string(1, 16)?);
        }
        _ => return None,
    }

    let (_common_extension, common_presence) = reader.sequence_preamble(false, 2)?;
    group.cell_reselection_priority = present(&common_presence, 0, || integer(reader, 0, 7))?;
    group.ncc_permitted = u8::try_from(reader.bits(8)?).ok()?;
    group.q_rx_lev_min = integer(reader, 0, 45)?;
    group.p_max_geran = present(&common_presence, 1, || integer(reader, 0, 39))?;
    group.thresh_x_high = integer(reader, 0, 31)?;
    group.thresh_x_low = integer(reader, 0, 31)?;
    reader.skip_extension_additions(extension)?;
    Some(group)
}

fn parse_sib7(reader: &mut Reader<'_>) -> Option<Sib7> {
    let (extension, presence) = reader.sequence_preamble(true, 2)?;
    let t_reselection = integer(reader, 0, 7)?;
    let t_reselection_sf = present(&presence, 0, || parse_speed_scale_factors(reader))?;
    let frequency_groups = present(&presence, 1, || {
        let count = reader.length(1, 16)?;
        let mut groups = Vec::new();
        for _ in 0..count {
            groups.push(parse_geran_group(reader)?);
        }
        Some(groups)
    })?;
    let extension_additions_present = reader.skip_extension_additions(extension)?;
    Some(Sib7 {
        t_reselection,
        t_reselection_sf,
        frequency_groups,
        extension_additions_present,
    })
}

fn skip_cdma_system_time(reader: &mut Reader<'_>) -> Option<()> {
    reader.boolean()?; // synchronisation flag, not retained
    let bit_count = if reader.boolean()? { 49 } else { 39 };
    reader.skip_bit_string_fixed(bit_count)
}

fn skip_pre_registration_hrpd(reader: &mut Reader<'_>) -> Option<()> {
    let (_extension, presence) = reader.sequence_preamble(false, 2)?;
    reader.boolean()?;
    if presence[0] {
        integer(reader, 0, 255)?;
    }
    if presence[1] {
        let count = reader.length(1, 2)?;
        for _ in 0..count {
            integer(reader, 0, 255)?;
        }
    }
    Some(())
}

fn skip_csfb_registration(reader: &mut Reader<'_>) -> Option<()> {
    // 15 + 16 identity bits, seven BOOLEANs, then 7 + 12 + 3 + 3 bits.
    reader.skip_bits(15 + 16 + 7 + 7 + 12 + 3 + 3)
}

fn parse_cdma_reselection(reader: &mut Reader<'_>) -> Option<CdmaReselection> {
    let (_extension, sf_present) = reader.sequence_preamble(false, 1)?;
    let band_count = reader.length(1, 32)?;
    let mut band_classes = Vec::new();
    for _ in 0..band_count {
        let (band_extension, presence) = reader.sequence_preamble(true, 1)?;
        let (band_is_extension, band_index) = reader.extensible_index(32)?;
        if band_is_extension {
            return None;
        }
        let band_class_index = u8::try_from(band_index).ok()?;
        let cell_reselection_priority = present(&presence, 0, || integer(reader, 0, 7))?;
        let thresh_x_high = integer(reader, 0, 63)?;
        let thresh_x_low = integer(reader, 0, 63)?;
        reader.skip_extension_additions(band_extension)?;
        band_classes.push(CdmaBandClass {
            band_class_index,
            cell_reselection_priority,
            thresh_x_high,
            thresh_x_low,
        });
    }

    let band_cell_count = reader.length(1, 16)?;
    let mut neighbour_cells = Vec::new();
    for _ in 0..band_cell_count {
        let (band_is_extension, band_index) = reader.extensible_index(32)?;
        if band_is_extension {
            return None;
        }
        let frequency_count = reader.length(1, 16)?;
        let mut frequencies = Vec::new();
        for _ in 0..frequency_count {
            let arfcn = u16::try_from(integer(reader, 0, 2047)?).ok()?;
            let cell_count = reader.length(1, 16)?;
            let mut physical_cell_ids = Vec::new();
            for _ in 0..cell_count {
                physical_cell_ids.push(u16::try_from(integer(reader, 0, 511)?).ok()?);
            }
            frequencies.push(CdmaFrequencyCells {
                arfcn,
                physical_cell_ids,
            });
        }
        neighbour_cells.push(CdmaBandClassCells {
            band_class_index: u8::try_from(band_index).ok()?,
            frequencies,
        });
    }
    let t_reselection = integer(reader, 0, 7)?;
    let t_reselection_sf = present(&sf_present, 0, || parse_speed_scale_factors(reader))?;
    Some(CdmaReselection {
        band_classes,
        neighbour_cells,
        t_reselection,
        t_reselection_sf,
    })
}

fn parse_sib8(reader: &mut Reader<'_>) -> Option<Sib8> {
    // Root OPTIONAL order: systemTimeInfo, searchWindowSize,
    // parametersHRPD, parameters1XRTT.
    let (extension, presence) = reader.sequence_preamble(true, 4)?;
    if presence[0] {
        skip_cdma_system_time(reader)?;
    }
    let search_window_size = present(&presence, 1, || integer(reader, 0, 15))?;

    let hrpd_reselection = present(&presence, 2, || {
        let (_parameters_extension, reselection_present) = reader.sequence_preamble(false, 1)?;
        skip_pre_registration_hrpd(reader)?;
        present(&reselection_present, 0, || parse_cdma_reselection(reader)).map(|value| {
            value.unwrap_or(CdmaReselection {
                band_classes: Vec::new(),
                neighbour_cells: Vec::new(),
                t_reselection: 0,
                t_reselection_sf: None,
            })
        })
    })?
    .filter(|value| {
        !(value.band_classes.is_empty()
            && value.neighbour_cells.is_empty()
            && value.t_reselection == 0
            && value.t_reselection_sf.is_none())
    });

    let one_x_rtt_reselection = present(&presence, 3, || {
        let (_parameters_extension, parameter_presence) = reader.sequence_preamble(false, 3)?;
        if parameter_presence[0] {
            skip_csfb_registration(reader)?;
        }
        if parameter_presence[1] {
            reader.skip_bit_string_fixed(42)?;
        }
        present(&parameter_presence, 2, || parse_cdma_reselection(reader)).map(|value| {
            value.unwrap_or(CdmaReselection {
                band_classes: Vec::new(),
                neighbour_cells: Vec::new(),
                t_reselection: 0,
                t_reselection_sf: None,
            })
        })
    })?
    .filter(|value| {
        !(value.band_classes.is_empty()
            && value.neighbour_cells.is_empty()
            && value.t_reselection == 0
            && value.t_reselection_sf.is_none())
    });

    let extension_additions_present = reader.skip_extension_additions(extension)?;
    Some(Sib8 {
        search_window_size,
        hrpd_reselection,
        one_x_rtt_reselection,
        extension_additions_present,
    })
}

/// Parse one LTE BCCH-DL-SCH `SystemInformation` transport block.
///
/// A message containing root SIB9, SIB10 or SIB11 fails closed. Those bodies
/// are not skipped because root alternatives have no UPER length delimiter;
/// SIB10 and SIB11 also carry warning content outside this evidence model.
pub(crate) fn parse(bytes: &[u8]) -> Option<SystemInformation> {
    let mut reader = Reader::new(bytes);
    if reader.index(2)? != 0 || reader.index(2)? != 0 {
        return None;
    }
    // SystemInformation -> criticalExtensions CHOICE: only the r8 branch.
    if reader.boolean()? {
        return None;
    }
    let (_extension, non_critical_present) = reader.sequence_preamble(false, 1)?;
    let _non_critical_extension_present = non_critical_present[0];
    let count = reader.length(1, 32)?;
    let mut information = SystemInformation::default();
    for _ in 0..count {
        let (is_extension, index) = reader.extensible_index(10)?;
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
            4 => {
                if information.sib6.is_some() {
                    return None;
                }
                information.sib6 = Some(parse_sib6(&mut reader)?);
            }
            5 => {
                if information.sib7.is_some() {
                    return None;
                }
                information.sib7 = Some(parse_sib7(&mut reader)?);
            }
            6 => {
                if information.sib8.is_some() {
                    return None;
                }
                information.sib8 = Some(parse_sib8(&mut reader)?);
            }
            // SIB9, SIB10 and SIB11 are unsupported root bodies.
            _ => return None,
        }
    }
    // The optional v8a0 tail is not needed to identify the retained blocks;
    // stopping after the CHOICE list follows the existing SIB1 parser's
    // trailing-extension policy.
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
        writer.push(0, 1); // BCCH-DL-SCH c1
        writer.push(0, 1); // systemInformation
        writer.flag(false); // criticalExtensions: systemInformation-r8
        writer.flag(false); // no nonCriticalExtension
        writer.push(count - 1, 5);
        write(&mut writer);
        writer.bytes()
    }

    fn root_choice(writer: &mut Writer, index: u64) {
        writer.flag(false);
        writer.push(index, 4);
    }

    fn write_sib2(writer: &mut Writer) {
        writer.flag(false); // SIB2 extension absent
        writer.flag(false); // no ac-BarringInfo
        writer.flag(false); // no MBSFN list
        writer.flag(false); // RadioResourceConfigCommon extension absent
        writer.flag(false); // RACH extension absent
        writer.flag(false); // no preamble group A
        writer.push(5, 4); // numberOfRA-Preambles
        writer.push(1, 2); // power-ramping step
        writer.push(2, 4); // initial target power
        writer.push(3, 4); // preambleTransMax
        writer.push(4, 3); // RA response window
        writer.push(5, 3); // contention-resolution timer
        writer.integer(3, 1, 3); // maxHARQ-Msg3Tx
        writer.push(2, 2); // modificationPeriodCoeff
        writer.push(1, 2); // defaultPagingCycle = rf64
        writer.push(2, 3); // nB = T
        // PRACH, PDSCH, PUSCH, PUCCH, sounding RS release, uplink power, UL CP.
        writer.integer(0, 0, 10);
        writer.integer(0, 0, 6);
        writer.flag(false);
        writer.integer(0, 0, 4);
        writer.integer(0, 0, 7);
        writer.integer(0, -60, 7);
        writer.integer(0, 0, 2);
        writer.integer(1, 1, 2);
        writer.push(0, 1);
        writer.integer(0, 0, 7);
        writer.flag(false);
        writer.flag(false);
        writer.integer(0, 0, 5);
        writer.flag(false);
        writer.integer(0, 0, 3);
        writer.push(0, 2);
        writer.integer(0, 0, 7);
        writer.integer(0, 0, 3);
        writer.integer(0, 0, 11);
        writer.flag(false); // sounding RS release
        writer.integer(0, -126, 8);
        writer.push(0, 3);
        writer.integer(0, -127, 5);
        for _ in 0..5 {
            writer.push(0, 2);
        }
        writer.integer(0, -1, 3);
        writer.push(0, 1);
        // UE timers.
        writer.flag(false);
        for index in 0..6 {
            writer.push(index, 3);
        }
        // UL frequency info and remaining root fields.
        writer.flag(false);
        writer.flag(false);
        writer.integer(1, 1, 5);
        writer.push(6, 3);
    }

    fn write_sib3(writer: &mut Writer) {
        writer.flag(false); // root extension absent
        writer.flag(false); // no speed-state parameters
        writer.push(1, 4); // q-Hyst
        writer.flag(false); // no s-NonIntraSearch
        writer.integer(3, 0, 5);
        writer.integer(2, 0, 3);
        for _ in 0..4 {
            writer.flag(false);
        }
        writer.integer(-60, -70, 6);
        writer.flag(true);
        writer.push(1, 2);
        writer.integer(2, 0, 3);
    }

    fn write_neighbour(writer: &mut Writer, pci: u64, q_offset: u64) {
        writer.flag(false);
        writer.integer(i64::try_from(pci).unwrap(), 0, 9);
        writer.push(q_offset, 5);
    }

    fn write_sib4(writer: &mut Writer) {
        writer.flag(false);
        writer.flag(true); // neighbour list
        writer.flag(false); // no excluded list
        writer.flag(false); // no CSG range
        writer.push(0, 4); // one cell
        write_neighbour(writer, 179, 15);
    }

    fn write_sib5(writer: &mut Writer) {
        writer.flag(false);
        writer.push(0, 3); // one frequency
        writer.flag(false); // entry extension absent
        for _ in 0..6 {
            writer.flag(false);
        }
        writer.push(5230, 16);
        writer.integer(-60, -70, 6);
        writer.integer(2, 0, 3);
        writer.integer(10, 0, 5);
        writer.integer(5, 0, 5);
        writer.push(4, 3);
        writer.flag(true);
        writer.push(2, 2);
    }

    fn write_sib6(writer: &mut Writer) {
        writer.flag(false);
        writer.flag(true); // UTRA FDD
        writer.flag(false); // no UTRA TDD
        writer.flag(false); // no speed factors
        writer.push(0, 4); // one carrier
        writer.flag(false); // carrier extension absent
        writer.flag(true); // priority present
        writer.integer(10562, 0, 14);
        writer.integer(4, 0, 3);
        writer.integer(10, 0, 5);
        writer.integer(5, 0, 5);
        writer.integer(-40, -60, 6);
        writer.integer(23, -50, 7);
        writer.integer(-10, -24, 5);
        writer.integer(3, 0, 3);
    }

    fn write_sib7(writer: &mut Writer) {
        writer.flag(false);
        writer.flag(false); // no speed factors
        writer.flag(true); // frequency groups
        writer.integer(4, 0, 3);
        writer.push(0, 4); // one group
        writer.flag(false); // group extension absent
        writer.integer(100, 0, 10);
        writer.push(1, 1); // pcs1900
        writer.push(0, 2); // explicit following ARFCNs
        writer.push(2, 5); // two following values
        writer.integer(101, 0, 10);
        writer.integer(102, 0, 10);
        writer.flag(false); // no priority
        writer.flag(false); // no p-MaxGERAN
        writer.push(0xa5, 8);
        writer.integer(10, 0, 6);
        writer.integer(9, 0, 5);
        writer.integer(4, 0, 5);
    }

    fn write_cdma_reselection(writer: &mut Writer, band_index: u64, pn: u64, t_reselection: i64) {
        writer.flag(false); // no speed factors
        writer.push(0, 5); // one band class
        writer.flag(false); // band entry extension absent
        writer.flag(true); // priority present
        writer.flag(false); // root band-class enumeration
        writer.push(band_index, 5);
        writer.integer(3, 0, 3);
        writer.integer(20, 0, 6);
        writer.integer(10, 0, 6);
        writer.push(0, 4); // one band-class neighbour entry
        writer.flag(false);
        writer.push(band_index, 5);
        writer.push(0, 4); // one frequency
        writer.integer(100, 0, 11);
        writer.push(0, 4); // one PN offset
        writer.integer(i64::try_from(pn).unwrap(), 0, 9);
        writer.integer(t_reselection, 0, 3);
    }

    fn write_sib8(writer: &mut Writer) {
        writer.flag(false); // root extension absent
        writer.flag(false); // no system time
        writer.flag(true); // search window
        writer.flag(true); // HRPD
        writer.flag(true); // 1xRTT
        writer.integer(5, 0, 4);
        writer.flag(true); // HRPD reselection present
        writer.flag(false); // PreRegistrationInfo: no zone ID
        writer.flag(false); // no secondary zone list
        writer.flag(false); // pre-registration not allowed
        write_cdma_reselection(writer, 0, 42, 2);
        writer.flag(false); // no CSFB registration
        writer.flag(false); // no long-code state
        writer.flag(true); // 1xRTT reselection present
        write_cdma_reselection(writer, 1, 43, 3);
    }

    #[test]
    fn parses_sib2_pcch_without_retaining_unmodelled_pcch_identity_data() {
        let bytes = message(1, |writer| {
            root_choice(writer, 0);
            write_sib2(writer);
        });
        let parsed = parse(&bytes).unwrap();
        let sib2 = parsed.sib2.as_ref().unwrap();
        assert_eq!(sib2.pcch_config.default_paging_cycle_frames, 64);
        assert_eq!(sib2.pcch_config.n_b_index, 2);
        assert_eq!(sib2.modification_period_coeff_index, 2);
        assert_eq!(sib2.rach_config.number_of_ra_preambles_index, 5);
        assert_eq!(parsed.retained_sib_types(), vec!["sibType2"]);
    }

    #[test]
    fn parses_sib3_through_sib8_in_one_message() {
        let bytes = message(6, |writer| {
            root_choice(writer, 1);
            write_sib3(writer);
            root_choice(writer, 2);
            write_sib4(writer);
            root_choice(writer, 3);
            write_sib5(writer);
            root_choice(writer, 4);
            write_sib6(writer);
            root_choice(writer, 5);
            write_sib7(writer);
            root_choice(writer, 6);
            write_sib8(writer);
        });
        let parsed = parse(&bytes).unwrap();
        assert_eq!(parsed.sib3.as_ref().unwrap().serving_priority, 2);
        assert_eq!(
            parsed
                .sib4
                .as_ref()
                .unwrap()
                .intra_neighbour_cells
                .as_ref()
                .unwrap()[0]
                .physical_cell_id,
            179
        );
        assert_eq!(
            parsed.sib5.as_ref().unwrap().inter_frequencies[0].dl_carrier_frequency,
            5230
        );
        assert_eq!(
            parsed
                .sib6
                .as_ref()
                .unwrap()
                .utra_fdd_carriers
                .as_ref()
                .unwrap()[0]
                .carrier_frequency,
            10562
        );
        assert_eq!(
            parsed
                .sib7
                .as_ref()
                .unwrap()
                .frequency_groups
                .as_ref()
                .unwrap()[0]
                .explicit_arfcns
                .as_ref()
                .unwrap(),
            &[101, 102]
        );
        assert_eq!(
            parsed
                .sib8
                .as_ref()
                .unwrap()
                .hrpd_reselection
                .as_ref()
                .unwrap()
                .neighbour_cells[0]
                .frequencies[0]
                .physical_cell_ids,
            vec![42]
        );
        assert_eq!(
            parsed.retained_sib_types(),
            vec![
                "sibType3", "sibType4", "sibType5", "sibType6", "sibType7", "sibType8"
            ]
        );
        let serialized = serde_json::to_string(&parsed).unwrap();
        assert!(!serialized.contains("system_time"));
        assert!(!serialized.contains("long_code"));
    }

    #[test]
    fn extension_sib_is_skipped_without_pre_alignment_and_root_warning_sib_aborts() {
        let bytes = message(2, |writer| {
            writer.flag(true); // extension CHOICE
            writer.flag(false); // normally-small short form
            writer.push(0, 6); // extension index
            writer.flag(false); // short open-type length
            writer.push(2, 7); // two octets follow immediately
            writer.push(0xab, 8);
            writer.push(0xcd, 8);
            root_choice(writer, 1);
            write_sib3(writer);
        });
        let parsed = parse(&bytes).unwrap();
        assert_eq!(parsed.retained_sib_types(), vec!["sibType3"]);

        let warning = message(1, |writer| {
            root_choice(writer, 8); // SIB10
        });
        assert!(parse(&warning).is_none());
    }

    #[test]
    fn rejects_truncated_and_duplicate_sibs() {
        let mut bytes = message(1, |writer| {
            root_choice(writer, 0);
            write_sib2(writer);
        });
        bytes.truncate(3);
        assert!(parse(&bytes).is_none());

        let duplicate = message(2, |writer| {
            root_choice(writer, 1);
            write_sib3(writer);
            root_choice(writer, 1);
            write_sib3(writer);
        });
        assert!(parse(&duplicate).is_none());
    }
}
