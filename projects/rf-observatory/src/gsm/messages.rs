//! Selective GSM BCCH system-information parsing.
//!
//! Message layouts follow TS 44.018 §§9.1.31-9.1.36 and frequency-list
//! formats in §§10.5.2.1b, 10.5.2.13.3-10.5.2.13.7, 10.5.2.22 and
//! 10.5.2.22a. Only identity, allocation, neighbour-frequency and
//! cell-selection/RACH summary fields are retained.

use serde::Serialize;

/// Location Area Identification from SI3/SI4.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct LocationArea {
    pub(crate) mcc: [u8; 3],
    pub(crate) mnc: Vec<u8>,
    pub(crate) lac: u16,
}

/// Cell-selection parameters retained from SI3/SI4.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct CellSelection {
    pub(crate) cell_reselect_hysteresis_index: u8,
    pub(crate) ms_txpwr_max_cch: u8,
    pub(crate) additional_cells_indicator: bool,
    pub(crate) new_establishment_cause_indicator: bool,
    pub(crate) rxlev_access_min: u8,
}

/// Cell Options retained from SI3.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct CellOptions {
    pub(crate) dynamic_arfcn_mapping: bool,
    pub(crate) power_control: bool,
    pub(crate) dtx_index: u8,
    pub(crate) radio_link_timeout: u8,
}

/// One decoded BCCH system-information message.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct SystemInformation {
    pub(crate) message_type: String,
    pub(crate) l2_pseudo_length: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cell_identity: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) location_area: Option<LocationArea>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) cell_allocation_arfcns: Vec<u16>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) neighbour_arfcns: Vec<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ncc_permitted: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) control_channel_description: Option<[u8; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cell_options: Option<CellOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cell_selection: Option<CellSelection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) rach_control: Option<[u8; 3]>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) cbch_present: bool,
}

struct BitReader<'a> {
    bytes: &'a [u8],
    bit: usize,
}

impl BitReader<'_> {
    fn new(bytes: &[u8]) -> BitReader<'_> {
        BitReader { bytes, bit: 0 }
    }

    fn bit_at(&self, position: usize) -> Option<bool> {
        let byte = self.bytes.get(position / 8)?;
        Some(byte & (1 << (7 - position % 8)) != 0)
    }

    fn bits(&mut self, width: u32) -> Option<u32> {
        if width > 32 || self.bit.checked_add(width as usize)? > self.bytes.len() * 8 {
            return None;
        }
        let mut value = 0_u32;
        for _ in 0..width {
            value = (value << 1) | u32::from(self.bit_at(self.bit)?);
            self.bit += 1;
        }
        Some(value)
    }
}

fn w_width(index: usize, base_width: u32) -> Option<u32> {
    if index == 0 {
        return None;
    }
    let level = 31 - (index as u32).leading_zeros();
    base_width.checked_sub(level).filter(|width| *width > 0)
}

fn range_relative(index: usize, values: &[u32], range: i64) -> Option<i64> {
    if index == 0 || index > values.len() {
        return None;
    }
    if index == 1 {
        return Some(i64::from(values[0]));
    }
    let mut j = 1_i64 << (31 - (index as u32).leading_zeros());
    let mut current = index;
    let mut value = i64::from(values[index - 1]);
    while current > 1 {
        let modulus = 2 * range / j - 1;
        let addend = if 2 * current < 3 * usize::try_from(j).ok()? {
            current -= usize::try_from(j / 2).ok()?;
            range / j - 2
        } else {
            current -= usize::try_from(j).ok()?;
            2 * range / j - 2
        };
        value = (value + i64::from(values[current - 1]) + addend).rem_euclid(modulus) + 1;
        j /= 2;
    }
    Some(value)
}

fn read_range_values(
    reader: &mut BitReader<'_>,
    base_width: u32,
    maximum: usize,
) -> Option<Vec<u32>> {
    let mut values = Vec::new();
    for index in 1..=maximum {
        let width = w_width(index, base_width)?;
        if reader.bit + width as usize > reader.bytes.len() * 8 {
            break;
        }
        let value = reader.bits(width)?;
        if value == 0 {
            break;
        }
        values.push(value);
    }
    Some(values)
}

