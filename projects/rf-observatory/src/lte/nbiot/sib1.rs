//! Selective NB-IoT `SystemInformationBlockType1-NB` UPER parsing.
//!
//! The parser follows the root field order in TS 36.331 and retains the
//! PLMN list, tracking area code, 28-bit cell identity, access/selection
//! fields, band indicators, downlink bitmap, SI scheduling list, SI window,
//! radio-frame offset, and per-message value tags. Trailing late and
//! non-critical extensions are not interpreted.

use serde::Serialize;

use super::super::sib1::uper::Reader;

/// One PLMN entry in SIB1-NB `cellAccessRelatedInfo-r13`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct PlmnInfo {
    pub(crate) mcc: [u8; 3],
    pub(crate) mnc: Vec<u8>,
    pub(crate) reserved_for_operator_use: bool,
    pub(crate) attach_without_pdn_connectivity: bool,
}

/// One scheduling entry for a later NB-IoT SI message.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct SchedulingInfo {
    pub(crate) periodicity_frames: u16,
    pub(crate) repetition_pattern_index: u8,
    pub(crate) sib_types: Vec<String>,
    pub(crate) transport_block_bits: u16,
}

/// Downlink subframe bitmap retained as packed MSB-first bytes.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct DownlinkBitmap {
    pub(crate) bits: usize,
    pub(crate) value: Vec<u8>,
}

/// Retained NB-IoT SIB1 fields.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Sib1Nb {
    pub(crate) hyper_sfn_msb: u8,
    pub(crate) plmns: Vec<PlmnInfo>,
    pub(crate) tracking_area_code: u16,
    pub(crate) cell_identity: u32,
    pub(crate) cell_barred: bool,
    pub(crate) intra_freq_reselection_allowed: bool,
    pub(crate) q_rx_lev_min: i64,
    pub(crate) q_qual_min: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) p_max: Option<i64>,
    pub(crate) freq_band_indicator: u16,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) multi_band_indicators: Vec<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) downlink_bitmap: Option<DownlinkBitmap>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) eutra_control_region_size_index: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) nrs_crs_power_offset_index: Option<u8>,
    pub(crate) scheduling_info: Vec<SchedulingInfo>,
    pub(crate) si_window_length_ms: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) si_radio_frame_offset: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) system_info_value_tags: Option<Vec<u8>>,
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

fn digit(reader: &mut Reader<'_>) -> Option<u8> {
    u8::try_from(reader.constrained(0, 9)?).ok()
}

fn skip_ns_pmax_list(reader: &mut Reader<'_>) -> Option<()> {
    let count = reader.length(1, 4)?;
    for _ in 0..count {
        let (_extension, presence) = reader.sequence_preamble(false, 1)?;
        if presence[0] {
            reader.constrained(-30, 33)?;
        }
        reader.constrained(1, 32)?;
    }
    Some(())
}

fn parse_plmns(reader: &mut Reader<'_>) -> Option<Vec<PlmnInfo>> {
    let count = reader.length(1, 6)?;
    let mut plmns = Vec::new();
    for _ in 0..count {
        let (_info_extension, info_presence) = reader.sequence_preamble(false, 1)?;
        let (_identity_extension, mcc_present) = reader.sequence_preamble(false, 1)?;
        let mcc = if mcc_present[0] {
            [digit(reader)?, digit(reader)?, digit(reader)?]
        } else {
            plmns.last().map(|previous: &PlmnInfo| previous.mcc)?
        };
        let mnc_count = reader.length(2, 3)?;
        let mut mnc = Vec::new();
        for _ in 0..mnc_count {
            mnc.push(digit(reader)?);
        }
        let reserved_for_operator_use = reader.index(2)? == 0;
        plmns.push(PlmnInfo {
            mcc,
            mnc,
            reserved_for_operator_use,
            attach_without_pdn_connectivity: info_presence[0],
        });
    }
    Some(plmns)
}

