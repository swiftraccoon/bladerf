//! NR FR1 operating-band and global channel-number lookup.
//!
//! The operating ranges follow 3GPP TS 38.101-1 §5.2, Table 5.2-1. The
//! global frequency raster follows TS 38.101-1 §5.4.2. A frequency can belong
//! to several operating bands, so lookup returns every candidate.

use serde::Serialize;

/// Duplex mode separating downlink and uplink spectrum.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Duplex {
    /// Frequency-division duplex with paired downlink and uplink ranges.
    Fdd,
    /// Time-division duplex using one range in both directions.
    Tdd,
}

/// Channel context for one NR synchronization-reference frequency.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct FrequencyContext {
    /// NR operating-band number.
    pub(crate) band: u16,
    /// Duplex mode used by the operating band.
    pub(crate) duplex: Duplex,
    /// Inclusive lower edge of the operating-band downlink range.
    pub(crate) downlink_band_low_hz: u64,
    /// Exclusive upper edge of the operating-band downlink range.
    pub(crate) downlink_band_high_hz: u64,
    /// Inclusive lower edge of the operating-band uplink range.
    pub(crate) uplink_band_low_hz: u64,
    /// Exclusive upper edge of the operating-band uplink range.
    pub(crate) uplink_band_high_hz: u64,
    /// Global NR-ARFCN of the synchronization-reference frequency.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ss_ref_nr_arfcn: Option<u32>,
    /// Global synchronization channel number when on the SS raster.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) gscn: Option<u32>,
}

#[derive(Clone, Copy)]
struct BandSpec {
    band: u16,
    duplex: Duplex,
    uplink_low_hz: u64,
    uplink_high_hz: u64,
    downlink_low_hz: u64,
    downlink_high_hz: u64,
}

const fn mhz(value: u64) -> u64 {
    value * 1_000_000
}

const fn fdd(
    band: u16,
    uplink_low_hz: u64,
    uplink_high_hz: u64,
    downlink_low_hz: u64,
    downlink_high_hz: u64,
) -> BandSpec {
    BandSpec {
        band,
        duplex: Duplex::Fdd,
        uplink_low_hz,
        uplink_high_hz,
        downlink_low_hz,
        downlink_high_hz,
    }
}

const fn tdd(band: u16, low_hz: u64, high_hz: u64) -> BandSpec {
    BandSpec {
        band,
        duplex: Duplex::Tdd,
        uplink_low_hz: low_hz,
        uplink_high_hz: high_hz,
        downlink_low_hz: low_hz,
        downlink_high_hz: high_hz,
    }
}

const BANDS: &[BandSpec] = &[
    fdd(1, mhz(1920), mhz(1980), mhz(2110), mhz(2170)),
    fdd(2, mhz(1850), mhz(1910), mhz(1930), mhz(1990)),
    fdd(3, mhz(1710), mhz(1785), mhz(1805), mhz(1880)),
    fdd(5, mhz(824), mhz(849), mhz(869), mhz(894)),
    fdd(7, mhz(2500), mhz(2570), mhz(2620), mhz(2690)),
    fdd(12, mhz(699), mhz(716), mhz(729), mhz(746)),
    fdd(20, mhz(832), mhz(862), mhz(791), mhz(821)),
    fdd(25, mhz(1850), mhz(1915), mhz(1930), mhz(1995)),
    fdd(28, mhz(703), mhz(748), mhz(758), mhz(803)),
    tdd(38, mhz(2570), mhz(2620)),
    tdd(40, mhz(2300), mhz(2400)),
    tdd(41, mhz(2496), mhz(2690)),
    tdd(48, mhz(3550), mhz(3700)),
    fdd(66, mhz(1710), mhz(1780), mhz(2110), mhz(2200)),
    fdd(71, mhz(663), mhz(698), mhz(617), mhz(652)),
    tdd(77, mhz(3300), mhz(4200)),
    tdd(78, mhz(3300), mhz(3800)),
];