/// Decode a 16-octet GSM frequency-list value (without an IEI octet).
pub(crate) fn decode_frequency_list(
    bytes: &[u8],
    neighbour_description_2: bool,
) -> Option<Vec<u16>> {
    if bytes.len() != 16 {
        return None;
    }
    let mut reader = BitReader::new(bytes);
    let bit128 = reader.bit_at(0)?;
    let bit127 = reader.bit_at(1)?;
    if !bit128 && (!bit127 || neighbour_description_2) {
        let mut frequencies = Vec::new();
        for arfcn in 1..=124_usize {
            if arfcn == 127 && neighbour_description_2 {
                continue;
            }
            if reader.bit_at(128 - arfcn)? {
                frequencies.push(u16::try_from(arfcn).ok()?);
            }
        }
        return Some(frequencies);
    }
    if !bit128 {
        return None;
    }
    let bit124 = reader.bit_at(4)?;
    let bit123 = reader.bit_at(5)?;
    let bit122 = reader.bit_at(6)?;
    let format = if !bit124 {
        1024
    } else if bit124 && !bit123 && !bit122 {
        512
    } else if bit124 && !bit123 && bit122 {
        256
    } else if bit124 && bit123 && !bit122 {
        128
    } else if bit124 && bit123 && bit122 {
        0 // variable bitmap sentinel
    } else {
        return None;
    };

    if format == 1024 {
        reader.bit = 5;
        let frequency_zero = reader.bits(1)? == 1;
        let values = read_range_values(&mut reader, 10, 16)?;
        let mut frequencies = Vec::new();
        if frequency_zero {
            frequencies.push(0);
        }
        for index in 1..=values.len() {
            let value = range_relative(index, &values, 1024)?;
            frequencies.push(u16::try_from(value).ok()?);
        }
        frequencies.sort_unstable();
        frequencies.dedup();
        return Some(frequencies);
    }

    // Origin ARFCN: one high bit at position 7, eight middle bits, then the
    // low bit at position 16.
    reader.bit = 7;
    let origin = reader.bits(10)?;
    if format == 0 {
        let mut frequencies = vec![u16::try_from(origin).ok()?];
        for relative in 1..=111_u32 {
            if reader.bits(1)? == 1 {
                frequencies.push(u16::try_from((origin + relative) % 1024).ok()?);
            }
        }
        frequencies.sort_unstable();
        frequencies.dedup();
        return Some(frequencies);
    }

    let (base_width, maximum) = match format {
        512 => (9, 17),
        256 => (8, 21),
        128 => (7, 28),
        _ => return None,
    };
    let values = read_range_values(&mut reader, base_width, maximum)?;
    let mut frequencies = vec![u16::try_from(origin).ok()?];
    for index in 1..=values.len() {
        let relative = range_relative(index, &values, i64::from(format))?;
        frequencies.push(u16::try_from((i64::from(origin) + relative).rem_euclid(1024)).ok()?);
    }
    frequencies.sort_unstable();
    frequencies.dedup();
    Some(frequencies)
}

fn frequency_list(bytes: &[u8], offset: usize, neighbour2: bool) -> Option<Vec<u16>> {
    let field: &[u8; 16] = bytes.get(offset..offset + 16)?.try_into().ok()?;
    let mut owned = [0_u8; 16];
    owned.copy_from_slice(field);
    decode_frequency_list(&owned, neighbour2)
}

fn parse_location_area(bytes: &[u8]) -> Option<LocationArea> {
    if bytes.len() != 5 {
        return None;
    }
    let mcc = [bytes[0] & 0x0f, bytes[0] >> 4, bytes[1] & 0x0f];
    let mnc_third = bytes[1] >> 4;
    if mcc.iter().any(|digit| *digit > 9)
        || bytes[2] & 0x0f > 9
        || bytes[2] >> 4 > 9
        || (mnc_third != 0x0f && mnc_third > 9)
    {
        return None;
    }
    let mut mnc = vec![bytes[2] & 0x0f, bytes[2] >> 4];
    if mnc_third != 0x0f {
        mnc.push(mnc_third);
    }
    Some(LocationArea {
        mcc,
        mnc,
        lac: (u16::from(bytes[3]) << 8) | u16::from(bytes[4]),
    })
}

fn parse_cell_selection(bytes: &[u8]) -> Option<CellSelection> {
    if bytes.len() != 2 {
        return None;
    }
    Some(CellSelection {
        cell_reselect_hysteresis_index: bytes[0] >> 5,
        ms_txpwr_max_cch: bytes[0] & 0x1f,
        additional_cells_indicator: bytes[1] & 0x80 != 0,
        new_establishment_cause_indicator: bytes[1] & 0x40 != 0,
        rxlev_access_min: bytes[1] & 0x3f,
    })
}

fn message_name(message_type: u8) -> Option<&'static str> {
    Some(match message_type {
        0x19 => "sibType1",
        0x1a => "sibType2",
        0x02 => "sibType2bis",
        0x03 => "sibType2ter",
        0x07 => "sibType2quater",
        0x1b => "sibType3",
        0x1c => "sibType4",
        0x18 => "sibType8",
        0x00 => "sibType13",
        0x3d => "sibType16",
        0x3e => "sibType17",
        _ => return None,
    })
}

