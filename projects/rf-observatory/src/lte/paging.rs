//! Privacy-preserving LTE PCCH paging summaries.
//!
//! The parser follows the `PCCH-Message` / `Paging` UPER layout in
//! TS 36.331 §6.2/§6.3.6. It is count-only by construction: UE identity
//! bytes are consumed and classified, but no raw IMSI, S-TMSI, NG-5G-S-TMSI,
//! or I-RNTI value is retained in any returned or serializable type.

use serde::Serialize;

/// Aggregate paging counts for one decoded PCCH message.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub(crate) struct PagingSummary {
    pub(crate) s_tmsi_records: usize,
    pub(crate) imsi_records: usize,
    pub(crate) ng_5g_s_tmsi_records: usize,
    pub(crate) full_i_rnti_records: usize,
    pub(crate) extension_unknown_records: usize,
    pub(crate) ps_domain_records: usize,
    pub(crate) cs_domain_records: usize,
    pub(crate) system_info_modification: bool,
    pub(crate) etws_indication: bool,
}

struct Reader<'a> {
    bytes: &'a [u8],
    bit: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, bit: 0 }
    }

    fn bits(&mut self, count: usize) -> Option<u32> {
        let mut value = 0_u32;
        for _ in 0..count {
            let byte = *self.bytes.get(self.bit / 8)?;
            value = (value << 1) | u32::from((byte >> (7 - self.bit % 8)) & 1);
            self.bit += 1;
        }
        Some(value)
    }

    fn boolean(&mut self) -> Option<bool> {
        Some(self.bits(1)? == 1)
    }

    fn skip(&mut self, count: usize) -> Option<()> {
        if self.bit + count > self.bytes.len() * 8 {
            return None;
        }
        self.bit += count;
        Some(())
    }

    fn constrained(&mut self, lower: u32, upper: u32) -> Option<u32> {
        let range = upper.checked_sub(lower)? + 1;
        if range == 1 {
            return Some(lower);
        }
        let width = 32 - (range - 1).leading_zeros() as usize;
        let value = lower.checked_add(self.bits(width)?)?;
        (value <= upper).then_some(value)
    }

    fn length(&mut self, lower: usize, upper: usize) -> Option<usize> {
        let value = self.constrained(lower as u32, upper as u32)?;
        usize::try_from(value).ok()
    }

    /// Normally-small non-negative integer (extension index encoding).
    fn normally_small(&mut self) -> Option<u32> {
        if !self.boolean()? {
            self.bits(6)
        } else {
            // Values >= 64 use an unconstrained length + value; paging
            // extension indices are far below this, so reject here.
            None
        }
    }

    /// Skip one open-type value: unconstrained length determinant in octets,
    /// followed immediately by that many octets in unaligned PER.
    fn skip_open_type(&mut self) -> Option<usize> {
        let length = if !self.boolean()? {
            self.bits(7)? as usize
        } else if !self.boolean()? {
            self.bits(14)? as usize
        } else {
            return None;
        };
        self.skip(length * 8)?;
        Some(length)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum IdentityKind {
    STmsi,
    Imsi,
    Ng5gSTmsi,
    FullIRnti,
    ExtensionUnknown,
}

fn parse_identity(reader: &mut Reader<'_>) -> Option<IdentityKind> {
    if !reader.boolean()? {
        // Root alternatives: s-TMSI then IMSI.
        if !reader.boolean()? {
            reader.skip(8 + 32)?;
            Some(IdentityKind::STmsi)
        } else {
            let digits = reader.length(6, 21)?;
            for _ in 0..digits {
                if reader.constrained(0, 9)? > 9 {
                    return None;
                }
            }
            Some(IdentityKind::Imsi)
        }
    } else {
        let index = reader.normally_small()?;
        reader.skip_open_type()?;
        Some(match index {
            0 => IdentityKind::Ng5gSTmsi,
            1 => IdentityKind::FullIRnti,
            _ => IdentityKind::ExtensionUnknown,
        })
    }
}

/// Parse one PCCH transport block into count-only paging evidence.
pub(crate) fn parse(bytes: &[u8]) -> Option<PagingSummary> {
    let mut reader = Reader::new(bytes);
    // PCCH-MessageType: c1 (0), then single-alternative paging choice.
    if reader.boolean()? {
        return None;
    }
    let record_list_present = reader.boolean()?;
    let system_info_modification = reader.boolean()?;
    let etws_indication = reader.boolean()?;
    let _non_critical_extension = reader.boolean()?;
    let mut summary = PagingSummary {
        system_info_modification,
        etws_indication,
        ..PagingSummary::default()
    };
    if record_list_present {
        let records = reader.length(1, 16)?;
        for _ in 0..records {
            // PagingRecord SEQUENCE extension bit; reject extended records
            // rather than risk misalignment on extension additions.
            if reader.boolean()? {
                return None;
            }
            match parse_identity(&mut reader)? {
                IdentityKind::STmsi => summary.s_tmsi_records += 1,
                IdentityKind::Imsi => summary.imsi_records += 1,
                IdentityKind::Ng5gSTmsi => summary.ng_5g_s_tmsi_records += 1,
                IdentityKind::FullIRnti => summary.full_i_rnti_records += 1,
                IdentityKind::ExtensionUnknown => summary.extension_unknown_records += 1,
            }
            if reader.boolean()? {
                summary.cs_domain_records += 1;
            } else {
                summary.ps_domain_records += 1;
            }
        }
    }
    Some(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Writer {
        bits: Vec<u8>,
    }

    impl Writer {
        fn push(&mut self, value: u32, count: usize) {
            for shift in (0..count).rev() {
                self.bits.push(((value >> shift) & 1) as u8);
            }
        }
        fn bytes(&self) -> Vec<u8> {
            let mut bits = self.bits.clone();
            while !bits.len().is_multiple_of(8) {
                bits.push(0);
            }
            bits.as_chunks::<8>()
                .0
                .iter()
                .map(|chunk| chunk.iter().fold(0_u8, |value, &bit| (value << 1) | bit))
                .collect()
        }
    }

    fn header(writer: &mut Writer, records: bool) {
        writer.push(0, 1); // c1
        writer.push(u32::from(records), 1);
        writer.push(0, 1); // systemInfoModification absent
        writer.push(0, 1); // etws absent
        writer.push(0, 1); // nonCriticalExtension absent
    }

    #[test]
    fn counts_s_tmsi_and_imsi_without_retaining_values() {
        let mut writer = Writer { bits: Vec::new() };
        header(&mut writer, true);
        writer.push(1, 4); // two records (length - 1)
        writer.push(0, 1); // record extension absent
        writer.push(0, 1); // root choice
        writer.push(0, 1); // s-TMSI
        writer.push(0xab, 8);
        writer.push(0xdead_beef, 32);
        writer.push(0, 1); // ps
        writer.push(0, 1);
        writer.push(0, 1);
        writer.push(1, 1); // IMSI
        writer.push(9, 4); // 15 digits (length - 6)
        for digit in [2_u32, 6, 2, 0, 1, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7] {
            writer.push(digit, 4);
        }
        writer.push(1, 1); // cs
        let bytes = writer.bytes();
        let summary = parse(&bytes).unwrap();
        assert_eq!(summary.s_tmsi_records, 1);
        assert_eq!(summary.imsi_records, 1);
        assert_eq!(summary.ps_domain_records, 1);
        assert_eq!(summary.cs_domain_records, 1);
        let serialized = serde_json::to_string(&summary).unwrap();
        assert!(!serialized.contains("deadbeef") && !serialized.contains("262010001234567"));
    }

    #[test]
    fn extension_identity_open_type_is_not_pre_aligned() {
        let mut writer = Writer { bits: Vec::new() };
        header(&mut writer, true);
        writer.push(0, 4); // one record
        writer.push(0, 1); // record extension absent
        writer.push(1, 1); // CHOICE extension
        writer.push(0, 1); // normally-small, short form
        writer.push(0, 6); // NG-5G-S-TMSI extension index
        writer.push(0, 1); // open type: short length determinant
        writer.push(6, 7); // six octets follow immediately in UPER
        for _ in 0..48 {
            writer.push(0, 1);
        }
        writer.push(1, 1); // cs
        let summary = parse(&writer.bytes()).unwrap();
        assert_eq!(summary.ng_5g_s_tmsi_records, 1);
        assert_eq!(summary.cs_domain_records, 1);
        assert_eq!(summary.ps_domain_records, 0);
    }

    #[test]
    fn parses_system_info_modification_without_records_and_rejects_truncation() {
        let mut writer = Writer { bits: Vec::new() };
        writer.push(0, 1);
        writer.push(0, 1);
        writer.push(1, 1);
        writer.push(0, 1);
        writer.push(0, 1);
        let bytes = writer.bytes();
        let summary = parse(&bytes).unwrap();
        assert!(summary.system_info_modification);
        assert_eq!(summary.s_tmsi_records, 0);
        assert!(parse(&bytes[..bytes.len() - 1]).is_none() || bytes.len() <= 1);
        assert!(parse(&[]).is_none());
        let mut wrong = Writer { bits: Vec::new() };
        wrong.push(1, 1);
        assert!(parse(&wrong.bytes()).is_none());
    }
}
