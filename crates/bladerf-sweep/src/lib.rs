//! Frequency intent and visit geometry shared by sweep capture and analysis.
//!
//! A sparse request can place the tuner outside the requested band to keep a
//! channel clear of DC. Admit the completed pass before selecting channels.
//!
//! ```
//! use bladerf_sweep::{Band, CompletedOperation, SweepRequest, Visit};
//!
//! let visit = Visit {
//!     requested_center_hz: 2_400_950_000,
//!     observed_center_hz: 2_400_950_003,
//!     dwell_ms: 40,
//! };
//! let request = SweepRequest {
//!     operation: CompletedOperation::Targeted,
//!     lower_hz: visit.requested_center_hz,
//!     upper_hz: visit.requested_center_hz + 1,
//!     requested_bands: Some(vec![Band::new(2_404_000_000, 2_406_000_000)?]),
//!     requested_band_dwells: None,
//! };
//! let spectrum = request.admit(40, [visit].into_iter())?;
//! assert!(spectrum.includes(2_405_000_000));
//! assert!(spectrum.accepts_visit(2_405_000_000, visit));
//! # Ok::<(), bladerf_sweep::Error>(())
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod geometry;
mod receipt;

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use geometry::{
    Band, BandDwell, covers, nr_gscn, observed_bands, validate_requested_bands, verify_band_dwell,
    verify_band_dwells,
};

pub use receipt::{MAX_TUNES_PER_PASS, PassError, RecordedVisit, SAMPLE_RATE_HZ};

/// Lowest supported tuner center in hertz.
pub const MIN_CENTER_HZ: u64 = 70_000_000;
/// Highest supported tuner center in hertz.
pub const MAX_CENTER_HZ: u64 = 6_000_000_000;
/// Largest accepted displacement between requested and observed tuner centers.
pub const CENTER_TOLERANCE_HZ: u64 = 10;
/// Usable half-width of a 20 MSps stock capture in hertz.
pub const USABLE_HALF_SPAN_HZ: u64 = 8_000_000;
/// Excluded half-width around the direct-conversion center in hertz.
pub const CENTER_GUARD_HZ: u64 = 100_000;
/// Maximum requested band count per pass.
pub const MAX_REQUESTED_BANDS: usize = 32;
/// Longest supported dwell in milliseconds.
pub const MAX_DWELL_MS: u64 = 10_000;

/// A rejected sweep request or its visit evidence.
#[derive(Debug, Error)]
pub enum Error {
    /// A frequency argument cannot be interpreted as two positive ordered bounds.
    #[error("band must satisfy 0 < LOWER_HZ < UPPER_HZ")]
    InvalidBand,
    /// Requested intervals violate the count, order or uniqueness contract.
    #[error(
        "requested bands must contain 1 through {MAX_REQUESTED_BANDS} strictly ordered valid intervals"
    )]
    BandList,
    /// A duration lies outside the supported range.
    #[error("sweep dwell must be 1..={MAX_DWELL_MS} milliseconds")]
    Dwell,
    /// One or more sparse band overrides is inconsistent with its request.
    #[error(
        "sweep band dwell overrides must name distinct requested bands in order with valid nondefault durations"
    )]
    Overrides,
    /// No visit provides the complete band for its requested duration.
    #[error(
        "no single dwell covers the complete requested band {lower_hz}..{upper_hz} Hz for {minimum_ms} ms"
    )]
    BandCoverage {
        /// Inclusive lower bound.
        lower_hz: u64,
        /// Exclusive upper bound.
        upper_hz: u64,
        /// Required duration in milliseconds.
        minimum_ms: u64,
    },
    /// A continuous request is outside the supported range.
    #[error("invalid requested sweep bounds")]
    Bounds,
    /// The union of observed spans has a hole in the requested interval.
    #[error("completed sweep receipt leaves a coverage gap")]
    Coverage,
    /// Declared tuning bounds disagree with the requested tuner centers.
    #[error("targeted sweep bounds differ from the requested centers")]
    Centers,
    /// The operation cannot describe the supplied sparse band or duration fields.
    #[error(
        "requested bands require a targeted sweep receipt and dwell overrides require requested bands"
    )]
    UnexpectedBands,
    /// A visit's center, readback or duration is outside the supported limits.
    #[error("invalid requested or observed visit geometry")]
    Visit,
}

