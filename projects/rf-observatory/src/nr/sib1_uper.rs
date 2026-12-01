//! NR `SystemInformationBlockType1` (`SIB1`) unaligned PER (UPER) parsing.
//!
//! The input is one `BCCH-DL-SCH-Message` as defined by
//! [TS 38.331] v17.1.0 (ETSI TS 138 331 V17.1.0) whose nested choices
//! select `systemInformationBlockType1`, carrying an `SIB1` sequence.
//! Only the fields needed to identify the cell are decoded:
//! `q-RxLevMin` from `cellSelectionInfo`, and the first entry of
//! `plmn-IdentityInfoList` in the mandatory `cellAccessRelatedInfo`.
//! Later `PLMN-IdentityInfo` entries and every field after
//! `cellReservedForOperatorUse` of that first entry are left unparsed.
//!
//! The ASN.1 shapes below were verified against the v17.1.0 text:
//!
//! * `BCCH-DL-SCH-MessageType` is a two-way `CHOICE` (`c1`,
//!   `messageClassExtension`) and the nested `c1` choice has
//!   `systemInformation` (index 0) before
//!   `systemInformationBlockType1` (index 1). Neither choice has an
//!   extension marker, so each is one bit.
//! * `SIB1` is a non-extensible `SEQUENCE` (it ends with
//!   `nonCriticalExtension SIB1-v1610-IEs OPTIONAL`, with no `...`),
//!   so its preamble is only the optional-field bitmap. In root
//!   order the eleven optional fields are `cellSelectionInfo`,
//!   `connEstFailureControl`, `si-SchedulingInfo`,
//!   `servingCellConfigCommon`, `ims-EmergencySupport`,
//!   `eCallOverIMS-Support`, `ue-TimersAndConstants`,
//!   `uac-BarringInfo`, `useFullResumeID`,
//!   `lateNonCriticalExtension`, and `nonCriticalExtension`;
//!   `cellAccessRelatedInfo` is the only mandatory field. Because
//!   [`Sib1::q_rx_lev_min`] is not optional, an absent
//!   `cellSelectionInfo` is rejected.
//! * `cellSelectionInfo` is an inline non-extensible `SEQUENCE`
//!   whose mandatory first field is `q-RxLevMin` (`Q-RxLevMin ::=
//!   INTEGER (-70..-22)`), followed by the optional
//!   `q-RxLevMinOffset INTEGER (1..8)`, `q-RxLevMinSUL Q-RxLevMin`,
//!   `q-QualMin` (`INTEGER (-43..-12)`), and `q-QualMinOffset
//!   INTEGER (1..8)`. Present trailing optionals are validated and
//!   skipped so that `cellAccessRelatedInfo` starts at the right bit.
//! * `CellAccessRelatedInfo` is extensible (`..., [[...]], [[...]]`)
//!   with one root optional (`cellReservedForOtherUse`), so its
//!   preamble is an extension bit plus one optional bit, in that
//!   order. Its mandatory first field is `plmn-IdentityInfoList`.
//! * `PLMN-IdentityInfoList` is
//!   `SEQUENCE (SIZE (1..maxPLMN)) OF PLMN-IdentityInfo` with
//!   `maxPLMN ::= 12`. `PLMN-IdentityInfo` is extensible, with root
//!   optionals `trackingAreaCode` and `ranac`, and root fields in
//!   the order `plmn-IdentityList`, `trackingAreaCode`, `ranac`,
//!   `cellIdentity`, `cellReservedForOperatorUse`. Extension
//!   additions (for example `iab-Support-r16`) follow the root
//!   fields, after the last field decoded here, so a set extension
//!   bit does not affect this walk.
//! * `PLMN-Identity` is a non-extensible `SEQUENCE` with optional
//!   `mcc` (`SEQUENCE (SIZE (3)) OF MCC-MNC-Digit`; the fixed size
//!   carries no length determinant) and mandatory `mnc`
//!   (`SEQUENCE (SIZE (2..3)) OF MCC-MNC-Digit`), where
//!   `MCC-MNC-Digit ::= INTEGER (0..9)`.
//! * `trackingAreaCode` is `TrackingAreaCode ::= BIT STRING (SIZE
//!   (24))`, `ranac` is `RAN-AreaCode ::= INTEGER (0..255)`,
//!   `cellIdentity` is `CellIdentity ::= BIT STRING (SIZE (36))`,
//!   and `cellReservedForOperatorUse` is
//!   `ENUMERATED {reserved, notReserved}`.
//!
//! [TS 38.331]: https://www.etsi.org/deliver/etsi_ts/138300_138399/138331/17.01.00_60/ts_138331v170100p.pdf

use serde::Serialize;

/// Decoded NR `SIB1` cell-identification fields.
///
/// The values come from the first `PLMN-IdentityInfo` entry.
/// `q_rx_lev_min` carries the ASN.1 `Q-RxLevMin` integer directly;
/// the physical minimum RSRP level is twice that value in dBm.
/// `cell_reserved_for_operator_use` is `true` for the `reserved`
/// enumeration value.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Sib1 {
    pub(crate) plmns: Vec<Plmn>,
    pub(crate) tracking_area_code: Option<u32>,
    pub(crate) ranac: Option<u16>,
    pub(crate) cell_identity: u64,
    pub(crate) cell_reserved_for_operator_use: bool,
    pub(crate) q_rx_lev_min: i16,
    /// Scheduling tail, present only when system-information decoding was
    /// requested and its fail-soft second walk reached `si-SchedulingInfo`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) si_scheduling: Option<SiSchedulingInfo>,
    /// Initial downlink configuration from the same optional tail walk.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) downlink_config_common: Option<DownlinkConfigCommon>,
}

/// One `PLMN-Identity` of the inner `plmn-IdentityList`.
///
/// `mcc` is kept as encoded: when it is `None`, the specification
/// defines the effective value as the MCC of the immediately
/// preceding `PLMN-Identity`, which the caller can resolve.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Plmn {
    pub(crate) mcc: Option<[u8; 3]>,
    pub(crate) mnc: Vec<u8>,
}

/// One SIB type scheduled in an SI message.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct SibTypeInfo {
    pub(crate) sib_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) value_tag: Option<u8>,
    pub(crate) area_scope: bool,
}

/// One entry from SIB1 `schedulingInfoList`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct SchedulingInfo {
    pub(crate) broadcasting: bool,
    pub(crate) periodicity_frames: u16,
    pub(crate) sib_types: Vec<SibTypeInfo>,
}

/// Retained SIB1 `si-SchedulingInfo` fields.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct SiSchedulingInfo {
    pub(crate) window_length_slots: u32,
    pub(crate) entries: Vec<SchedulingInfo>,
    pub(crate) system_information_area_id_present: bool,
    pub(crate) extension_additions_present: usize,
}

/// One SCS-specific carrier in `FrequencyInfoDL-SIB`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct ScsSpecificCarrier {
    pub(crate) offset_to_carrier: u32,
    pub(crate) subcarrier_spacing_index: u8,
    /// 15/30 kHz values used by this receiver; other ASN.1 spacings are
    /// retained only by index above.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) subcarrier_spacing_hz: Option<u32>,
    pub(crate) carrier_bandwidth_rb: u16,
}