/// Parse one 23-octet BCCH block after Fire-code and convolutional decoding.
pub(crate) fn parse_bcch(bytes: &[u8; 23]) -> Option<SystemInformation> {
    if bytes[0] & 0x03 != 1 || bytes[1] & 0x0f != 6 {
        return None;
    }
    let message_type = message_name(bytes[2])?;
    let mut message = SystemInformation {
        message_type: message_type.to_owned(),
        l2_pseudo_length: bytes[0] >> 2,
        cell_identity: None,
        location_area: None,
        cell_allocation_arfcns: Vec::new(),
        neighbour_arfcns: Vec::new(),
        ncc_permitted: None,
        control_channel_description: None,
        cell_options: None,
        cell_selection: None,
        rach_control: None,
        cbch_present: false,
    };
    match bytes[2] {
        0x19 => {
            message.cell_allocation_arfcns = frequency_list(bytes, 3, false)?;
            message.rach_control = Some(bytes.get(19..22)?.try_into().ok()?);
        }
        0x1a => {
            message.neighbour_arfcns = frequency_list(bytes, 3, false)?;
            message.ncc_permitted = Some(bytes[19]);
            message.rach_control = Some(bytes.get(20..23)?.try_into().ok()?);
        }
        0x02 => {
            message.neighbour_arfcns = frequency_list(bytes, 3, false)?;
            message.rach_control = Some(bytes.get(19..22)?.try_into().ok()?);
        }
        0x03 => {
            message.neighbour_arfcns = frequency_list(bytes, 3, true)?;
        }
        0x1b => {
            message.cell_identity = Some((u16::from(bytes[3]) << 8) | u16::from(bytes[4]));
            message.location_area = Some(parse_location_area(bytes.get(5..10)?)?);
            message.control_channel_description = Some(bytes.get(10..13)?.try_into().ok()?);
            message.cell_options = Some(CellOptions {
                dynamic_arfcn_mapping: bytes[13] & 0x80 != 0,
                power_control: bytes[13] & 0x40 != 0,
                dtx_index: (bytes[13] >> 4) & 0x03,
                radio_link_timeout: 4 * ((bytes[13] & 0x0f) + 1),
            });
            message.cell_selection = Some(parse_cell_selection(bytes.get(14..16)?)?);
            message.rach_control = Some(bytes.get(16..19)?.try_into().ok()?);
        }
        0x1c => {
            message.location_area = Some(parse_location_area(bytes.get(3..8)?)?);
            message.cell_selection = Some(parse_cell_selection(bytes.get(8..10)?)?);
            message.rach_control = Some(bytes.get(10..13)?.try_into().ok()?);
            let mut offset = 13;
            if bytes.get(offset) == Some(&0x64) {
                message.cbch_present = true;
                offset += 4;
            }
            if bytes.get(offset) == Some(&0x72) {
                // CBCH Mobile Allocation TLV; presence was already recorded.
            }
        }
        _ => {}
    }
    Some(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(message: &mut [u8; 23], pseudo_length: u8, message_type: u8) {
        message[0] = (pseudo_length << 2) | 1;
        message[1] = 6;
        message[2] = message_type;
    }

    #[test]
    fn parses_si3_global_identity() {
        let mut bytes = [0_u8; 23];
        header(&mut bytes, 18, 0x1b);
        bytes[3] = 0x12;
        bytes[4] = 0x34;
        // MCC 310, MNC 260, LAC 0x1234 in TS 24.008 nibble order.
        bytes[5] = 0x13;
        bytes[6] = 0x00;
        bytes[7] = 0x62;
        bytes[8] = 0x12;
        bytes[9] = 0x34;
        let parsed = parse_bcch(&bytes).unwrap();
        assert_eq!(parsed.message_type, "sibType3");
        assert_eq!(parsed.cell_identity, Some(0x1234));
        let lai = parsed.location_area.unwrap();
        assert_eq!(lai.mcc, [3, 1, 0]);
        assert_eq!(lai.mnc, [2, 6, 0]);
        assert_eq!(lai.lac, 0x1234);
        for (encoded, expected) in [(0, 4), (1, 8), (15, 64)] {
            bytes[13] = encoded;
            let options = parse_bcch(&bytes).unwrap().cell_options.unwrap();
            assert_eq!(options.radio_link_timeout, expected);
        }
    }

    #[test]
    fn decodes_bitmap_and_range_frequency_lists() {
        let mut bitmap = [0_u8; 16];
        bitmap[0] = 0x08; // ARFCN 124 (bit 4 of first value octet)
        bitmap[15] = 0x03; // ARFCNs 2 and 1
        assert_eq!(
            decode_frequency_list(&bitmap, false).unwrap(),
            vec![1, 2, 124]
        );

        // Range 512 with origin 100 and W(1)=1 gives {100, 101}.
        let mut range = [0_u8; 16];
        range[0] = 0x88;
        range[1] = 0x32; // origin bits 8..1 for ARFCN 100
        range[2] = 0x00;
        // W(1)=1 occupies the nine bits beginning after the origin bit.
        range[3] = 0x40;
        assert_eq!(
            decode_frequency_list(&range, false).unwrap(),
            vec![100, 101]
        );
    }

    #[test]
    fn rejects_wrong_protocol_and_unknown_type() {
        let mut bytes = [0_u8; 23];
        header(&mut bytes, 18, 0x1b);
        bytes[1] = 0;
        assert!(parse_bcch(&bytes).is_none());
        let mut bytes = [0_u8; 23];
        header(&mut bytes, 18, 0x55);
        assert!(parse_bcch(&bytes).is_none());
    }
}
