//! NR MAC random-access response metadata parsing.
//!
//! The format follows TS 38.321 §6.1.5/§6.2.3. Temporary C-RNTI values and
//! UL grants are consumed but never retained; only preamble indices and
//! coarse timing-advance distance bins are reported.

use serde::Serialize;

/// One RAR entry reduced to non-identifying metadata.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct RarEntry {
    pub(crate) rapid: u8,
    /// One-way distance bin index; bin width is 500 m at numerology 0.
    pub(crate) distance_bin_500m: u16,
}

/// One parsed MAC RAR PDU.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct RarSummary {
    pub(crate) backoff_indicator: Option<u8>,
    pub(crate) entries: Vec<RarEntry>,
}

/// One-way distance in metres for a 12-bit NR timing advance command.
/// `N_TA = TA * 16 * 64 / 2^mu` in Tc units; `mu` is the numerology.
pub(crate) fn ta_distance_m(timing_advance: u16, mu: u32) -> f64 {
    let tc_seconds = 1.0 / (480_000.0 * 4096.0);
    f64::from(timing_advance) * 16.0 * 64.0 / f64::from(1_u32 << mu) * tc_seconds * 299_792_458.0
        / 2.0
}

/// Parse a MAC RAR PDU (a RAPID subheader is immediately followed by its seven-octet response).
pub(crate) fn parse(bytes: &[u8], mu: u32) -> Option<RarSummary> {
    if mu > 4 {
        return None;
    }
    let mut backoff_indicator = None;
    let mut entries = Vec::new();
    let mut remaining = bytes;
    loop {
        let (&header, tail) = remaining.split_first()?;
        remaining = tail;
        if header & 0x40 == 0 {
            if header & 0x30 != 0 || backoff_indicator.is_some() || !entries.is_empty() {
                return None;
            }
            backoff_indicator = Some(header & 0x0f);
        } else {
            let (response, tail) = remaining.split_at_checked(7)?;
            remaining = tail;
            let timing_advance = (u16::from(response[0] & 0x7f) << 5) | u16::from(response[1] >> 3);
            if response[0] & 0x80 != 0 || timing_advance > 3846 {
                return None;
            }
            entries.push(RarEntry {
                rapid: header & 0x3f,
                distance_bin_500m: (ta_distance_m(timing_advance, mu) / 500.0) as u16,
            });
        }
        if header & 0x80 == 0 {
            break;
        }
    }
    Some(RarSummary {
        backoff_indicator,
        entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(ta: u16) -> [u8; 7] {
        [
            ((ta >> 5) & 0x7f) as u8,
            (((ta & 0x1f) << 3) | 0x02) as u8,
            0xbc,
            0xde,
            0xf0,
            0x12,
            0x34,
        ]
    }

    #[test]
    fn parses_backoff_and_rars_without_tc_rnti() {
        // BI subheader (E=1), RAPID 7 subheader (E=1), RAPID 10 (E=0).
        let mut bytes = vec![0x85, 0xc7];
        bytes.extend(payload(0));
        bytes.push(0x4a);
        bytes.extend(payload(3846));
        let summary = parse(&bytes, 0).unwrap();
        assert_eq!(summary.backoff_indicator, Some(5));
        assert_eq!(summary.entries.len(), 2);
        assert_eq!(summary.entries[0].rapid, 7);
        assert_eq!(summary.entries[1].rapid, 10);
        assert!(summary.entries[1].distance_bin_500m > 500);
        let serialized = serde_json::to_string(&summary).unwrap();
        assert!(!serialized.contains("4660"));
    }

    #[test]
    fn rejects_truncated_and_invalid_rars() {
        assert!(parse(&[], 0).is_none());
        assert!(parse(&[0x80], 0).is_none());
        assert!(parse(&[0x47, 0, 0], 0).is_none());
        let mut invalid = vec![0x47, 0x7f, 0xf8];
        invalid.extend([0; 5]);
        assert!(parse(&invalid, 0).is_none());
        assert!((ta_distance_m(3846, 0) - 300_000.0).abs() < 2000.0);
    }
}