/// One generic NR CORESET in the initial downlink BWP.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct ControlResourceSet {
    pub(crate) id: u8,
    pub(crate) frequency_domain_resources: Vec<u8>,
    pub(crate) duration_symbols: u8,
    pub(crate) interleaved: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reg_bundle_size: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) interleaver_size: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) shift_index: Option<u16>,
    pub(crate) precoder_granularity_index: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) dmrs_scrambling_id: Option<u32>,
    pub(crate) extension_additions_present: usize,
}

/// One generic NR search space in the initial downlink BWP.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct SearchSpace {
    pub(crate) id: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) control_resource_set_id: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) monitoring_periodicity_slots: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) monitoring_offset_slots: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) duration_slots: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) monitoring_symbols_within_slot: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) candidate_counts: Option<[u8; 5]>,
    pub(crate) common: bool,
}

/// Retained `PDCCH-ConfigCommon` fields.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct PdcchConfigCommon {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) control_resource_set_zero: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) common_control_resource_set: Option<ControlResourceSet>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) search_space_zero: Option<u8>,
    pub(crate) common_search_spaces: Vec<SearchSpace>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) search_space_sib1: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) search_space_other_system_information: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) paging_search_space: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ra_search_space: Option<u8>,
    pub(crate) extension_additions_present: usize,
}

/// One configured PDSCH time-domain allocation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct PdschTimeDomainAllocation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) k0: Option<i64>,
    pub(crate) mapping_type_index: u8,
    pub(crate) start_symbol_and_length: i64,
}

/// Retained initial downlink BWP fields.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct InitialDownlinkBwp {
    pub(crate) location_and_bandwidth: u32,
    pub(crate) subcarrier_spacing_index: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) subcarrier_spacing_hz: Option<u32>,
    pub(crate) cyclic_prefix_extended: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pdcch_config_common: Option<PdcchConfigCommon>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pdsch_time_domain_allocations: Option<Vec<PdschTimeDomainAllocation>>,
}

/// Retained NR PCCH configuration. Monitoring-occasion values are not
/// retained because the Type0 search does not use them as identity evidence.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct PcchConfig {
    pub(crate) default_paging_cycle_frames: u16,
    pub(crate) frame_offset_choice_index: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) frame_offset: Option<u16>,
    pub(crate) ns: u8,
    pub(crate) first_monitoring_occasions_present: bool,
}

/// Retained `DownlinkConfigCommonSIB` fields.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct DownlinkConfigCommon {
    pub(crate) frequency_bands: Vec<u16>,
    pub(crate) offset_to_point_a: u32,
    pub(crate) carriers: Vec<ScsSpecificCarrier>,
    pub(crate) initial_downlink_bwp: InitialDownlinkBwp,
    pub(crate) modification_period_coeff_index: u8,
    pub(crate) pcch_config: PcchConfig,
}

/// Result of the fail-soft SIB1 tail walk.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Sib1Tail {
    pub(crate) si_scheduling: Option<SiSchedulingInfo>,
    pub(crate) downlink_config_common: Option<DownlinkConfigCommon>,
}

/// Most-significant-bit-first cursor over a UPER octet string.
pub(crate) struct Reader<'a> {
    bytes: &'a [u8],
    bit: usize,
}

impl Reader<'_> {
    pub(crate) fn new(bytes: &[u8]) -> Reader<'_> {
        Reader { bytes, bit: 0 }
    }

    /// Read `width` bits as an unsigned value; `None` on truncation.
    pub(crate) fn bits(&mut self, width: u32) -> Option<u64> {
        if width == 0 {
            return Some(0);
        }
        if width > 64 {
            return None;
        }
        let end = self.bit.checked_add(usize::try_from(width).ok()?)?;
        if end > self.bytes.len().checked_mul(8)? {
            return None;
        }
        let mut value: u64 = 0;
        for position in self.bit..end {
            let byte = self.bytes[position / 8];
            let shift = 7 - (position % 8);
            value = (value << 1) | u64::from((byte >> shift) & 1);
        }
        self.bit = end;
        Some(value)
    }

    pub(crate) fn boolean(&mut self) -> Option<bool> {
        Some(self.bits(1)? == 1)
    }

    /// Read a constrained whole number in `low..=high` per X.691.
    pub(crate) fn constrained(&mut self, low: i64, high: i64) -> Option<i64> {
        let range = u64::try_from(high.checked_sub(low)?.checked_add(1)?).ok()?;
        if range == 0 {
            return None;
        }
        let offset = self.bits(width_for(range))?;
        if offset >= range {
            return None;
        }
        low.checked_add(i64::try_from(offset).ok()?)
    }

    /// Validate and skip one constrained whole number.
    fn skip_constrained(&mut self, low: i64, high: i64) -> Option<()> {
        self.constrained(low, high).map(|_| ())
    }

    /// Read an enumeration or choice index over `count` values.
    pub(crate) fn index(&mut self, count: usize) -> Option<usize> {
        if count == 0 {
            return None;
        }
        let value = self.bits(width_for(u64::try_from(count).ok()?))?;
        let value = usize::try_from(value).ok()?;
        if value >= count {
            return None;
        }
        Some(value)
    }

    /// Read a `SIZE(low..=high)` length determinant.
    pub(crate) fn length(&mut self, low: usize, high: usize) -> Option<usize> {
        let value = self.constrained(i64::try_from(low).ok()?, i64::try_from(high).ok()?)?;
        usize::try_from(value).ok()
    }

    /// Read one `INTEGER (0..9)` MCC/MNC digit.
    fn digit(&mut self) -> Option<u8> {
        let value = self.constrained(0, 9)?;
        u8::try_from(value).ok()
    }

    pub(crate) fn skip_bits(&mut self, count: usize) -> Option<()> {
        let end = self.bit.checked_add(count)?;
        if end > self.bytes.len().checked_mul(8)? {
            return None;
        }
        self.bit = end;
        Some(())
    }

    /// Short-form normally-small whole number; values at least 64 are rejected.
    fn normally_small(&mut self) -> Option<u64> {
        if self.boolean()? { None } else { self.bits(6) }
    }

    fn normally_small_length(&mut self) -> Option<usize> {
        if self.boolean()? {
            self.general_length()
        } else {
            usize::try_from(self.bits(6)? + 1).ok()
        }
    }

    pub(crate) fn general_length(&mut self) -> Option<usize> {
        if !self.boolean()? {
            usize::try_from(self.bits(7)?).ok()
        } else if !self.boolean()? {
            usize::try_from(self.bits(14)?).ok()
        } else {
            None
        }
    }

    /// Skip an open type. Its complete-encoding octets follow the length
    /// determinant immediately in unaligned PER.
    pub(crate) fn skip_open_type(&mut self) -> Option<usize> {
        let length = self.general_length()?;
        self.skip_bits(length.checked_mul(8)?)?;
        Some(length)
    }

    pub(crate) fn sequence_preamble(
        &mut self,
        extensible: bool,
        optional_count: usize,
    ) -> Option<(bool, Vec<bool>)> {
        let extension_present = if extensible { self.boolean()? } else { false };
        let mut presence = Vec::new();
        for _ in 0..optional_count {
            presence.push(self.boolean()?);
        }
        Some((extension_present, presence))
    }

    pub(crate) fn extension_additions(&mut self, extension_present: bool) -> Option<Vec<bool>> {
        if !extension_present {
            return Some(Vec::new());
        }
        let count = self.normally_small_length()?;
        let mut additions = Vec::new();
        for _ in 0..count {
            additions.push(self.boolean()?);
        }
        Some(additions)
    }

    pub(crate) fn skip_extension_additions(&mut self, extension_present: bool) -> Option<usize> {
        let additions = self.extension_additions(extension_present)?;
        let mut present = 0_usize;
        for is_present in additions {
            if is_present {
                self.skip_open_type()?;
                present += 1;
            }
        }
        Some(present)
    }

    pub(crate) fn extensible_index(&mut self, root_count: usize) -> Option<(bool, u64)> {
        if self.boolean()? {
            self.normally_small().map(|index| (true, index))
        } else {
            self.index(root_count).map(|index| (false, index as u64))
        }
    }

    pub(crate) fn bit_string_fixed(&mut self, bit_count: usize) -> Option<Vec<u8>> {
        let mut bytes = vec![0_u8; bit_count.div_ceil(8)];
        for bit in 0..bit_count {
            if self.boolean()? {
                bytes[bit / 8] |= 1 << (7 - bit % 8);
            }
        }
        Some(bytes)
    }

    pub(crate) fn skip_bit_string_fixed(&mut self, bit_count: usize) -> Option<()> {
        self.skip_bits(bit_count)
    }
}

