//! Frequency intervals and coverage checks for a completed visit.

use std::{ops::Range, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::{CENTER_GUARD_HZ, Error, MAX_DWELL_MS, MAX_REQUESTED_BANDS, USABLE_HALF_SPAN_HZ};

/// Half-open hertz bounds as stored in a sweep receipt.
///
/// Observed spans describe the instrument geometry. Requested spans additionally
/// require positive, strictly ordered bounds, checked by [`Band::new`] and
/// [`validate_requested_bands`].
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
pub struct Band {
    /// Inclusive lower frequency in hertz.
    pub lower_hz: u64,
    /// Exclusive upper frequency in hertz.
    pub upper_hz: u64,
}

impl Band {
    /// Construct a positive, nonempty requested interval.
    ///
    /// # Errors
    /// Returns [`Error::InvalidBand`] for a zero lower bound or an empty range.
    pub fn new(lower_hz: u64, upper_hz: u64) -> Result<Self, Error> {
        let band = Self { lower_hz, upper_hz };
        if band.is_valid_request() {
            Ok(band)
        } else {
            Err(Error::InvalidBand)
        }
    }

    /// Return the half-open range in hertz.
    pub fn bounds(self) -> Range<u64> {
        self.lower_hz..self.upper_hz
    }

    /// Whether this wire interval satisfies the constraints for a requested band.
    pub fn is_valid_request(self) -> bool {
        self.lower_hz > 0 && self.lower_hz < self.upper_hz
    }

    /// Whether this span contains the entire nonempty half-open interval.
    pub fn contains_interval(self, lower_hz: u64, upper_hz: u64) -> bool {
        self.lower_hz <= lower_hz && lower_hz < upper_hz && upper_hz <= self.upper_hz
    }

    /// Whether one observed span covers the complete interval.
    pub fn is_covered_by(self, spans: impl IntoIterator<Item = Self>) -> bool {
        spans
            .into_iter()
            .any(|span| span.contains_interval(self.lower_hz, self.upper_hz))
    }
}

impl FromStr for Band {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Error> {
        let (lower, upper) = value.split_once(':').ok_or(Error::InvalidBand)?;
        Self::new(
            lower.parse().map_err(|_| Error::InvalidBand)?,
            upper.parse().map_err(|_| Error::InvalidBand)?,
        )
    }
}

/// Minimum duration required for one complete observed band.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct BandDwell {
    /// Half-open requested interval.
    #[serde(flatten)]
    pub band: Band,
    /// Minimum saved duration in milliseconds.
    pub minimum_dwell_ms: u64,
}

/// Produce the two observed passbands around a stock 20 MSps tuner center.
/// A nonzero margin removes the possible readback displacement from both edges.
/// When the margin consumes all usable bandwidth, both returned spans are empty.
pub fn observed_bands(center_hz: u64, margin_hz: u64) -> [Band; 2] {
    let outer = USABLE_HALF_SPAN_HZ.saturating_sub(margin_hz);
    let inner = CENTER_GUARD_HZ.saturating_add(margin_hz).min(outer);
    [
        Band {
            lower_hz: center_hz.saturating_sub(outer),
            upper_hz: center_hz.saturating_sub(inner),
        },
        Band {
            lower_hz: center_hz.saturating_add(inner),
            upper_hz: center_hz.saturating_add(outer),
        },
    ]
}

/// Whether the union of observed spans covers the complete half-open range.
pub fn covers(lower_hz: u64, upper_hz: u64, bands: impl IntoIterator<Item = Band>) -> bool {
    if lower_hz >= upper_hz {
        return false;
    }
    let mut bands: Vec<_> = bands.into_iter().collect();
    bands.sort_unstable_by_key(|band| band.lower_hz);
    let mut covered_to = lower_hz;
    for band in bands {
        if band.lower_hz > covered_to {
            break;
        }
        covered_to = covered_to.max(band.upper_hz);
        if covered_to >= upper_hz {
            return true;
        }
    }
    false
}