/// The operation recorded by a completed capture pass.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub enum CompletedOperation {
    /// Continuous requested frequency range.
    #[serde(rename = "sequential_rf_sweep")]
    Sequential,
    /// Sparse exact centers or guarded requested bands.
    #[serde(rename = "targeted_rf_sweep")]
    Targeted,
}

/// The frequency request fields of a terminal sweep receipt.
///
/// Deserialize these fields at the wire boundary and call [`Self::admit`]
/// before using them for channel selection.
#[derive(Debug, Clone, Eq, PartialEq, Deserialize, Serialize)]
pub struct SweepRequest {
    /// Recorded pass operation.
    pub operation: CompletedOperation,
    /// Requested lower bound for a range or smallest tuner center for a sparse pass.
    pub lower_hz: u64,
    /// Exclusive range end or one hertz above the largest sparse tuner center.
    pub upper_hz: u64,
    /// Distinct sorted intervals explicitly requested in a sparse band sweep.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_bands: Option<Vec<Band>>,
    /// Nondefault dwell requirements for members of the requested band list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_band_dwells: Option<Vec<BandDwell>>,
}

/// Frequency and duration of a single completed visit.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Visit {
    /// Tuner center requested from the radio.
    pub requested_center_hz: u64,
    /// Actual center read back for the captured samples.
    pub observed_center_hz: u64,
    /// Duration of saved IQ at this tuning in milliseconds.
    pub dwell_ms: u64,
}

/// Operator intent checked against an entire pass of observed visits.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct RequestedSpectrum(Intent);

#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Intent {
    Range { band: Band },
    Centers { centers_hz: BTreeSet<u64> },
    Bands { bands: Vec<BandDwell> },
}

impl SweepRequest {
    /// Validate request bounds, visited centers, observed coverage and minimum dwells.
    ///
    /// For recorded passes, use [`Self::admit_pass`] to check the recorded
    /// order, spans and sample extents as well.
    ///
    /// # Errors
    /// Returns an error for inconsistent fields or insufficient coverage.
    pub fn admit(
        &self,
        default_dwell_ms: u64,
        visits: impl Iterator<Item = Visit> + Clone,
    ) -> Result<RequestedSpectrum, Error> {
        if !(1..=MAX_DWELL_MS).contains(&default_dwell_ms) {
            return Err(Error::Dwell);
        }
        if !visits.clone().all(|v| {
            (MIN_CENTER_HZ..=MAX_CENTER_HZ).contains(&v.requested_center_hz)
                && v.requested_center_hz.abs_diff(v.observed_center_hz) <= CENTER_TOLERANCE_HZ
                && (1..=MAX_DWELL_MS).contains(&v.dwell_ms)
        }) {
            return Err(Error::Visit);
        }
        if self.requested_band_dwells.is_some() && self.requested_bands.is_none() {
            return Err(Error::UnexpectedBands);
        }
        let dwells = visits
            .clone()
            .map(|v| (observed_bands(v.observed_center_hz, 0), v.dwell_ms));
        match self.operation {
            CompletedOperation::Sequential => {
                if self.requested_bands.is_some() {
                    return Err(Error::UnexpectedBands);
                }
                if self.lower_hz < MIN_CENTER_HZ
                    || self.upper_hz > MAX_CENTER_HZ
                    || self.lower_hz >= self.upper_hz
                {
                    return Err(Error::Bounds);
                }
                if !covers(
                    self.lower_hz,
                    self.upper_hz,
                    dwells.flat_map(|(spans, _)| spans),
                ) {
                    return Err(Error::Coverage);
                }
                Ok(RequestedSpectrum(Intent::Range {
                    band: Band::new(self.lower_hz, self.upper_hz)?,
                }))
            }
            CompletedOperation::Targeted => {
                let centers_hz: BTreeSet<_> = visits.map(|v| v.requested_center_hz).collect();
                if centers_hz.first() != Some(&self.lower_hz)
                    || centers_hz.last().map(|c| c + 1) != Some(self.upper_hz)
                {
                    return Err(Error::Centers);
                }
                let Some(bands) = &self.requested_bands else {
                    return Ok(RequestedSpectrum(Intent::Centers { centers_hz }));
                };
                if self
                    .requested_band_dwells
                    .as_ref()
                    .is_some_and(Vec::is_empty)
                {
                    return Err(Error::Overrides);
                }
                let overrides = self.requested_band_dwells.as_deref().unwrap_or_default();
                verify_band_dwells(bands, overrides, default_dwell_ms, dwells)?;
                let bands = bands
                    .iter()
                    .map(|&band| BandDwell {
                        band,
                        minimum_dwell_ms: geometry::minimum(band, overrides, default_dwell_ms),
                    })
                    .collect();
                Ok(RequestedSpectrum(Intent::Bands { bands }))
            }
        }
    }
}