/// Number of bits a constrained whole number over `range` values needs.
fn width_for(range: u64) -> u32 {
    if range <= 1 {
        0
    } else {
        64 - (range - 1).leading_zeros()
    }
}

/// Read `cellSelectionInfo`, returning `q-RxLevMin`.
///
/// The remaining present root fields are validated and skipped so
/// the caller resumes exactly at `cellAccessRelatedInfo`.
fn read_q_rx_lev_min(reader: &mut Reader<'_>) -> Option<i16> {
    // Optional bitmap: q-RxLevMinOffset, q-RxLevMinSUL, q-QualMin,
    // q-QualMinOffset. The type has no extension marker.
    let has_offset = reader.boolean()?;
    let has_sul = reader.boolean()?;
    let has_qual_min = reader.boolean()?;
    let has_qual_min_offset = reader.boolean()?;
    let q_rx_lev_min = i16::try_from(reader.constrained(-70, -22)?).ok()?;
    if has_offset {
        reader.skip_constrained(1, 8)?;
    }
    if has_sul {
        reader.skip_constrained(-70, -22)?;
    }
    if has_qual_min {
        reader.skip_constrained(-43, -12)?;
    }
    if has_qual_min_offset {
        reader.skip_constrained(1, 8)?;
    }
    Some(q_rx_lev_min)
}

/// Read the inner `plmn-IdentityList` of one `PLMN-IdentityInfo`.
fn read_plmns(reader: &mut Reader<'_>) -> Option<Vec<Plmn>> {
    let count = reader.length(1, 12)?;
    let mut plmns: Vec<Plmn> = Vec::new();
    for _ in 0..count {
        // PLMN-Identity preamble: mcc present. It has no extension
        // marker, and MCC SIZE (3) carries no length determinant.
        let mcc = if reader.boolean()? {
            Some([reader.digit()?, reader.digit()?, reader.digit()?])
        } else {
            None
        };
        let mnc_len = reader.length(2, 3)?;
        let mut mnc: Vec<u8> = Vec::new();
        for _ in 0..mnc_len {
            mnc.push(reader.digit()?);
        }
        plmns.push(Plmn { mcc, mnc });
    }
    Some(plmns)
}

/// Parse one NR `BCCH-DL-SCH-Message` carrying `SIB1`.
///
/// Returns `None` for any other message choice, for an absent
/// `cellSelectionInfo` (which leaves `q-RxLevMin` undefined), for
/// truncated input, and for values outside their ASN.1 constraints.
/// Only the first `PLMN-IdentityInfo` entry is decoded; input after
/// its `cellReservedForOperatorUse` field is not examined.
pub(crate) fn parse(bytes: &[u8]) -> Option<Sib1> {
    let mut reader = Reader::new(bytes);
    // BCCH-DL-SCH-MessageType {c1, messageClassExtension}, then
    // c1 {systemInformation, systemInformationBlockType1}.
    if reader.index(2)? != 0 || reader.index(2)? != 1 {
        return None;
    }
    // SIB1 optional bitmap, eleven bits in root order with no
    // extension bit. Only cellSelectionInfo is needed here; the
    // remaining optionals follow cellAccessRelatedInfo.
    let has_cell_selection = reader.boolean()?;
    for _ in 0..10 {
        reader.boolean()?;
    }
    if !has_cell_selection {
        return None;
    }
    let q_rx_lev_min = read_q_rx_lev_min(&mut reader)?;
    // CellAccessRelatedInfo preamble: extension bit, then the
    // cellReservedForOtherUse optional bit. Both the extension
    // additions and that field follow plmn-IdentityInfoList.
    reader.boolean()?;
    reader.boolean()?;
    // Outer PLMN-IdentityInfoList SIZE (1..12); only the first
    // entry supplies the returned single-entry fields.
    if reader.length(1, 12)? == 0 {
        return None;
    }
    // PLMN-IdentityInfo preamble: extension bit, then the
    // trackingAreaCode and ranac optional bits.
    reader.boolean()?;
    let has_tracking_area_code = reader.boolean()?;
    let has_ranac = reader.boolean()?;
    let plmns = read_plmns(&mut reader)?;
    let tracking_area_code = if has_tracking_area_code {
        Some(u32::try_from(reader.bits(24)?).ok()?)
    } else {
        None
    };
    let ranac = if has_ranac {
        Some(u16::try_from(reader.constrained(0, 255)?).ok()?)
    } else {
        None
    };
    let cell_identity = reader.bits(36)?;
    // ENUMERATED {reserved, notReserved}.
    let cell_reserved_for_operator_use = reader.index(2)? == 0;
    Some(Sib1 {
        plmns,
        tracking_area_code,
        ranac,
        cell_identity,
        cell_reserved_for_operator_use,
        q_rx_lev_min,
        si_scheduling: None,
        downlink_config_common: None,
    })
}