/// Check canonical sparse-band ordering, count and bounds.
///
/// # Errors
/// Returns [`Error::BandList`] for invalid, duplicate or unsorted intervals.
pub fn validate_requested_bands(requested: &[Band]) -> Result<(), Error> {
    if (1..=MAX_REQUESTED_BANDS).contains(&requested.len())
        && requested.iter().all(|band| band.is_valid_request())
        && requested.is_sorted_by(|a, b| a < b)
    {
        Ok(())
    } else {
        Err(Error::BandList)
    }
}

pub(super) fn minimum(band: Band, overrides: &[BandDwell], default_ms: u64) -> u64 {
    overrides
        .binary_search_by_key(&band, |dwell| dwell.band)
        .map_or(default_ms, |i| overrides[i].minimum_dwell_ms)
}

/// Verify one complete receiving span and its minimum dwell for each requested band.
///
/// # Errors
/// Returns an error on an invalid or unknown duration override or missing coverage.
pub fn verify_band_dwells(
    requested: &[Band],
    overrides: &[BandDwell],
    default_ms: u64,
    dwells: impl Iterator<Item = ([Band; 2], u64)> + Clone,
) -> Result<(), Error> {
    validate_requested_bands(requested)?;
    if !(1..=MAX_DWELL_MS).contains(&default_ms) {
        return Err(Error::Dwell);
    }
    if !overrides.is_sorted_by(|a, b| a.band < b.band)
        || !overrides.iter().all(|requirement| {
            (1..=MAX_DWELL_MS).contains(&requirement.minimum_dwell_ms)
                && requirement.minimum_dwell_ms != default_ms
                && requested.binary_search(&requirement.band).is_ok()
        })
    {
        return Err(Error::Overrides);
    }
    for &band in requested {
        verify_band_dwell(band, minimum(band, overrides, default_ms), dwells.clone())?;
    }
    Ok(())
}

/// Require the whole band to lie in a single guarded span for its minimum dwell.
///
/// # Errors
/// Returns an error for invalid request bounds or duration, or [`Error::BandCoverage`]
/// if none of the supplied visits qualify.
pub fn verify_band_dwell(
    band: Band,
    minimum_ms: u64,
    mut dwells: impl Iterator<Item = ([Band; 2], u64)>,
) -> Result<(), Error> {
    if !band.is_valid_request() {
        return Err(Error::InvalidBand);
    }
    if !(1..=MAX_DWELL_MS).contains(&minimum_ms) {
        return Err(Error::Dwell);
    }
    if dwells.any(|(spans, dwell)| dwell >= minimum_ms && band.is_covered_by(spans)) {
        Ok(())
    } else {
        Err(Error::BandCoverage {
            lower_hz: band.lower_hz,
            upper_hz: band.upper_hz,
            minimum_ms,
        })
    }
}

/// Return the GSCN for a frequency on the global synchronization raster.
/// Implements the two FR1 segments of [TS 38.104 table 5.4.3.1-1][raster] through
/// the receiver's upper tuning limit. Off-raster frequencies return `None`.
///
/// ```
/// use bladerf_sweep::nr_gscn;
///
/// assert_eq!(nr_gscn(3_000_000_000), Some(7499));
/// assert_eq!(nr_gscn(3_000_000_001), None);
/// ```
///
/// [raster]: https://www.etsi.org/deliver/etsi_ts/138100_138199/138104/16.20.00_60/ts_138104v162000p.pdf
pub fn nr_gscn(ss_ref_hz: u64) -> Option<u32> {
    if ss_ref_hz < 3_000_000_000 {
        let block_hz = 1_200_000;
        let n = u32::try_from(ss_ref_hz / block_hz).ok()?;
        let index = match ss_ref_hz % block_hz {
            50_000 => 0,
            150_000 => 1,
            250_000 => 2,
            _ => return None,
        };
        (1..=2499).contains(&n).then(|| 3 * n - 1 + index)
    } else {
        let delta_hz = ss_ref_hz.checked_sub(3_000_000_000)?;
        if !delta_hz.is_multiple_of(1_440_000) {
            return None;
        }
        let n = u32::try_from(delta_hz / 1_440_000).ok()?;
        (n <= 14_756 && ss_ref_hz <= crate::MAX_CENTER_HZ).then(|| 7499 + n)
    }
}