fn parse_multi_band_indicators(reader: &mut Reader<'_>) -> Option<Vec<u16>> {
    let count = reader.length(1, 8)?;
    let mut bands = Vec::new();
    for _ in 0..count {
        let (_extension, presence) = reader.sequence_preamble(false, 2)?;
        if presence[0] {
            bands.push(u16::try_from(reader.constrained(1, 256)?).ok()?);
        }
        if presence[1] {
            skip_ns_pmax_list(reader)?;
        }
    }
    Some(bands)
}

/// Parse one `BCCH-DL-SCH-Message-NB` carrying SIB1-NB.
pub(crate) fn parse(bytes: &[u8]) -> Option<Sib1Nb> {
    let mut reader = Reader::new(bytes);
    if reader.index(2)? != 0 || reader.index(2)? != 1 {
        return None;
    }
    // Root OPTIONAL/DEFAULT order: p-Max, freqBandInfo, multiBandInfoList,
    // downlinkBitmap, eutraControlRegionSize, nrs-CRS-PowerOffset,
    // si-RadioFrameOffset, systemInfoValueTagList,
    // lateNonCriticalExtension, nonCriticalExtension.
    let mut presence = Vec::new();
    for _ in 0..10 {
        presence.push(reader.boolean()?);
    }
    let hyper_sfn_msb = u8::try_from(reader.bits(8)?).ok()?;
    let plmns = parse_plmns(&mut reader)?;
    let tracking_area_code = u16::try_from(reader.bits(16)?).ok()?;
    let cell_identity = u32::try_from(reader.bits(28)?).ok()?;
    let cell_barred = reader.index(2)? == 0;
    let intra_freq_reselection_allowed = reader.index(2)? == 0;
    let q_rx_lev_min = reader.constrained(-70, -22)?;
    let q_qual_min = reader.constrained(-34, -3)?;
    let p_max = present(&presence, 0, || reader.constrained(-30, 33))?;
    let freq_band_indicator = u16::try_from(reader.constrained(1, 256)?).ok()?;
    if presence[1] {
        skip_ns_pmax_list(&mut reader)?;
    }
    let multi_band_indicators = if presence[2] {
        parse_multi_band_indicators(&mut reader)?
    } else {
        Vec::new()
    };
    let downlink_bitmap = present(&presence, 3, || {
        let bits = if reader.index(2)? == 0 { 10 } else { 40 };
        let value = reader.bit_string_fixed(bits)?;
        Some(DownlinkBitmap { bits, value })
    })?;
    let eutra_control_region_size_index =
        present(&presence, 4, || u8::try_from(reader.index(3)?).ok())?;
    let nrs_crs_power_offset_index =
        present(&presence, 5, || u8::try_from(reader.index(16)?).ok())?;

    let scheduling_count = reader.length(1, 8)?;
    let mut scheduling_info = Vec::new();
    for _ in 0..scheduling_count {
        let periodicity_index = reader.index(8)?;
        let periodicity_frames = [
            64, 128, 256, 512, 1024, 2048, 4096, 0, // spare: rejected below
        ][periodicity_index];
        if periodicity_frames == 0 {
            return None;
        }
        let repetition_pattern_index = u8::try_from(reader.index(4)?).ok()?;
        let type_count = reader.length(0, 31)?;
        let type_names = [
            "sibType3-NB",
            "sibType4-NB",
            "sibType5-NB",
            "sibType14-NB",
            "sibType16-NB",
            "sibType15-NB",
            "sibType20-NB",
            "sibType22-NB",
        ];
        let mut sib_types = Vec::new();
        for _ in 0..type_count {
            sib_types.push(type_names[reader.index(type_names.len())?].to_owned());
        }
        let transport_block_bits = [56, 120, 208, 256, 328, 440, 552, 680][reader.index(8)?];
        scheduling_info.push(SchedulingInfo {
            periodicity_frames,
            repetition_pattern_index,
            sib_types,
            transport_block_bits,
        });
    }
    let si_window_length_ms = [160, 320, 480, 640, 960, 1280, 1600, 0][reader.index(8)?];
    if si_window_length_ms == 0 {
        return None;
    }
    let si_radio_frame_offset = present(&presence, 6, || reader.constrained(1, 15))?;
    let system_info_value_tags = present(&presence, 7, || {
        let count = reader.length(1, 8)?;
        let mut tags = Vec::new();
        for _ in 0..count {
            tags.push(u8::try_from(reader.constrained(0, 31)?).ok()?);
        }
        Some(tags)
    })?;

    Some(Sib1Nb {
        hyper_sfn_msb,
        plmns,
        tracking_area_code,
        cell_identity,
        cell_barred,
        intra_freq_reselection_allowed,
        q_rx_lev_min,
        q_qual_min,
        p_max,
        freq_band_indicator,
        multi_band_indicators,
        downlink_bitmap,
        eutra_control_region_size_index,
        nrs_crs_power_offset_index,
        scheduling_info,
        si_window_length_ms,
        si_radio_frame_offset,
        system_info_value_tags,
    })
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

    fn encode() -> Vec<u8> {
        let mut writer = Writer::new();
        writer.push(0, 1); // c1
        writer.push(1, 1); // SIB1-NB
        // p-Max and downlink bitmap present; the other eight are absent.
        for present in [
            true, false, false, true, false, false, false, false, false, false,
        ] {
            writer.flag(present);
        }
        writer.push(0xa5, 8); // hyperSFN-MSB
        writer.push(0, 3); // one PLMN entry (SIZE 1..6)
        writer.flag(false); // no attachWithoutPDN-Connectivity
        writer.flag(true); // MCC present
        for digit in [3_u64, 1, 0] {
            writer.push(digit, 4);
        }
        writer.push(1, 1); // three-digit MNC length offset in SIZE(2..3)
        for digit in [2_u64, 6, 0] {
            writer.push(digit, 4);
        }
        writer.push(1, 1); // notReserved
        writer.push(0x1234, 16);
        writer.push(0x123_4567, 28);
        writer.push(1, 1); // notBarred
        writer.push(0, 1); // intra-frequency reselection allowed
        writer.integer(-60, -70, 6);
        writer.integer(-10, -34, 5);
        writer.integer(23, -30, 6); // p-Max
        writer.integer(28, 1, 8); // band 28
        writer.push(0, 1); // 10-bit downlink bitmap choice
        writer.push(0b10_1010_1010, 10);
        writer.push(0, 3); // one scheduling entry
        writer.push(2, 3); // rf256
        writer.push(1, 2); // every4thRF
        writer.push(1, 5); // one mapped SIB type
        writer.push(0, 3); // sibType3-NB
        writer.push(7, 3); // b680
        writer.push(3, 3); // ms640
        writer.bytes()
    }

    #[test]
    fn parses_global_identity_and_scheduling() {
        let parsed = parse(&encode()).unwrap();
        assert_eq!(parsed.hyper_sfn_msb, 0xa5);
        assert_eq!(parsed.plmns.len(), 1);
        assert_eq!(parsed.plmns[0].mcc, [3, 1, 0]);
        assert_eq!(parsed.plmns[0].mnc, [2, 6, 0]);
        assert!(!parsed.plmns[0].reserved_for_operator_use);
        assert_eq!(parsed.tracking_area_code, 0x1234);
        assert_eq!(parsed.cell_identity, 0x123_4567);
        assert!(!parsed.cell_barred);
        assert!(parsed.intra_freq_reselection_allowed);
        assert_eq!(parsed.p_max, Some(23));
        assert_eq!(parsed.freq_band_indicator, 28);
        assert_eq!(parsed.downlink_bitmap.as_ref().unwrap().bits, 10);
        assert_eq!(parsed.scheduling_info.len(), 1);
        assert_eq!(parsed.scheduling_info[0].periodicity_frames, 256);
        assert_eq!(parsed.scheduling_info[0].sib_types, ["sibType3-NB"]);
        assert_eq!(parsed.scheduling_info[0].transport_block_bits, 680);
        assert_eq!(parsed.si_window_length_ms, 640);
    }

    #[test]
    fn rejects_system_information_choice_and_truncation() {
        let mut wrong_choice = encode();
        wrong_choice[0] &= !(1 << 6);
        assert!(parse(&wrong_choice).is_none());
        let mut truncated = encode();
        truncated.truncate(4);
        assert!(parse(&truncated).is_none());
    }
}