fn tail_present<T>(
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

fn tail_enum_index(reader: &mut Reader<'_>, count: usize) -> Option<u8> {
    u8::try_from(reader.index(count)?).ok()
}

fn tail_integer(reader: &mut Reader<'_>, low: i64, high: i64) -> Option<i64> {
    reader.constrained(low, high)
}

fn subcarrier_spacing_hz(index: u8) -> Option<u32> {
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

fn skip_cell_access_related_info(reader: &mut Reader<'_>) -> Option<()> {
    let (extension, presence) = reader.sequence_preamble(true, 1)?;
    let count = reader.length(1, 12)?;
    for _ in 0..count {
        let (info_extension, info_presence) = reader.sequence_preamble(true, 2)?;
        read_plmns(reader)?;
        if info_presence[0] {
            reader.skip_bits(24)?;
        }
        if info_presence[1] {
            reader.constrained(0, 255)?;
        }
        reader.bits(36)?;
        reader.index(2)?;
        reader.skip_extension_additions(info_extension)?;
    }
    let _cell_reserved_for_other_use = presence[0]; // ENUMERATED {true}: 0 bits
    reader.skip_extension_additions(extension)?;
    Some(())
}

fn skip_conn_est_failure_control(reader: &mut Reader<'_>) -> Option<()> {
    let (_extension, presence) = reader.sequence_preamble(false, 1)?;
    reader.index(4)?;
    reader.index(8)?;
    if presence[0] {
        reader.constrained(0, 15)?;
    }
    Some(())
}

fn skip_rach_config_generic(reader: &mut Reader<'_>) -> Option<()> {
    let (extension, _presence) = reader.sequence_preamble(true, 0)?;
    reader.constrained(0, 255)?;
    reader.index(4)?;
    reader.constrained(0, 274)?;
    reader.constrained(0, 15)?;
    reader.constrained(-202, -60)?;
    reader.index(11)?;
    reader.index(4)?;
    reader.index(8)?;
    reader.skip_extension_additions(extension)?;
    Some(())
}

fn skip_si_request_config(reader: &mut Reader<'_>) -> Option<()> {
    let (_extension, presence) = reader.sequence_preamble(false, 2)?;
    if presence[0] {
        skip_rach_config_generic(reader)?;
        reader.index(8)?;
    }
    if presence[1] {
        reader.index(8)?;
    }
    let count = reader.length(1, 32)?;
    for _ in 0..count {
        let (_resource_extension, resource_presence) = reader.sequence_preamble(false, 2)?;
        reader.constrained(0, 63)?;
        if resource_presence[0] {
            reader.constrained(0, 15)?;
        }
        if resource_presence[1] {
            reader.constrained(0, 15)?;
        }
    }
    Some(())
}

fn parse_si_scheduling(reader: &mut Reader<'_>) -> Option<SiSchedulingInfo> {
    let (extension, presence) = reader.sequence_preamble(true, 3)?;
    let count = reader.length(1, 32)?;
    let mut entries = Vec::new();
    for _ in 0..count {
        let broadcasting = reader.index(2)? == 0;
        let periodicity_frames = [8, 16, 32, 64, 128, 256, 512][reader.index(7)?];
        let type_count = reader.length(1, 32)?;
        let mut sib_types = Vec::new();
        for _ in 0..type_count {
            let (_type_extension, type_presence) = reader.sequence_preamble(false, 2)?;
            let (is_extension, type_index) = reader.extensible_index(16)?;
            let sib_type = if is_extension {
                format!("extension:{type_index}")
            } else {
                [
                    "sibType2",
                    "sibType3",
                    "sibType4",
                    "sibType5",
                    "sibType6",
                    "sibType7",
                    "sibType8",
                    "sibType9",
                    "sibType10",
                    "sibType11",
                    "sibType12",
                    "sibType13",
                    "sibType14",
                    "spare3",
                    "spare2",
                    "spare1",
                ][usize::try_from(type_index).ok()?]
                .to_owned()
            };
            let value_tag = tail_present(&type_presence, 0, || {
                u8::try_from(reader.constrained(0, 31)?).ok()
            })?;
            sib_types.push(SibTypeInfo {
                sib_type,
                value_tag,
                area_scope: type_presence[1],
            });
        }
        entries.push(SchedulingInfo {
            broadcasting,
            periodicity_frames,
            sib_types,
        });
    }
    let window_length_slots =
        [5, 10, 20, 40, 80, 160, 320, 640, 1280, 2560, 5120][reader.index(11)?];
    if presence[0] {
        skip_si_request_config(reader)?;
    }
    if presence[1] {
        skip_si_request_config(reader)?;
    }
    if presence[2] {
        reader.skip_bit_string_fixed(24)?;
    }
    let extension_additions_present = reader.skip_extension_additions(extension)?;
    Some(SiSchedulingInfo {
        window_length_slots,
        entries,
        system_information_area_id_present: presence[2],
        extension_additions_present,
    })
}

pub(crate) fn parse_frequency_bands(reader: &mut Reader<'_>) -> Option<Vec<u16>> {
    let count = reader.length(1, 8)?;
    let mut bands = Vec::new();
    for _ in 0..count {
        let (_extension, presence) = reader.sequence_preamble(false, 2)?;
        if presence[0] {
            bands.push(u16::try_from(reader.constrained(1, 1024)?).ok()?);
        }
        if presence[1] {
            let values = reader.length(1, 8)?;
            for _ in 0..values {
                let (_value_extension, value_presence) = reader.sequence_preamble(false, 1)?;
                if value_presence[0] {
                    reader.constrained(-30, 33)?;
                }
                reader.constrained(0, 7)?;
            }
        }
    }
    Some(bands)
}

fn parse_control_resource_set(reader: &mut Reader<'_>) -> Option<ControlResourceSet> {
    let (extension, presence) = reader.sequence_preamble(true, 4)?;
    let id = tail_enum_index(reader, 12)?;
    // ControlResourceSetId uses constrained INTEGER values, not an index
    // into a separate enumeration; the numeric value is the ID.
    let frequency_domain_resources = reader.bit_string_fixed(45)?;
    let duration_symbols = u8::try_from(reader.constrained(1, 3)?).ok()?;
    let interleaved = reader.index(2)? == 0;
    let (mut reg_bundle_size, mut interleaver_size, mut shift_index) = (None, None, None);
    if interleaved {
        let (_mapping_extension, mapping_presence) = reader.sequence_preamble(false, 1)?;
        reg_bundle_size = Some([2, 3, 6][usize::from(tail_enum_index(reader, 3)?)]);
        interleaver_size = Some([2, 3, 6][usize::from(tail_enum_index(reader, 3)?)]);
        shift_index = tail_present(&mapping_presence, 0, || {
            u16::try_from(reader.constrained(0, 274)?).ok()
        })?;
    }
    let precoder_granularity_index = tail_enum_index(reader, 2)?;
    if presence[0] {
        let count = reader.length(1, 64)?;
        for _ in 0..count {
            reader.constrained(0, 127)?;
        }
    }
    if presence[1] {
        let count = reader.length(1, 64)?;
        for _ in 0..count {
            reader.constrained(0, 127)?;
        }
    }
    let _tci_present_in_dci = presence[2]; // ENUMERATED {enabled}: zero bits
    let dmrs_scrambling_id = tail_present(&presence, 3, || {
        u32::try_from(reader.constrained(0, 65535)?).ok()
    })?;
    let extension_additions_present = reader.skip_extension_additions(extension)?;
    Some(ControlResourceSet {
        id,
        frequency_domain_resources,
        duration_symbols,
        interleaved,
        reg_bundle_size,
        interleaver_size,
        shift_index,
        precoder_granularity_index,
        dmrs_scrambling_id,
        extension_additions_present,
    })
}

fn skip_search_space_type(reader: &mut Reader<'_>) -> Option<bool> {
    if reader.boolean()? {
        // ue-Specific
        let (extension, _presence) = reader.sequence_preamble(true, 0)?;
        reader.index(2)?;
        reader.skip_extension_additions(extension)?;
        return Some(false);
    }
    // common
    let (_extension, presence) = reader.sequence_preamble(false, 5)?;
    if presence[0] {
        let (format_extension, _presence) = reader.sequence_preamble(true, 0)?;
        reader.skip_extension_additions(format_extension)?;
    }
    if presence[1] {
        let (format_extension, _presence) = reader.sequence_preamble(true, 0)?;
        let (_candidates_extension, candidate_presence) = reader.sequence_preamble(false, 5)?;
        for is_present in candidate_presence {
            if is_present {
                reader.index(2)?;
            }
        }
        reader.skip_extension_additions(format_extension)?;
    }
    if presence[2] {
        let (format_extension, _presence) = reader.sequence_preamble(true, 0)?;
        reader.skip_extension_additions(format_extension)?;
    }
    if presence[3] {
        let (format_extension, _presence) = reader.sequence_preamble(true, 0)?;
        reader.skip_extension_additions(format_extension)?;
    }
    if presence[4] {
        let (format_extension, format_presence) = reader.sequence_preamble(true, 1)?;
        if format_presence[0] {
            reader.index(8)?;
        }
        reader.index(2)?;
        reader.skip_extension_additions(format_extension)?;
    }
    Some(true)
}

fn parse_search_space(reader: &mut Reader<'_>) -> Option<SearchSpace> {
    let (_extension, presence) = reader.sequence_preamble(false, 6)?;
    let id = u8::try_from(reader.constrained(0, 39)?).ok()?;
    let control_resource_set_id = tail_present(&presence, 0, || {
        u8::try_from(reader.constrained(0, 11)?).ok()
    })?;
    let (monitoring_periodicity_slots, monitoring_offset_slots) = if presence[1] {
        let periods = [
            1_u32, 2, 4, 5, 8, 10, 16, 20, 40, 80, 160, 320, 640, 1280, 2560,
        ];
        let choice = reader.index(periods.len())?;
        let period = periods[choice];
        let offset = if choice == 0 {
            0
        } else {
            u32::try_from(reader.constrained(0, i64::from(period) - 1)?).ok()?
        };
        (Some(period), Some(offset))
    } else {
        (None, None)
    };
    let duration_slots = tail_present(&presence, 2, || {
        u32::try_from(reader.constrained(2, 2559)?).ok()
    })?;
    let monitoring_symbols_within_slot = tail_present(&presence, 3, || {
        let bytes = reader.bit_string_fixed(14)?;
        Some((u16::from(bytes[0]) << 6) | (u16::from(bytes[1]) >> 2))
    })?;
    let candidate_counts = tail_present(&presence, 4, || {
        let counts = [0_u8, 1, 2, 3, 4, 5, 6, 8];
        Some([
            counts[usize::from(tail_enum_index(reader, 8)?)],
            counts[usize::from(tail_enum_index(reader, 8)?)],
            counts[usize::from(tail_enum_index(reader, 8)?)],
            counts[usize::from(tail_enum_index(reader, 8)?)],
            counts[usize::from(tail_enum_index(reader, 8)?)],
        ])
    })?;
    let common = if presence[5] {
        skip_search_space_type(reader)?
    } else {
        true
    };
    Some(SearchSpace {
        id,
        control_resource_set_id,
        monitoring_periodicity_slots,
        monitoring_offset_slots,
        duration_slots,
        monitoring_symbols_within_slot,
        candidate_counts,
        common,
    })
}

fn parse_pdcch_config_common(reader: &mut Reader<'_>) -> Option<PdcchConfigCommon> {
    let (extension, presence) = reader.sequence_preamble(true, 8)?;
    let control_resource_set_zero = tail_present(&presence, 0, || tail_enum_index(reader, 16))?;
    let common_control_resource_set =
        tail_present(&presence, 1, || parse_control_resource_set(reader))?;
    let search_space_zero = tail_present(&presence, 2, || tail_enum_index(reader, 16))?;
    let common_search_spaces = if presence[3] {
        let count = reader.length(1, 4)?;
        let mut spaces = Vec::new();
        for _ in 0..count {
            spaces.push(parse_search_space(reader)?);
        }
        spaces
    } else {
        Vec::new()
    };
    let search_space_sib1 = tail_present(&presence, 4, || {
        u8::try_from(reader.constrained(0, 39)?).ok()
    })?;
    let search_space_other_system_information = tail_present(&presence, 5, || {
        u8::try_from(reader.constrained(0, 39)?).ok()
    })?;
    let paging_search_space = tail_present(&presence, 6, || {
        u8::try_from(reader.constrained(0, 39)?).ok()
    })?;
    let ra_search_space = tail_present(&presence, 7, || {
        u8::try_from(reader.constrained(0, 39)?).ok()
    })?;
    let extension_additions_present = reader.skip_extension_additions(extension)?;
    Some(PdcchConfigCommon {
        control_resource_set_zero,
        common_control_resource_set,
        search_space_zero,
        common_search_spaces,
        search_space_sib1,
        search_space_other_system_information,
        paging_search_space,
        ra_search_space,
        extension_additions_present,
    })
}

fn parse_initial_downlink_bwp(reader: &mut Reader<'_>) -> Option<InitialDownlinkBwp> {
    let (extension, presence) = reader.sequence_preamble(true, 2)?;
    let (_generic_extension, generic_presence) = reader.sequence_preamble(false, 1)?;
    let location_and_bandwidth = u32::try_from(reader.constrained(0, 37949)?).ok()?;
    let subcarrier_spacing_index = tail_enum_index(reader, 8)?;
    let cyclic_prefix_extended = generic_presence[0];

    let pdcch_config_common = if presence[0] && reader.boolean()? {
        Some(parse_pdcch_config_common(reader)?)
    } else {
        None
    };
    let pdsch_time_domain_allocations = if presence[1] && reader.boolean()? {
        let (pdsch_extension, pdsch_presence) = reader.sequence_preamble(true, 1)?;
        let allocations = if pdsch_presence[0] {
            let count = reader.length(1, 16)?;
            let mut allocations = Vec::new();
            for _ in 0..count {
                let (_entry_extension, entry_presence) = reader.sequence_preamble(false, 1)?;
                let k0 = tail_present(&entry_presence, 0, || tail_integer(reader, 0, 32))?;
                allocations.push(PdschTimeDomainAllocation {
                    k0,
                    mapping_type_index: tail_enum_index(reader, 2)?,
                    start_symbol_and_length: tail_integer(reader, 0, 127)?,
                });
            }
            allocations
        } else {
            Vec::new()
        };
        reader.skip_extension_additions(pdsch_extension)?;
        Some(allocations)
    } else {
        None
    };
    reader.skip_extension_additions(extension)?;
    Some(InitialDownlinkBwp {
        location_and_bandwidth,
        subcarrier_spacing_index,
        subcarrier_spacing_hz: subcarrier_spacing_hz(subcarrier_spacing_index),
        cyclic_prefix_extended,
        pdcch_config_common,
        pdsch_time_domain_allocations,
    })
}

fn parse_pcch_config(reader: &mut Reader<'_>) -> Option<PcchConfig> {
    let (extension, presence) = reader.sequence_preamble(true, 1)?;
    let default_paging_cycle_frames = [32, 64, 128, 256][usize::from(tail_enum_index(reader, 4)?)];
    let frame_offset_choice_index = tail_enum_index(reader, 5)?;
    let frame_offset = match frame_offset_choice_index {
        0 => None,
        1 => Some(u16::try_from(reader.constrained(0, 1)?).ok()?),
        2 => Some(u16::try_from(reader.constrained(0, 3)?).ok()?),
        3 => Some(u16::try_from(reader.constrained(0, 7)?).ok()?),
        4 => Some(u16::try_from(reader.constrained(0, 15)?).ok()?),
        _ => return None,
    };
    let ns = [4, 2, 1][usize::from(tail_enum_index(reader, 3)?)];
    if presence[0] {
        let choice = reader.index(8)?;
        let maximum = [139, 279, 559, 1119, 2239, 4479, 8959, 17919][choice];
        let count = reader.length(1, 4)?;
        for _ in 0..count {
            reader.constrained(0, maximum)?;
        }
    }
    reader.skip_extension_additions(extension)?;
    Some(PcchConfig {
        default_paging_cycle_frames,
        frame_offset_choice_index,
        frame_offset,
        ns,
        first_monitoring_occasions_present: presence[0],
    })
}

fn parse_downlink_config_common(reader: &mut Reader<'_>) -> Option<DownlinkConfigCommon> {
    let (_downlink_extension, _downlink_presence) = reader.sequence_preamble(true, 0)?;
    let frequency_bands = parse_frequency_bands(reader)?;
    let offset_to_point_a = u32::try_from(reader.constrained(0, 2199)?).ok()?;
    let carrier_count = reader.length(1, 5)?;
    let mut carriers = Vec::new();
    for _ in 0..carrier_count {
        let (carrier_extension, _carrier_presence) = reader.sequence_preamble(true, 0)?;
        let offset_to_carrier = u32::try_from(reader.constrained(0, 2199)?).ok()?;
        let subcarrier_spacing_index = tail_enum_index(reader, 8)?;
        let carrier_bandwidth_rb = u16::try_from(reader.constrained(1, 275)?).ok()?;
        reader.skip_extension_additions(carrier_extension)?;
        carriers.push(ScsSpecificCarrier {
            offset_to_carrier,
            subcarrier_spacing_index,
            subcarrier_spacing_hz: subcarrier_spacing_hz(subcarrier_spacing_index),
            carrier_bandwidth_rb,
        });
    }
    let initial_downlink_bwp = parse_initial_downlink_bwp(reader)?;
    let (bcch_extension, _bcch_presence) = reader.sequence_preamble(true, 0)?;
    let modification_period_coeff_index = tail_enum_index(reader, 4)?;
    reader.skip_extension_additions(bcch_extension)?;
    let pcch_config = parse_pcch_config(reader)?;
    Some(DownlinkConfigCommon {
        frequency_bands,
        offset_to_point_a,
        carriers,
        initial_downlink_bwp,
        modification_period_coeff_index,
        pcch_config,
    })
}

/// Parse the SIB1 fields after `cellAccessRelatedInfo` needed for later
/// system information. This is a second, fail-soft walk: callers retain the
/// identity-only [`parse`] result if this returns `None` or a partial tail.
pub(crate) fn parse_system_information(bytes: &[u8]) -> Option<Sib1Tail> {
    let mut reader = Reader::new(bytes);
    if reader.index(2)? != 0 || reader.index(2)? != 1 {
        return None;
    }
    let mut presence = Vec::new();
    for _ in 0..11 {
        presence.push(reader.boolean()?);
    }
    if presence[0] {
        read_q_rx_lev_min(&mut reader)?;
    }
    skip_cell_access_related_info(&mut reader)?;
    if presence[1] {
        skip_conn_est_failure_control(&mut reader)?;
    }
    let si_scheduling = if presence[2] {
        match parse_si_scheduling(&mut reader) {
            Some(scheduling) => Some(scheduling),
            None => {
                return Some(Sib1Tail {
                    si_scheduling: None,
                    downlink_config_common: None,
                });
            }
        }
    } else {
        None
    };
    let downlink_config_common = if presence[3] {
        // ServingCellConfigCommonSIB preamble precedes its mandatory
        // first field, downlinkConfigCommon.
        let (_serving_extension, _serving_presence) = match reader.sequence_preamble(true, 4) {
            Some(preamble) => preamble,
            None => {
                return Some(Sib1Tail {
                    si_scheduling,
                    downlink_config_common: None,
                });
            }
        };
        parse_downlink_config_common(&mut reader)
    } else {
        None
    };
    Some(Sib1Tail {
        si_scheduling,
        downlink_config_common,
    })
}

/// Attach a successful optional tail walk to an identity SIB1 result.
pub(crate) fn attach_system_information(sib1: &mut Sib1, bytes: &[u8]) {
    if let Some(tail) = parse_system_information(bytes) {
        sib1.si_scheduling = tail.si_scheduling;
        sib1.downlink_config_common = tail.downlink_config_common;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Independent MSB-first UPER bit writer for test vectors.
    struct Writer {
        bytes: Vec<u8>,
        bit: usize,
    }

    impl Writer {
        fn new() -> Writer {
            Writer {
                bytes: Vec::new(),
                bit: 0,
            }
        }

        fn push(&mut self, value: u64, width: u32) {
            for offset in (0..width).rev() {
                if self.bit.is_multiple_of(8) {
                    self.bytes.push(0);
                }
                let flag = ((value >> offset) & 1) as u8;
                let last = self.bytes.len() - 1;
                self.bytes[last] |= flag << (7 - (self.bit % 8));
                self.bit += 1;
            }
        }

        fn flag(&mut self, present: bool) {
            self.push(u64::from(present), 1);
        }

        fn finish(self) -> Vec<u8> {
            self.bytes
        }
    }

    /// Field values for one synthetic SIB1 encoding.
    struct Case {
        outer_choice: u64,
        inner_choice: u64,
        cell_selection: Option<CellSelection>,
        cell_access_ext: bool,
        info_ext: bool,
        plmns: Vec<(Option<[u8; 3]>, Vec<u8>)>,
        tac: Option<u64>,
        ranac: Option<u64>,
        cell_id: u64,
        reserved: bool,
        tail: bool,
    }

    #[derive(Clone, Copy)]
    struct CellSelection {
        q_min: i64,
        offset: Option<u64>,
        sul: Option<i64>,
        qual_min: Option<i64>,
        qual_min_offset: Option<u64>,
    }

    fn base_case() -> Case {
        Case {
            outer_choice: 0,
            inner_choice: 1,
            cell_selection: Some(CellSelection {
                q_min: -65,
                offset: None,
                sul: None,
                qual_min: None,
                qual_min_offset: None,
            }),
            cell_access_ext: false,
            info_ext: false,
            plmns: vec![(Some([2, 6, 2]), vec![0, 1])],
            tac: Some(0x00_1234),
            ranac: Some(7),
            cell_id: 0x0_ABCD_EF01,
            reserved: false,
            tail: false,
        }
    }

    fn encode(case: &Case) -> Vec<u8> {
        let mut writer = Writer::new();
        writer.push(case.outer_choice, 1);
        writer.push(case.inner_choice, 1);
        // SIB1 bitmap in root optional order.
        writer.flag(case.cell_selection.is_some());
        writer.flag(false); // connEstFailureControl
        writer.flag(case.tail); // si-SchedulingInfo
        writer.flag(case.tail); // servingCellConfigCommon
        for _ in 0..7 {
            writer.flag(false);
        }
        if let Some(selection) = &case.cell_selection {
            writer.flag(selection.offset.is_some());
            writer.flag(selection.sul.is_some());
            writer.flag(selection.qual_min.is_some());
            writer.flag(selection.qual_min_offset.is_some());
            // Q-RxLevMin (-70..-22): offset in six bits.
            writer.push((selection.q_min + 70) as u64, 6);
            if let Some(offset) = selection.offset {
                writer.push(offset - 1, 3);
            }
            if let Some(sul) = selection.sul {
                writer.push((sul + 70) as u64, 6);
            }
            if let Some(qual_min) = selection.qual_min {
                // Q-QualMin (-43..-12): offset in five bits.
                writer.push((qual_min + 43) as u64, 5);
            }
            if let Some(offset) = selection.qual_min_offset {
                writer.push(offset - 1, 3);
            }
        }
        // CellAccessRelatedInfo: extension bit, cellReservedForOtherUse.
        writer.flag(case.cell_access_ext);
        writer.flag(false);
        // Outer PLMN-IdentityInfoList SIZE (1..12): one entry.
        writer.push(0, 4);
        // PLMN-IdentityInfo: extension bit, trackingAreaCode, ranac.
        writer.flag(case.info_ext);
        writer.flag(case.tac.is_some());
        writer.flag(case.ranac.is_some());
        // Inner plmn-IdentityList SIZE (1..12): offset in four bits.
        writer.push((case.plmns.len() - 1) as u64, 4);
        for (mcc, mnc) in &case.plmns {
            writer.flag(mcc.is_some());
            if let Some(digits) = mcc {
                for digit in digits {
                    // MCC-MNC-Digit (0..9): value in four bits.
                    writer.push(u64::from(*digit), 4);
                }
            }
            // MNC SIZE (2..3): offset in one bit.
            writer.push((mnc.len() - 2) as u64, 1);
            for digit in mnc {
                writer.push(u64::from(*digit), 4);
            }
        }
        if let Some(tac) = case.tac {
            writer.push(tac, 24);
        }
        if let Some(ranac) = case.ranac {
            // RAN-AreaCode (0..255): value in eight bits.
            writer.push(ranac, 8);
        }
        writer.push(case.cell_id, 36);
        writer.push(u64::from(!case.reserved), 1);
        if case.tail {
            write_tail(&mut writer);
        }
        writer.finish()
    }

    fn write_tail(writer: &mut Writer) {
        // SI-SchedulingInfo: no request configs or area ID.
        writer.flag(false); // extension absent
        writer.flag(false);
        writer.flag(false);
        writer.flag(false);
        writer.push(0, 5); // one scheduling entry
        writer.push(0, 1); // broadcasting
        writer.push(1, 3); // rf16
        writer.push(0, 5); // one SIB type
        writer.flag(true); // valueTag present
        writer.flag(false); // no areaScope
        writer.flag(false); // root SIB type
        writer.push(0, 4); // sibType2
        writer.push(5, 5); // valueTag
        writer.push(2, 4); // s20 window

        // ServingCellConfigCommonSIB: no UL/SUL/timing/TDD optionals.
        writer.flag(false); // extension absent
        for _ in 0..4 {
            writer.flag(false);
        }
        // DownlinkConfigCommonSIB and FrequencyInfoDL-SIB.
        writer.flag(false); // downlink extension absent
        writer.push(0, 3); // one frequency-band entry
        writer.flag(true); // band present
        writer.flag(false); // no NS-Pmax list
        writer.push(70, 10); // band 71, INTEGER (1..1024) offset
        writer.push(12, 12); // offsetToPointA
        writer.push(0, 3); // one SCS carrier
        writer.flag(false); // carrier extension absent
        writer.push(0, 12); // offsetToCarrier
        writer.push(0, 3); // 15 kHz
        writer.push(51, 9); // 52 RB, INTEGER (1..275) offset

        // Initial DL BWP with setup PDCCH config, no PDSCH config.
        writer.flag(false); // BWP extension absent
        writer.flag(true); // pdcch-ConfigCommon present
        writer.flag(false); // pdsch-ConfigCommon absent
        writer.flag(false); // normal cyclic prefix
        writer.push(13750, 16); // locationAndBandwidth RIV value
        writer.push(0, 3); // 15 kHz
        writer.push(1, 1); // SetupRelease: setup
        writer.flag(false); // PDCCH extension absent
        for present in [true, false, true, true, false, true, true, false] {
            writer.flag(present);
        }
        writer.push(6, 4); // controlResourceSetZero
        writer.push(4, 4); // searchSpaceZero
        writer.push(0, 2); // one common search space
        writer.flag(true); // controlResourceSetId
        writer.flag(true); // monitoring period/offset
        writer.flag(false); // no duration
        writer.flag(true); // monitoring symbols
        writer.flag(true); // candidate counts
        writer.flag(true); // searchSpaceType
        writer.push(1, 6); // SearchSpaceId
        writer.push(0, 4); // ControlResourceSetId
        writer.push(7, 4); // sl20
        writer.push(3, 5); // offset
        writer.push(1, 1);
        for _ in 0..13 {
            writer.flag(false);
        }
        for index in 0..5 {
            writer.push(index, 3);
        }
        writer.flag(false); // common search-space type
        for _ in 0..5 {
            writer.flag(false);
        }
        writer.push(0, 6); // searchSpaceOtherSystemInformation = Type0
        writer.push(0, 6); // pagingSearchSpace = Type0

        // BCCH-Config and PCCH-Config.
        writer.flag(false); // BCCH extension absent
        writer.push(1, 2); // modificationPeriodCoeff n4
        writer.flag(false); // PCCH extension absent
        writer.flag(false); // no firstPDCCH-MonitoringOccasionOfPO
        writer.push(1, 2); // rf64
        writer.push(1, 3); // halfT
        writer.push(1, 1); // frame offset 1
        writer.push(2, 2); // ns = one
    }

    #[test]
    fn parses_two_digit_mnc_with_tac_and_ranac() {
        let parsed = parse(&encode(&base_case())).expect("valid SIB1");
        assert_eq!(
            parsed.plmns,
            vec![Plmn {
                mcc: Some([2, 6, 2]),
                mnc: vec![0, 1],
            }]
        );
        assert_eq!(parsed.tracking_area_code, Some(0x1234));
        assert_eq!(parsed.ranac, Some(7));
        assert_eq!(parsed.cell_identity, 0x0_ABCD_EF01);
        assert!(!parsed.cell_reserved_for_operator_use);
        assert_eq!(parsed.q_rx_lev_min, -65);
    }

    #[test]
    fn parses_three_digit_mnc_without_tac_or_ranac() {
        let mut case = base_case();
        case.plmns = vec![(Some([3, 1, 0]), vec![2, 6, 0])];
        case.tac = None;
        case.ranac = None;
        case.reserved = true;
        case.cell_id = 0xF_FFFF_FFFF;
        let parsed = parse(&encode(&case)).expect("valid SIB1");
        assert_eq!(
            parsed.plmns,
            vec![Plmn {
                mcc: Some([3, 1, 0]),
                mnc: vec![2, 6, 0],
            }]
        );
        assert_eq!(parsed.tracking_area_code, None);
        assert_eq!(parsed.ranac, None);
        assert_eq!(parsed.cell_identity, 0xF_FFFF_FFFF);
        assert!(parsed.cell_reserved_for_operator_use);
    }

    #[test]
    fn parses_multiple_inner_plmn_entries() {
        let mut case = base_case();
        case.plmns = vec![
            (Some([2, 6, 2]), vec![0, 1]),
            (None, vec![0, 2, 0]),
            (Some([2, 6, 0]), vec![9, 9]),
        ];
        let parsed = parse(&encode(&case)).expect("valid SIB1");
        assert_eq!(
            parsed.plmns,
            vec![
                Plmn {
                    mcc: Some([2, 6, 2]),
                    mnc: vec![0, 1],
                },
                Plmn {
                    mcc: None,
                    mnc: vec![0, 2, 0],
                },
                Plmn {
                    mcc: Some([2, 6, 0]),
                    mnc: vec![9, 9],
                },
            ]
        );
        assert_eq!(parsed.tracking_area_code, Some(0x1234));
        assert_eq!(parsed.cell_identity, 0x0_ABCD_EF01);
    }

    #[test]
    fn skips_present_cell_selection_optionals() {
        let mut case = base_case();
        case.cell_selection = Some(CellSelection {
            q_min: -22,
            offset: Some(8),
            sul: Some(-70),
            qual_min: Some(-12),
            qual_min_offset: Some(1),
        });
        let parsed = parse(&encode(&case)).expect("valid SIB1");
        assert_eq!(parsed.q_rx_lev_min, -22);
        assert_eq!(parsed.cell_identity, 0x0_ABCD_EF01);
        assert_eq!(parsed.plmns[0].mcc, Some([2, 6, 2]));
    }

    #[test]
    fn tolerates_extension_bits_after_needed_fields() {
        let mut case = base_case();
        case.cell_access_ext = true;
        case.info_ext = true;
        let parsed = parse(&encode(&case)).expect("valid SIB1");
        assert_eq!(parsed.cell_identity, 0x0_ABCD_EF01);
    }

    #[test]
    fn tail_walk_adds_scheduling_and_downlink_without_changing_identity_parse() {
        let mut case = base_case();
        case.tail = true;
        let bytes = encode(&case);
        let mut parsed = parse(&bytes).expect("identity SIB1");
        assert_eq!(parsed.cell_identity, case.cell_id);
        assert!(parsed.si_scheduling.is_none());
        assert!(parsed.downlink_config_common.is_none());

        attach_system_information(&mut parsed, &bytes);
        let scheduling = parsed.si_scheduling.as_ref().unwrap();
        assert_eq!(scheduling.window_length_slots, 20);
        assert_eq!(scheduling.entries.len(), 1);
        assert!(scheduling.entries[0].broadcasting);
        assert_eq!(scheduling.entries[0].periodicity_frames, 16);
        assert_eq!(scheduling.entries[0].sib_types[0].sib_type, "sibType2");
        assert_eq!(scheduling.entries[0].sib_types[0].value_tag, Some(5));

        let downlink = parsed.downlink_config_common.as_ref().unwrap();
        assert_eq!(downlink.frequency_bands, vec![71]);
        assert_eq!(downlink.offset_to_point_a, 12);
        assert_eq!(downlink.carriers[0].carrier_bandwidth_rb, 52);
        let pdcch = downlink
            .initial_downlink_bwp
            .pdcch_config_common
            .as_ref()
            .unwrap();
        assert_eq!(pdcch.control_resource_set_zero, Some(6));
        assert_eq!(pdcch.search_space_zero, Some(4));
        assert_eq!(pdcch.search_space_other_system_information, Some(0));
        assert_eq!(pdcch.paging_search_space, Some(0));
        assert_eq!(pdcch.common_search_spaces.len(), 1);
        let common = pdcch.common_search_spaces[0];
        assert_eq!(common.id, 1);
        assert_eq!(common.control_resource_set_id, Some(0));
        assert_eq!(common.monitoring_periodicity_slots, Some(20));
        assert_eq!(common.monitoring_offset_slots, Some(3));
        assert_eq!(common.monitoring_symbols_within_slot, Some(0x2000));
        assert_eq!(common.candidate_counts, Some([0, 1, 2, 3, 4]));
        assert!(common.common);
        assert_eq!(downlink.pcch_config.default_paging_cycle_frames, 64);
        assert_eq!(downlink.pcch_config.frame_offset, Some(1));
        assert_eq!(downlink.pcch_config.ns, 1);
    }

    #[test]
    fn truncated_tail_keeps_identity_and_successful_scheduling_prefix() {
        let mut case = base_case();
        case.tail = true;
        let mut bytes = encode(&case);
        bytes.truncate(bytes.len() - 1);
        let mut parsed = parse(&bytes).expect("identity fields precede tail");
        attach_system_information(&mut parsed, &bytes);
        assert_eq!(parsed.cell_identity, case.cell_id);
        assert!(parsed.si_scheduling.is_some());
        assert!(parsed.downlink_config_common.is_none());
    }

    #[test]
    fn rejects_other_choices_and_absent_cell_selection() {
        let mut case = base_case();
        case.inner_choice = 0;
        assert_eq!(parse(&encode(&case)), None);
        let mut case = base_case();
        case.outer_choice = 1;
        assert_eq!(parse(&encode(&case)), None);
        let mut case = base_case();
        case.cell_selection = None;
        assert_eq!(parse(&encode(&case)), None);
    }

    #[test]
    fn rejects_truncation_and_out_of_range_digits() {
        let encoded = encode(&base_case());
        assert_eq!(parse(&[]), None);
        for prefix in 0..encoded.len() - 5 {
            assert_eq!(parse(&encoded[..prefix]), None, "prefix {prefix}");
        }
        // Re-encode with an MCC digit of 15, above INTEGER (0..9):
        // keep the valid prefix through the first digit's start by
        // parsing a hand-built stream instead.
        let mut writer = Writer::new();
        writer.push(0, 1);
        writer.push(1, 1);
        writer.flag(true);
        for _ in 0..10 {
            writer.flag(false);
        }
        for _ in 0..4 {
            writer.flag(false);
        }
        writer.push(5, 6);
        writer.flag(false);
        writer.flag(false);
        writer.push(0, 4);
        writer.flag(false);
        writer.flag(false);
        writer.flag(false);
        writer.push(0, 4);
        writer.flag(true);
        writer.push(15, 4);
        writer.push(0, 32);
        assert_eq!(parse(&writer.finish()), None);
    }
}
