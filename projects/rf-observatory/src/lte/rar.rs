//! MAC random-access response metadata parsing.
//!
//! The subheader/payload layout follows TS 36.321 §6.1.5/§6.2.2. Temporary
//! C-RNTI values and raw UL grants are consumed but never retained; only
//! preamble indices and coarse timing-advance distance bins are reported.

use serde::Serialize;

/// One MAC RAR entry reduced to non-identifying metadata.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct RarEntry {
    pub(crate) rapid: u8,
    /// One-way distance bin index; bin width is 500 m.
    pub(crate) distance_bin_500m: u16,
}

/// One parsed MAC RAR PDU.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct RarSummary {
    pub(crate) backoff_indicator: Option<u8>,
    pub(crate) entries: Vec<RarEntry>,
}

/// One-way distance in metres for an 11-bit timing advance command.
/// `N_TA = TA * 16 Ts`; one step is about 78.07 m at the speed of light.
pub(crate) fn ta_distance_m(timing_advance: u16) -> f64 {
    f64::from(timing_advance) * 16.0 * 299_792_458.0 / (2.0 * 30_720_000.0)
}

/// Parse a MAC RAR PDU (subheaders followed by fixed payloads).
pub(crate) fn parse(bytes: &[u8]) -> Option<RarSummary> {
    let mut backoff_indicator = None;
    let mut rapids = Vec::new();
    let mut position = 0;
    loop {
        let header = *bytes.get(position)?;
        position += 1;
        let extension = header & 0x80 != 0;
        if header & 0x40 != 0 {
            let rapid = header & 0x3f;
            if rapid > 63 {
                return None;
            }
            rapids.push(rapid);
        } else {
            if backoff_indicator.is_some() || !rapids.is_empty() {
                return None;
            }
            backoff_indicator = Some(header & 0x0f);
        }
        if !extension {
            break;
        }
        if position >= bytes.len() {
            return None;
        }
    }
    let payload_bytes = rapids.len() * 6;
    if bytes.len() - position < payload_bytes {
        return None;
    }
    let mut entries = Vec::with_capacity(rapids.len());
    for (index, &rapid) in rapids.iter().enumerate() {
        let payload = &bytes[position + index * 6..position + index * 6 + 6];
        let timing_advance = (u16::from(payload[0] & 0x7f) << 4) | u16::from(payload[1] >> 4);
        if timing_advance > 1282 {
            return None;
        }
        entries.push(RarEntry {
            rapid,
            distance_bin_500m: (ta_distance_m(timing_advance) / 500.0) as u16,
        });
    }
    Some(RarSummary {
        backoff_indicator,
        entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(ta: u16) -> [u8; 6] {
        [
            ((ta >> 4) & 0x7f) as u8,
            (((ta & 0xf) << 4) | 0x0a) as u8,
            0xbc,
            0xde,
            0x12,
            0x34,
        ]
    }

    #[test]
    fn parses_backoff_and_multiple_rars_without_tc_rnti() {
        let mut bytes = vec![0x85, 0xc7, 0x4a];
        bytes.extend(payload(0));
        bytes.extend(payload(1282));
        bytes.extend([0; 4]); // padding
        let summary = parse(&bytes).unwrap();
        assert_eq!(summary.backoff_indicator, Some(5));
        assert_eq!(summary.entries.len(), 2);
        assert_eq!(summary.entries[0].rapid, 7);
        assert_eq!(summary.entries[0].distance_bin_500m, 0);
        assert_eq!(summary.entries[1].rapid, 10);
        assert!(summary.entries[1].distance_bin_500m >= 200);
        let serialized = serde_json::to_string(&summary).unwrap();
        assert!(!serialized.contains("4660")); // 0x1234 TC-RNTI never retained
    }

    #[test]
    fn rejects_truncated_and_invalid_rars() {
        assert!(parse(&[]).is_none());
        assert!(parse(&[0x80]).is_none()); // unterminated E chain
        assert!(parse(&[0x47, 0, 0]).is_none()); // truncated payload
        let mut invalid_ta = vec![0x47];
        invalid_ta.extend(payload(2000));
        assert!(parse(&invalid_ta).is_none());
        assert!((ta_distance_m(1282) - 100_091.0).abs() < 5.0);
    }
}