/// Return every included FR1 band containing a downlink SS reference.
///
/// The NR-ARFCN describes the synchronization-reference frequency itself; it
/// is not a substitute for the carrier Point A learned from SIB1.
pub(crate) fn ss_frequency_contexts(ss_ref_hz: u64) -> Vec<FrequencyContext> {
    let ss_ref_nr_arfcn = nr_arfcn(ss_ref_hz);
    let gscn = gscn(ss_ref_hz);
    BANDS
        .iter()
        .filter(|spec| (spec.downlink_low_hz..spec.downlink_high_hz).contains(&ss_ref_hz))
        .map(|spec| FrequencyContext {
            band: spec.band,
            duplex: spec.duplex,
            downlink_band_low_hz: spec.downlink_low_hz,
            downlink_band_high_hz: spec.downlink_high_hz,
            uplink_band_low_hz: spec.uplink_low_hz,
            uplink_band_high_hz: spec.uplink_high_hz,
            ss_ref_nr_arfcn,
            gscn,
        })
        .collect()
}

/// Convert a frequency on the global NR raster to NR-ARFCN.
///
/// Only the receiver-supported range below 6 GHz plus its endpoint is
/// represented. Frequencies between global raster points return `None`.
pub(crate) fn nr_arfcn(frequency_hz: u64) -> Option<u32> {
    if frequency_hz < mhz(3000) {
        frequency_hz
            .is_multiple_of(5_000)
            .then(|| u32::try_from(frequency_hz / 5_000).ok())?
    } else if frequency_hz <= mhz(6000) {
        let delta_hz = frequency_hz - mhz(3000);
        delta_hz
            .is_multiple_of(15_000)
            .then(|| 600_000_u32.checked_add(u32::try_from(delta_hz / 15_000).ok()?))?
    } else {
        None
    }
}

/// Convert a supported global NR-ARFCN to its frequency in hertz.
#[cfg(test)]
pub(crate) fn nr_arfcn_hz(nr_arfcn: u32) -> Option<u64> {
    match nr_arfcn {
        0..=599_999 => Some(u64::from(nr_arfcn) * 5_000),
        600_000..=800_000 => Some(mhz(3000) + u64::from(nr_arfcn - 600_000) * 15_000),
        _ => None,
    }
}

pub(crate) use bladerf_sweep::nr_gscn as gscn;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_n71_ss_reference_and_channel_numbers() {
        assert_eq!(nr_arfcn(631_350_000), Some(126_270));
        assert_eq!(nr_arfcn_hz(126_270), Some(631_350_000));
        assert_eq!(
            ss_frequency_contexts(631_350_000),
            [FrequencyContext {
                band: 71,
                duplex: Duplex::Fdd,
                downlink_band_low_hz: 617_000_000,
                downlink_band_high_hz: 652_000_000,
                uplink_band_low_hz: 663_000_000,
                uplink_band_high_hz: 698_000_000,
                ss_ref_nr_arfcn: Some(126_270),
                gscn: Some(1578),
            }]
        );
    }

    #[test]
    fn preserves_overlaps_and_rejects_off_raster_frequencies() {
        let bands: Vec<_> = ss_frequency_contexts(3_600_000_000)
            .iter()
            .map(|context| context.band)
            .collect();
        assert_eq!(bands, [48, 77, 78]);
        assert_eq!(nr_arfcn(3_600_000_000), Some(640_000));
        assert_eq!(nr_arfcn(631_350_001), None);
        assert_eq!(gscn(631_350_001), None);
        assert_eq!(gscn(3_000_000_000), Some(7499));
        assert_eq!(gscn(3_001_440_000), Some(7500));
    }

    #[test]
    fn respects_supported_global_raster_bounds() {
        assert_eq!(nr_arfcn(5_999_995_000), None);
        assert_eq!(nr_arfcn(6_000_000_000), Some(800_000));
        assert_eq!(nr_arfcn_hz(800_000), Some(6_000_000_000));
        assert_eq!(nr_arfcn_hz(800_001), None);
    }
}
