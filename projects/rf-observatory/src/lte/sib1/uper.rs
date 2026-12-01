//! LTE `SystemInformationBlockType1` unaligned PER (UPER) parsing.
//!
//! The input is one `BCCH-DL-SCH-Message` as defined by
//! [TS 36.331] §6.2.1 whose nested choices select
//! `systemInformationBlockType1`, carrying a
//! `SystemInformationBlockType1` as defined by §6.2.2. Only the root
//! fields needed to identify a cell and its system-information
//! scheduling are decoded; a trailing `nonCriticalExtension`, when
//! signalled present, is left unparsed after `systemInfoValueTag`.
//!
//! [TS 36.331]: https://itecspec.com/3gpp/36.331/s/systeminformationblocktype1

use serde::Serialize;

/// Decoded LTE `SystemInformationBlockType1` root fields.
///
/// `intra_freq_reselection` is `true` for the `allowed` enumeration
/// value. `q_rx_lev_min` and `p_max` carry the ASN.1 integer values
/// directly, not their scaled physical quantities.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Sib1 {
    pub(crate) plmns: Vec<Plmn>,
    pub(crate) tracking_area_code: u16,
    pub(crate) cell_identity: u32,
    pub(crate) cell_barred: bool,
    pub(crate) intra_freq_reselection: bool,
    pub(crate) csg_indication: bool,
    pub(crate) csg_identity: Option<u32>,
    pub(crate) q_rx_lev_min: i16,
    pub(crate) q_rx_lev_min_offset: Option<u8>,
    pub(crate) p_max: Option<i16>,
    pub(crate) freq_band_indicator: u16,
    pub(crate) scheduling: Vec<Scheduling>,
    pub(crate) tdd_subframe_assignment: Option<u8>,
    pub(crate) tdd_special_subframe_patterns: Option<u8>,
    pub(crate) si_window_length_ms: u16,
    pub(crate) system_info_value_tag: u8,
    /// Whether a trailing non-critical extension was signalled. Its schedule
    /// additions are not decoded by this root-field parser.
    #[serde(skip)]
    pub(crate) has_non_critical_extension: bool,
}

/// One entry of `plmn-IdentityList` with MCC inheritance resolved.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Plmn {
    pub(crate) mcc: [u8; 3],
    pub(crate) mnc: Vec<u8>,
    pub(crate) reserved_for_operator_use: bool,
}

/// One entry of `schedulingInfoList`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Scheduling {
    pub(crate) periodicity_frames: u16,
    pub(crate) sib_types: Vec<String>,
}

