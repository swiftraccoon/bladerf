//! LTE operating-band and channel-number lookup for selected FR bands.
//!
//! The ranges and offsets follow 3GPP TS 36.101 §5.7.3, Table 5.7.3-1.
//! A frequency can belong to several operating bands. Identification from
//! frequency alone therefore returns every candidate; it does not claim that
//! a decoded cell selected a particular overlapping band.

use serde::Serialize;

/// Duplex mode separating downlink and uplink spectrum.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Duplex {
    /// Frequency-division duplex with paired downlink and uplink ranges.
    Fdd,
    /// Time-division duplex using one range in both directions.
    Tdd,
}

/// Channel context for one LTE downlink carrier-center frequency.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct FrequencyContext {
    /// E-UTRA operating-band number.
    pub(crate) band: u16,
    /// Duplex mode used by the operating band.
    pub(crate) duplex: Duplex,
    /// Downlink EARFCN for the queried center frequency.
    pub(crate) downlink_earfcn: u32,
    /// Nominal paired uplink center for FDD, or the same center for TDD.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) paired_uplink_hz: Option<u64>,
    /// EARFCN corresponding to `paired_uplink_hz`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) paired_uplink_earfcn: Option<u32>,
}

#[derive(Clone, Copy)]
struct BandSpec {
    band: u16,
    duplex: Duplex,
    downlink_low_hz: u64,
    downlink_high_hz: u64,
    downlink_offset: u32,
    uplink_low_hz: u64,
    uplink_high_hz: u64,
    uplink_offset: u32,
}

const fn mhz(value: u64) -> u64 {
    value * 1_000_000
}

const fn fdd(
    band: u16,
    downlink_low_hz: u64,
    downlink_high_hz: u64,
    downlink_offset: u32,
    uplink_low_hz: u64,
    uplink_high_hz: u64,
    uplink_offset: u32,
) -> BandSpec {
    BandSpec {
        band,
        duplex: Duplex::Fdd,
        downlink_low_hz,
        downlink_high_hz,
        downlink_offset,
        uplink_low_hz,
        uplink_high_hz,
        uplink_offset,
    }
}

const fn tdd(band: u16, low_hz: u64, high_hz: u64, offset: u32) -> BandSpec {
    BandSpec {
        band,
        duplex: Duplex::Tdd,
        downlink_low_hz: low_hz,
        downlink_high_hz: high_hz,
        downlink_offset: offset,
        uplink_low_hz: low_hz,
        uplink_high_hz: high_hz,
        uplink_offset: offset,
    }
}

const BANDS: &[BandSpec] = &[
    fdd(1, mhz(2110), mhz(2170), 0, mhz(1920), mhz(1980), 18_000),
    fdd(2, mhz(1930), mhz(1990), 600, mhz(1850), mhz(1910), 18_600),
    fdd(3, mhz(1805), mhz(1880), 1200, mhz(1710), mhz(1785), 19_200),
    fdd(4, mhz(2110), mhz(2155), 1950, mhz(1710), mhz(1755), 19_950),
    fdd(5, mhz(869), mhz(894), 2400, mhz(824), mhz(849), 20_400),
    fdd(7, mhz(2620), mhz(2690), 2750, mhz(2500), mhz(2570), 20_750),
    fdd(12, mhz(729), mhz(746), 5010, mhz(699), mhz(716), 23_010),
    fdd(13, mhz(746), mhz(756), 5180, mhz(777), mhz(787), 23_180),
    fdd(14, mhz(758), mhz(768), 5280, mhz(788), mhz(798), 23_280),
    fdd(20, mhz(791), mhz(821), 6150, mhz(832), mhz(862), 24_150),
    fdd(25, mhz(1930), mhz(1995), 8040, mhz(1850), mhz(1915), 26_040),
    fdd(26, mhz(859), mhz(894), 8690, mhz(814), mhz(849), 26_690),
    fdd(28, mhz(758), mhz(803), 9210, mhz(703), mhz(748), 27_210),
    tdd(38, mhz(2570), mhz(2620), 37_750),
    tdd(40, mhz(2300), mhz(2400), 38_650),
    tdd(41, mhz(2496), mhz(2690), 39_650),
    tdd(42, mhz(3400), mhz(3600), 41_590),
    tdd(43, mhz(3600), mhz(3800), 43_590),
    tdd(48, mhz(3550), mhz(3700), 55_240),
    // Band 66 downlink above 2180 MHz has additional operating restrictions;
    // the channel-number range itself is retained for frequency context.
    fdd(
        66,
        mhz(2110),
        mhz(2200),
        66_436,
        mhz(1710),
        mhz(1780),
        131_972,
    ),
    fdd(71, mhz(617), mhz(652), 68_586, mhz(663), mhz(698), 133_122),
];

