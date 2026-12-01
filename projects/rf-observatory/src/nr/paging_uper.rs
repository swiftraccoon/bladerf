//! Privacy-preserving NR PCCH paging summaries.
//!
//! Follows `PCCH-Message` / `Paging` in TS 38.331. Count-only by
//! construction: UE identity bits are consumed and classified, but no raw
//! NG-5G-S-TMSI or fullI-RNTI value is retained in any returned type.

use super::sib1_uper::Reader;
use serde::Serialize;

/// Aggregate paging counts for one decoded PCCH message.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub(crate) struct PagingSummary {
    pub(crate) ng_5g_s_tmsi_records: usize,
    pub(crate) full_i_rnti_records: usize,
}

/// Parse one PCCH transport block into count-only paging evidence.
pub(crate) fn parse(bytes: &[u8]) -> Option<PagingSummary> {
    let mut reader = Reader::new(bytes);
    // PCCH-MessageType.c1.paging has two nested root CHOICE discriminants.
    if reader.bits(2)? != 0 {
        return None;
    }
    // Paging is a root SEQUENCE with three optional fields.
    let record_list_present = reader.boolean()?;
    let _late_non_critical_extension = reader.boolean()?;
    let _non_critical_extension = reader.boolean()?;
    let mut summary = PagingSummary::default();
    if record_list_present {
        let records = reader.length(1, 32)?;
        for _ in 0..records {
            // The optional single-valued accessType consumes only a presence bit.
            let has_record_extensions = reader.boolean()?;
            let _access_type = reader.boolean()?;
            if reader.boolean()? {
                return None;
            }
            if reader.boolean()? {
                reader.skip_bits(40)?;
                summary.full_i_rnti_records += 1;
            } else {
                reader.skip_bits(48)?;
                summary.ng_5g_s_tmsi_records += 1;
            }
            reader.skip_extension_additions(has_record_extensions)?;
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

    #[test]
    fn accepts_the_seven_octet_single_full_i_rnti_record() {
        // TS 38.331 PCCH-Message.c1.paging, one root fullI-RNTI of zero.
        let bytes = [0x20, 0x04, 0, 0, 0, 0, 0];
        assert_eq!(
            parse(&bytes),
            Some(PagingSummary {
                ng_5g_s_tmsi_records: 0,
                full_i_rnti_records: 1,
            })
        );
        assert_eq!(parse(&bytes[..6]), None);
        assert_eq!(parse(&[0x40]), None); // c1.spare1
    }

    #[test]
    fn counts_both_identity_kinds_without_retaining_values() {
        let mut writer = Writer { bits: Vec::new() };
        writer.push(0, 1); // c1
        writer.push(0, 1); // paging
        writer.push(1, 1); // record list present
        writer.push(0, 1);
        writer.push(0, 1);
        writer.push(1, 5); // two records (length - 1)
        writer.push(0, 3); // root record, no accessType, root identity
        writer.push(0, 1); // ng-5G-S-TMSI
        writer.push(0xabcd, 16);
        writer.push(0x1234_5678, 32);
        writer.push(0, 3); // root record, no accessType, root identity
        writer.push(1, 1); // fullI-RNTI
        writer.push(0x89ab_cdef, 32);
        writer.push(0x5a, 8);
        let bytes = writer.bytes();
        let summary = parse(&bytes).unwrap();
        assert_eq!(summary.ng_5g_s_tmsi_records, 1);
        assert_eq!(summary.full_i_rnti_records, 1);
        let serialized = serde_json::to_string(&summary).unwrap();
        assert!(!serialized.contains("abcd") && !serialized.contains("12345678"));
        assert!(parse(&[]).is_none());
        assert!(parse(&bytes[..4]).is_none());
    }
}