const PERIODICITY_FRAMES: [u16; 7] = [8, 16, 32, 64, 128, 256, 512];
const SI_WINDOW_LENGTH_MS: [u16; 7] = [1, 2, 5, 10, 15, 20, 40];
const SIB_TYPE_ROOT: [&str; 16] = [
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
    "sibType15",
    "sibType16",
    "sibType17",
    "sibType18",
];
const SIB_TYPE_EXTENSION: [&str; 10] = [
    "sibType19",
    "sibType20",
    "sibType21",
    "sibType24",
    "sibType25",
    "sibType26",
    "sibType26a",
    "sibType27",
    "sibType28",
    "sibType29",
];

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

    /// Advance over `count` bits without materializing them.
    pub(crate) fn skip_bits(&mut self, count: usize) -> Option<()> {
        let end = self.bit.checked_add(count)?;
        if end > self.bytes.len().checked_mul(8)? {
            return None;
        }
        self.bit = end;
        Some(())
    }

    /// Read the short form of a normally-small whole number.
    ///
    /// Values at least 64 use a semi-constrained encoding and are rejected:
    /// no supported SIB extension index approaches that range.
    pub(crate) fn normally_small(&mut self) -> Option<u64> {
        if self.boolean()? { None } else { self.bits(6) }
    }

    /// Read a normally-small length determinant.
    pub(crate) fn normally_small_length(&mut self) -> Option<usize> {
        if self.boolean()? {
            self.general_length()
        } else {
            usize::try_from(self.bits(6)? + 1).ok()
        }
    }

    /// Read an unconstrained UPER length determinant, rejecting fragmentation.
    pub(crate) fn general_length(&mut self) -> Option<usize> {
        if !self.boolean()? {
            usize::try_from(self.bits(7)?).ok()
        } else if !self.boolean()? {
            usize::try_from(self.bits(14)?).ok()
        } else {
            None
        }
    }

    /// Read a length determinant for a size-constrained string or list.
    pub(crate) fn length_determinant(&mut self, low: usize, high: usize) -> Option<usize> {
        if low == high {
            return Some(low);
        }
        if high - low < 65_536 {
            self.length(low, high)
        } else {
            self.general_length()
                .filter(|value| (low..=high).contains(value))
        }
    }

    /// Skip one open type without retaining its contents. In unaligned PER
    /// the octet-length contents follow the determinant immediately.
    pub(crate) fn skip_open_type(&mut self) -> Option<usize> {
        let length = self.general_length()?;
        self.skip_bits(length.checked_mul(8)?)?;
        Some(length)
    }

    /// Read an extensible SEQUENCE preamble: extension marker bit (if any),
    /// followed by root OPTIONAL/DEFAULT presence bits in ASN.1 order.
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

    /// Read the extension-addition count and presence bitmap. The caller is
    /// responsible for consuming one open type for each present bitmap entry.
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

    /// Skip all extension additions described by an extension bitmap and
    /// return how many addition values were present.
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

    /// Read an extensible ENUMERATED or CHOICE selector.
    /// Returns `(is_extension, index)`.
    pub(crate) fn extensible_index(&mut self, root_count: usize) -> Option<(bool, u64)> {
        if self.boolean()? {
            self.normally_small().map(|index| (true, index))
        } else {
            self.index(root_count).map(|index| (false, index as u64))
        }
    }

    /// Read a fixed-size BIT STRING as MSB-first packed bytes.
    pub(crate) fn bit_string_fixed(&mut self, bit_count: usize) -> Option<Vec<u8>> {
        let mut bytes = vec![0_u8; bit_count.div_ceil(8)];
        for bit in 0..bit_count {
            if self.boolean()? {
                bytes[bit / 8] |= 1 << (7 - bit % 8);
            }
        }
        Some(bytes)
    }

    /// Skip a fixed-size BIT STRING.
    pub(crate) fn skip_bit_string_fixed(&mut self, bit_count: usize) -> Option<()> {
        self.skip_bits(bit_count)
    }

    /// Read a size-constrained OCTET STRING.
    pub(crate) fn octet_string(&mut self, low: usize, high: usize) -> Option<Vec<u8>> {
        let length = self.length_determinant(low, high)?;
        let mut bytes = Vec::new();
        for _ in 0..length {
            bytes.push(u8::try_from(self.bits(8)?).ok()?);
        }
        Some(bytes)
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

/// Read `plmn-IdentityList`, resolving absent MCC by inheritance.
fn read_plmns(reader: &mut Reader<'_>) -> Option<Vec<Plmn>> {
    let count = reader.length(1, 12)?;
    let mut plmns: Vec<Plmn> = Vec::new();
    for _ in 0..count {
        // PLMN-Identity preamble: mcc present.
        let mcc = if reader.boolean()? {
            [reader.digit()?, reader.digit()?, reader.digit()?]
        } else {
            plmns.last()?.mcc
        };
        let mnc_len = reader.length(2, 3)?;
        let mut mnc: Vec<u8> = Vec::new();
        for _ in 0..mnc_len {
            mnc.push(reader.digit()?);
        }
        // ENUMERATED {reserved, notReserved}.
        let reserved_for_operator_use = reader.index(2)? == 0;
        plmns.push(Plmn {
            mcc,
            mnc,
            reserved_for_operator_use,
        });
    }
    Some(plmns)
}

/// Read one extensible `SIB-Type` value.
fn read_sib_type(reader: &mut Reader<'_>) -> Option<String> {
    if !reader.boolean()? {
        let value = reader.index(SIB_TYPE_ROOT.len())?;
        return Some(SIB_TYPE_ROOT[value].to_owned());
    }
    // Normally-small number: a leading zero announces a six-bit
    // value; larger values name no defined extension here.
    if reader.boolean()? {
        return None;
    }
    let value = usize::try_from(reader.bits(6)?).ok()?;
    let name = SIB_TYPE_EXTENSION.get(value)?;
    Some((*name).to_owned())
}

/// Read `schedulingInfoList`.
fn read_scheduling(reader: &mut Reader<'_>) -> Option<Vec<Scheduling>> {
    let count = reader.length(1, 32)?;
    let mut scheduling: Vec<Scheduling> = Vec::new();
    for _ in 0..count {
        let periodicity = reader.index(PERIODICITY_FRAMES.len())?;
        let sib_count = reader.length(0, 31)?;
        let mut sib_types: Vec<String> = Vec::new();
        for _ in 0..sib_count {
            sib_types.push(read_sib_type(reader)?);
        }
        scheduling.push(Scheduling {
            periodicity_frames: PERIODICITY_FRAMES[periodicity],
            sib_types,
        });
    }
    Some(scheduling)
}

/// Parse one `BCCH-DL-SCH-Message` carrying SIB1.
///
/// Returns `None` for any other message choice, for truncated
/// input, and for values outside their ASN.1 constraints.
pub(crate) fn parse(bytes: &[u8]) -> Option<Sib1> {
    let mut reader = Reader::new(bytes);
    // BCCH-DL-SCH-MessageType {c1, messageClassExtension}, then
    // c1 {systemInformation, systemInformationBlockType1}.
    if reader.index(2)? != 0 || reader.index(2)? != 1 {
        return None;
    }
    // SystemInformationBlockType1 optional preamble.
    let has_p_max = reader.boolean()?;
    let has_tdd = reader.boolean()?;
    let has_non_critical_extension = reader.boolean()?;
    // cellAccessRelatedInfo optional preamble: csg-Identity.
    let has_csg_identity = reader.boolean()?;
    let plmns = read_plmns(&mut reader)?;
    let tracking_area_code = u16::try_from(reader.bits(16)?).ok()?;
    let cell_identity = u32::try_from(reader.bits(28)?).ok()?;
    // ENUMERATED {barred, notBarred} and {allowed, notAllowed}.
    let cell_barred = reader.index(2)? == 0;
    let intra_freq_reselection = reader.index(2)? == 0;
    let csg_indication = reader.boolean()?;
    let csg_identity = if has_csg_identity {
        Some(u32::try_from(reader.bits(27)?).ok()?)
    } else {
        None
    };
    // cellSelectionInfo optional preamble: q-RxLevMinOffset.
    let has_offset = reader.boolean()?;
    let q_rx_lev_min = i16::try_from(reader.constrained(-70, -22)?).ok()?;
    let q_rx_lev_min_offset = if has_offset {
        Some(u8::try_from(reader.constrained(1, 8)?).ok()?)
    } else {
        None
    };
    let p_max = if has_p_max {
        Some(i16::try_from(reader.constrained(-30, 33)?).ok()?)
    } else {
        None
    };
    let freq_band_indicator = u16::try_from(reader.constrained(1, 64)?).ok()?;
    let scheduling = read_scheduling(&mut reader)?;
    let (tdd_subframe_assignment, tdd_special_subframe_patterns) = if has_tdd {
        let assignment = u8::try_from(reader.index(7)?).ok()?;
        let patterns = u8::try_from(reader.index(9)?).ok()?;
        (Some(assignment), Some(patterns))
    } else {
        (None, None)
    };
    let window = reader.index(SI_WINDOW_LENGTH_MS.len())?;
    let system_info_value_tag = u8::try_from(reader.constrained(0, 31)?).ok()?;
    Some(Sib1 {
        plmns,
        tracking_area_code,
        cell_identity,
        cell_barred,
        intra_freq_reselection,
        csg_indication,
        csg_identity,
        q_rx_lev_min,
        q_rx_lev_min_offset,
        p_max,
        freq_band_indicator,
        scheduling,
        tdd_subframe_assignment,
        tdd_special_subframe_patterns,
        si_window_length_ms: SI_WINDOW_LENGTH_MS[window],
        system_info_value_tag,
        has_non_critical_extension,
    })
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

    /// One `SIB-Type` to encode: root or extension index.
    #[derive(Clone, Copy)]
    enum Sib {
        Root(u64),
        Ext(u64),
    }

    /// Field values for one synthetic SIB1 encoding.
    struct Case {
        plmns: Vec<(Option<[u8; 3]>, Vec<u8>, bool)>,
        tac: u64,
        cell_id: u64,
        barred: u64,
        intra: u64,
        csg_indication: bool,
        csg_identity: Option<u64>,
        q_min: i64,
        q_offset: Option<u64>,
        p_max: Option<i64>,
        band: u64,
        scheduling: Vec<(u64, Vec<Sib>)>,
        tdd: Option<(u64, u64)>,
        window: u64,
        value_tag: u64,
    }

    fn base_case() -> Case {
        Case {
            plmns: vec![(Some([2, 6, 2]), vec![0, 1], false)],
            tac: 0x1234,
            cell_id: 0x0AB_CDEF,
            barred: 1,
            intra: 0,
            csg_indication: false,
            csg_identity: None,
            q_min: -65,
            q_offset: None,
            p_max: None,
            band: 3,
            scheduling: vec![(2, vec![Sib::Root(0)])],
            tdd: None,
            window: 3,
            value_tag: 7,
        }
    }

    fn encode(case: &Case) -> Vec<u8> {
        encode_with_choices(case, 0, 1)
    }

    fn encode_with_choices(case: &Case, outer: u64, inner: u64) -> Vec<u8> {
        let mut writer = Writer::new();
        writer.push(outer, 1);
        writer.push(inner, 1);
        // Root preamble: p-Max, tdd-Config, nonCriticalExtension.
        writer.flag(case.p_max.is_some());
        writer.flag(case.tdd.is_some());
        writer.flag(false);
        // cellAccessRelatedInfo preamble: csg-Identity.
        writer.flag(case.csg_identity.is_some());
        // PLMN-IdentityList SIZE(1..12): offset in four bits.
        let plmn_count = (case.plmns.len() - 1) as u64;
        writer.push(plmn_count, 4);
        for (mcc, mnc, reserved) in &case.plmns {
            writer.flag(mcc.is_some());
            if let Some(digits) = mcc {
                for digit in digits {
                    writer.push(u64::from(*digit), 4);
                }
            }
            // MNC SIZE(2..3): offset in one bit.
            writer.push((mnc.len() - 2) as u64, 1);
            for digit in mnc {
                writer.push(u64::from(*digit), 4);
            }
            writer.push(u64::from(!reserved), 1);
        }
        writer.push(case.tac, 16);
        writer.push(case.cell_id, 28);
        writer.push(case.barred, 1);
        writer.push(case.intra, 1);
        writer.flag(case.csg_indication);
        if let Some(identity) = case.csg_identity {
            writer.push(identity, 27);
        }
        writer.flag(case.q_offset.is_some());
        writer.push((case.q_min + 70) as u64, 6);
        if let Some(offset) = case.q_offset {
            writer.push(offset - 1, 3);
        }
        if let Some(p_max) = case.p_max {
            writer.push((p_max + 30) as u64, 6);
        }
        writer.push(case.band - 1, 6);
        // SchedulingInfoList SIZE(1..32): offset in five bits.
        let sched_count = (case.scheduling.len() - 1) as u64;
        writer.push(sched_count, 5);
        for (periodicity, sibs) in &case.scheduling {
            writer.push(*periodicity, 3);
            // SIB-MappingInfo SIZE(0..31): count in five bits.
            writer.push(sibs.len() as u64, 5);
            for sib in sibs {
                match sib {
                    Sib::Root(value) => {
                        writer.flag(false);
                        writer.push(*value, 4);
                    }
                    Sib::Ext(value) => {
                        writer.flag(true);
                        // Normally-small: zero, then six bits.
                        writer.flag(false);
                        writer.push(*value, 6);
                    }
                }
            }
        }
        if let Some((assignment, patterns)) = case.tdd {
            writer.push(assignment, 3);
            writer.push(patterns, 4);
        }
        writer.push(case.window, 3);
        writer.push(case.value_tag, 5);
        writer.finish()
    }

    #[test]
    fn parses_two_digit_mnc_fdd_cell() {
        let parsed = parse(&encode(&base_case())).expect("valid SIB1");
        assert_eq!(
            parsed.plmns,
            vec![Plmn {
                mcc: [2, 6, 2],
                mnc: vec![0, 1],
                reserved_for_operator_use: false,
            }]
        );
        assert_eq!(parsed.tracking_area_code, 0x1234);
        assert_eq!(parsed.cell_identity, 0x0AB_CDEF);
        assert!(!parsed.cell_barred);
        assert!(parsed.intra_freq_reselection);
        assert!(!parsed.csg_indication);
        assert_eq!(parsed.csg_identity, None);
        assert_eq!(parsed.q_rx_lev_min, -65);
        assert_eq!(parsed.q_rx_lev_min_offset, None);
        assert_eq!(parsed.p_max, None);
        assert_eq!(parsed.freq_band_indicator, 3);
        assert_eq!(parsed.tdd_subframe_assignment, None);
        assert_eq!(parsed.tdd_special_subframe_patterns, None);
        assert_eq!(parsed.si_window_length_ms, 10);
        assert_eq!(parsed.system_info_value_tag, 7);
    }

    #[test]
    fn parses_three_digit_mnc() {
        let mut case = base_case();
        case.plmns = vec![(Some([3, 1, 0]), vec![4, 1, 0], true)];
        case.barred = 0;
        case.intra = 1;
        let parsed = parse(&encode(&case)).expect("valid SIB1");
        assert_eq!(parsed.plmns[0].mcc, [3, 1, 0]);
        assert_eq!(parsed.plmns[0].mnc, vec![4, 1, 0]);
        assert!(parsed.plmns[0].reserved_for_operator_use);
        assert!(parsed.cell_barred);
        assert!(!parsed.intra_freq_reselection);
    }

    #[test]
    fn inherits_mcc_on_second_plmn() {
        let mut case = base_case();
        case.plmns = vec![
            (Some([2, 3, 4]), vec![5, 6], false),
            (None, vec![7, 8, 9], true),
            (Some([0, 0, 1]), vec![0, 2], false),
        ];
        let parsed = parse(&encode(&case)).expect("valid SIB1");
        assert_eq!(parsed.plmns.len(), 3);
        assert_eq!(parsed.plmns[1].mcc, [2, 3, 4]);
        assert_eq!(parsed.plmns[1].mnc, vec![7, 8, 9]);
        assert!(parsed.plmns[1].reserved_for_operator_use);
        assert_eq!(parsed.plmns[2].mcc, [0, 0, 1]);
    }

    #[test]
    fn parses_csg_identity_and_offset() {
        let mut case = base_case();
        case.csg_indication = true;
        case.csg_identity = Some(0x7FF_FFFF);
        case.q_offset = Some(8);
        let parsed = parse(&encode(&case)).expect("valid SIB1");
        assert!(parsed.csg_indication);
        assert_eq!(parsed.csg_identity, Some(0x7FF_FFFF));
        assert_eq!(parsed.q_rx_lev_min_offset, Some(8));
    }

    #[test]
    fn parses_p_max_present() {
        let mut case = base_case();
        case.p_max = Some(23);
        case.q_min = -22;
        case.band = 64;
        let parsed = parse(&encode(&case)).expect("valid SIB1");
        assert_eq!(parsed.p_max, Some(23));
        assert_eq!(parsed.q_rx_lev_min, -22);
        assert_eq!(parsed.freq_band_indicator, 64);
    }

    #[test]
    fn parses_tdd_config_present() {
        let mut case = base_case();
        case.tdd = Some((2, 5));
        let parsed = parse(&encode(&case)).expect("valid SIB1");
        assert_eq!(parsed.tdd_subframe_assignment, Some(2));
        assert_eq!(parsed.tdd_special_subframe_patterns, Some(5));
    }

    #[test]
    fn parses_scheduling_root_and_extension() {
        let mut case = base_case();
        case.scheduling = vec![
            (0, vec![]),
            (
                6,
                vec![
                    Sib::Root(0),
                    Sib::Root(15),
                    Sib::Ext(0),
                    Sib::Ext(6),
                    Sib::Ext(9),
                ],
            ),
        ];
        case.window = 6;
        case.value_tag = 31;
        let parsed = parse(&encode(&case)).expect("valid SIB1");
        assert_eq!(parsed.scheduling.len(), 2);
        assert_eq!(parsed.scheduling[0].periodicity_frames, 8);
        assert!(parsed.scheduling[0].sib_types.is_empty());
        assert_eq!(parsed.scheduling[1].periodicity_frames, 512);
        assert_eq!(
            parsed.scheduling[1].sib_types,
            vec![
                "sibType3",
                "sibType18",
                "sibType19",
                "sibType26a",
                "sibType29"
            ]
        );
        assert_eq!(parsed.si_window_length_ms, 40);
        assert_eq!(parsed.system_info_value_tag, 31);
    }

    #[test]
    fn rejects_truncated_and_wrong_choices() {
        let full = encode(&base_case());
        assert!(parse(&full[..full.len() - 1]).is_none());
        assert!(parse(&full[..2]).is_none());
        assert!(parse(&[]).is_none());
        let case = base_case();
        assert!(parse(&encode_with_choices(&case, 1, 1)).is_none());
        assert!(parse(&encode_with_choices(&case, 0, 0)).is_none());
    }

    #[test]
    fn rejects_out_of_range_values() {
        let mut bad_digit = base_case();
        bad_digit.plmns = vec![(Some([2, 6, 15]), vec![0, 1], false)];
        assert!(parse(&encode(&bad_digit)).is_none());
        let mut bad_first = base_case();
        bad_first.plmns = vec![(None, vec![0, 1], false)];
        assert!(parse(&encode(&bad_first)).is_none());
        let mut bad_period = base_case();
        bad_period.scheduling = vec![(7, vec![])];
        assert!(parse(&encode(&bad_period)).is_none());
        let mut bad_tdd = base_case();
        bad_tdd.tdd = Some((2, 9));
        assert!(parse(&encode(&bad_tdd)).is_none());
        let mut bad_window = base_case();
        bad_window.window = 7;
        assert!(parse(&encode(&bad_window)).is_none());
        let mut bad_ext = base_case();
        bad_ext.scheduling = vec![(0, vec![Sib::Ext(10)])];
        assert!(parse(&encode(&bad_ext)).is_none());
        let mut bad_qmin = base_case();
        bad_qmin.q_min = -21;
        assert!(parse(&encode(&bad_qmin)).is_none());
    }
}