/// Return every included operating band containing a downlink center.
///
/// The center must lie on the 100 kHz LTE raster. The returned contexts are
/// in ascending band-number order.
pub(crate) fn downlink_contexts(frequency_hz: u64) -> Vec<FrequencyContext> {
    if !frequency_hz.is_multiple_of(100_000) {
        return Vec::new();
    }
    BANDS
        .iter()
        .filter_map(|spec| {
            let downlink_earfcn = channel_number(
                frequency_hz,
                spec.downlink_low_hz,
                spec.downlink_high_hz,
                spec.downlink_offset,
            )?;
            let paired_uplink_hz = spec.uplink_low_hz + (frequency_hz - spec.downlink_low_hz);
            let paired_uplink_earfcn = channel_number(
                paired_uplink_hz,
                spec.uplink_low_hz,
                spec.uplink_high_hz,
                spec.uplink_offset,
            );
            Some(FrequencyContext {
                band: spec.band,
                duplex: spec.duplex,
                downlink_earfcn,
                paired_uplink_hz: paired_uplink_earfcn.map(|_| paired_uplink_hz),
                paired_uplink_earfcn,
            })
        })
        .collect()
}

/// Return the downlink center frequency for one included band and EARFCN.
#[cfg(test)]
pub(crate) fn downlink_hz(band: u16, earfcn: u32) -> Option<u64> {
    let spec = band_spec(band)?;
    frequency_from_channel(earfcn, spec.downlink_low_hz, spec.downlink_offset)
        .filter(|&frequency_hz| frequency_hz < spec.downlink_high_hz)
}

/// Return the uplink center frequency for one included band and EARFCN.
#[cfg(test)]
pub(crate) fn uplink_hz(band: u16, earfcn: u32) -> Option<u64> {
    let spec = band_spec(band)?;
    frequency_from_channel(earfcn, spec.uplink_low_hz, spec.uplink_offset)
        .filter(|&frequency_hz| frequency_hz < spec.uplink_high_hz)
}

#[cfg(test)]
fn band_spec(band: u16) -> Option<&'static BandSpec> {
    BANDS.iter().find(|spec| spec.band == band)
}

fn channel_number(frequency_hz: u64, low_hz: u64, high_hz: u64, offset: u32) -> Option<u32> {
    if !(low_hz..high_hz).contains(&frequency_hz) || !frequency_hz.is_multiple_of(100_000) {
        return None;
    }
    u32::try_from((frequency_hz - low_hz) / 100_000)
        .ok()?
        .checked_add(offset)
}

#[cfg(test)]
fn frequency_from_channel(earfcn: u32, low_hz: u64, offset: u32) -> Option<u64> {
    let steps = earfcn.checked_sub(offset)?;
    low_hz.checked_add(u64::from(steps) * 100_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_low_band_and_paired_uplink() {
        assert_eq!(
            downlink_contexts(751_000_000),
            [FrequencyContext {
                band: 13,
                duplex: Duplex::Fdd,
                downlink_earfcn: 5230,
                paired_uplink_hz: Some(782_000_000),
                paired_uplink_earfcn: Some(23_230),
            }]
        );
        assert_eq!(downlink_hz(13, 5230), Some(751_000_000));
        assert_eq!(uplink_hz(13, 23_230), Some(782_000_000));
    }

    #[test]
    fn preserves_overlapping_band_candidates() {
        let bands: Vec<_> = downlink_contexts(2_110_000_000)
            .iter()
            .map(|context| context.band)
            .collect();
        assert_eq!(bands, [1, 4, 66]);
    }

    #[test]
    fn handles_tdd_and_band_edges() {
        let cbrs = downlink_contexts(3_600_000_000);
        assert!(cbrs.iter().any(|context| {
            context.band == 48
                && context.duplex == Duplex::Tdd
                && context.downlink_earfcn == 55_740
                && context.paired_uplink_hz == Some(3_600_000_000)
                && context.paired_uplink_earfcn == Some(55_740)
        }));
        let supplemental = downlink_contexts(2_190_000_000);
        assert_eq!(supplemental.len(), 1);
        assert_eq!(supplemental[0].band, 66);
        assert_eq!(supplemental[0].downlink_earfcn, 67_236);
        assert_eq!(supplemental[0].paired_uplink_hz, None);
        assert_eq!(supplemental[0].paired_uplink_earfcn, None);
        assert_eq!(downlink_hz(66, 67_335), Some(2_199_900_000));
        assert_eq!(downlink_hz(66, 67_336), None);
        assert!(downlink_contexts(746_000_000).iter().all(|c| c.band != 12));
        assert!(downlink_contexts(751_000_001).is_empty());
    }
}