impl RequestedSpectrum {
    /// Whether a protocol channel center belongs to the requested frequency selection.
    pub fn includes(&self, channel_hz: u64) -> bool {
        match &self.0 {
            Intent::Centers { centers_hz } => centers_hz.contains(&channel_hz),
            Intent::Range { band } => band.bounds().contains(&channel_hz),
            Intent::Bands { bands } => bands.iter().any(|b| b.band.bounds().contains(&channel_hz)),
        }
    }

    /// Whether this visit can serve the channel under the operator's request.
    ///
    /// Exact-center requests bind visits to their requested LO. Sparse bands
    /// require the complete containing interval and its minimum saved duration
    /// at the observed LO. Protocol-specific channel width and tuning limits
    /// are applied by the decoder's routing layer.
    pub fn accepts_visit(&self, channel_hz: u64, visit: Visit) -> bool {
        match &self.0 {
            Intent::Centers { centers_hz } => {
                centers_hz.contains(&channel_hz) && visit.requested_center_hz == channel_hz
            }
            Intent::Range { band } => band.bounds().contains(&channel_hz),
            Intent::Bands { bands } => {
                let spans = observed_bands(visit.observed_center_hz, 0);
                bands.iter().any(|b| {
                    b.band.bounds().contains(&channel_hz)
                        && visit.dwell_ms >= b.minimum_dwell_ms
                        && b.band.is_covered_by(spans)
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CENTER: u64 = 2_400_950_000;
    const CHANNEL: u64 = 2_405_000_000;

    fn visit(center_hz: u64, observed_hz: u64, dwell_ms: u64) -> Visit {
        Visit {
            requested_center_hz: center_hz,
            observed_center_hz: observed_hz,
            dwell_ms,
        }
    }

    #[test]
    fn band_scope_requires_a_qualified_visit_and_respects_half_open_edges() {
        let band = Band::new(CHANNEL - 1_000_000, CHANNEL + 1_000_000).unwrap();
        let visits = [
            visit(CENTER, CENTER - 10, 40),
            visit(CENTER, CENTER + 10, 10),
            visit(CHANNEL, CHANNEL, 40),
        ];
        let request = SweepRequest {
            operation: CompletedOperation::Targeted,
            lower_hz: CENTER,
            upper_hz: CHANNEL + 1,
            requested_bands: Some(vec![band]),
            requested_band_dwells: Some(vec![BandDwell {
                band,
                minimum_dwell_ms: 40,
            }]),
        };
        let scope = request.admit(10, visits.into_iter()).unwrap();
        assert!(scope.includes(band.lower_hz));
        assert!(!scope.includes(band.upper_hz));
        assert!(scope.accepts_visit(CHANNEL, visits[0]));
        assert!(!scope.accepts_visit(CHANNEL, visits[1]));
        assert!(!scope.accepts_visit(CHANNEL, visits[2]));
        assert!(!scope.accepts_visit(band.upper_hz, visits[0]));
        let err = request.admit(10, visits[1..].iter().copied()).unwrap_err();
        assert!(matches!(err, Error::BandCoverage { minimum_ms: 40, .. }));
    }

    #[test]
    fn mixing_uncovered_and_covered_bands_rejects_the_pass() {
        let request = SweepRequest {
            operation: CompletedOperation::Targeted,
            lower_hz: CENTER,
            upper_hz: CENTER + 1,
            requested_bands: Some(vec![
                Band::new(CENTER - 1, CENTER + 1).unwrap(),
                Band::new(CHANNEL - 50_000, CHANNEL + 50_000).unwrap(),
            ]),
            requested_band_dwells: None,
        };
        assert!(matches!(
            request.admit(40, [visit(CENTER, CENTER + 10, 40)].into_iter()),
            Err(Error::BandCoverage { .. })
        ));
    }
}
