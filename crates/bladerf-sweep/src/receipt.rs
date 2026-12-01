//! Common wire fields and admission checks for a completed stock-image sweep.

use serde::{Deserialize, Serialize};

use crate::{
    Band, CENTER_TOLERANCE_HZ, Error, MAX_CENTER_HZ, MAX_DWELL_MS, MIN_CENTER_HZ,
    RequestedSpectrum, SweepRequest, Visit, observed_bands,
};

/// Number of complex samples per second in a stock sweep recording.
pub const SAMPLE_RATE_HZ: u64 = 20_000_000;
/// Maximum number of recorded visits per pass, including repeated centers.
pub const MAX_TUNES_PER_PASS: usize = 500;

/// Acquisition geometry recorded for one visit in a completed sweep receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedVisit {
    /// Direct child directory containing the IQ and its acquisition sidecar.
    pub directory: String,
    /// Tuner frequency requested for this visit.
    pub requested_center_hz: u64,
    /// Actual tuner readback for the saved samples.
    pub observed_center_hz: u64,
    /// Two usable frequency spans on either side of the DC guard.
    pub observed_bands: [Band; 2],
    /// Per-visit override of the pass's default dwell duration.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dwell_ms: Option<u64>,
}

/// A terminal pass whose recorded visit geometry disagrees with its request.
#[derive(Debug, thiserror::Error)]
pub enum PassError {
    /// Tune count or default dwell falls outside the capture limits.
    #[error("invalid sweep tune count or dwell duration")]
    Bounds,
    /// Ordered visits differ from the explicit schedule.
    #[error("sweep visit order differs from the requested tune centers")]
    Schedule,
    /// An unscheduled pass repeats a center or visits it out of order.
    #[error("sweep requested centers must be strictly increasing")]
    Order,
    /// The recorded directory does not name the expected direct child.
    #[error("unexpected sweep tune directory at index {0}")]
    Directory(usize),
    /// A readback disagrees with a requested center or the tuning limits.
    #[error("invalid requested or observed center at {0}")]
    Center(String),
    /// A recorded span differs from the usable bandwidth at the readback.
    #[error("invalid observed band geometry at {0}")]
    Bands(String),
    /// A visit has a zero or excessive dwell duration.
    #[error("invalid sweep dwell duration at {0}")]
    Dwell(String),
    /// The sum of all recorded visit extents disagrees with the pass total.
    #[error("sweep IQ bytes differ from the sum of its tune extents")]
    Extent,
    /// The actual visits do not fulfill the requested spectrum.
    #[error(transparent)]
    Request(#[from] Error),
}

impl RecordedVisit {
    /// Resolve the per-visit duration against the pass default.
    pub fn visit(&self, default_dwell_ms: u64) -> Visit {
        Visit {
            requested_center_hz: self.requested_center_hz,
            observed_center_hz: self.observed_center_hz,
            dwell_ms: self.dwell_ms.unwrap_or(default_dwell_ms),
        }
    }

    /// Return the recorded number of stock-rate complex samples.
    ///
    /// # Errors
    /// Returns an error when the effective duration is outside the capture limits.
    pub fn samples(&self, default_dwell_ms: u64) -> Result<u64, PassError> {
        let duration = self.dwell_ms.unwrap_or(default_dwell_ms);
        if !(1..=MAX_DWELL_MS).contains(&duration) {
            return Err(PassError::Dwell(self.directory.clone()));
        }
        Ok(duration * (SAMPLE_RATE_HZ / 1_000))
    }

    fn validate(&self, index: usize) -> Result<(), PassError> {
        if self.directory != format!("tune-{:04}", index + 1) {
            return Err(PassError::Directory(index));
        }
        if !(MIN_CENTER_HZ..=MAX_CENTER_HZ).contains(&self.requested_center_hz)
            || self.observed_center_hz.abs_diff(self.requested_center_hz) > CENTER_TOLERANCE_HZ
        {
            return Err(PassError::Center(self.directory.clone()));
        }
        if self.observed_bands != observed_bands(self.observed_center_hz, 0) {
            return Err(PassError::Bands(self.directory.clone()));
        }
        Ok(())
    }
}

impl SweepRequest {
    /// Admit the ordered visits and total SC16 Q11 byte extent of a saved pass.
    ///
    /// A pass with an explicit schedule may revisit a frequency. Otherwise its
    /// centers must be strictly increasing. Consumers also check their own file
    /// identities, acquisition sidecars and timing evidence before decoding.
    ///
    /// # Errors
    /// Returns an error for invalid visit geometry, schedule, byte extent or
    /// requested spectrum.
    pub fn admit_pass<'a>(
        &self,
        default_dwell_ms: u64,
        iq_bytes: u64,
        expected_centers: Option<&[u64]>,
        records: impl ExactSizeIterator<Item = &'a RecordedVisit> + Clone,
    ) -> Result<RequestedSpectrum, PassError> {
        if !(1..=MAX_TUNES_PER_PASS).contains(&records.len())
            || !(1..=MAX_DWELL_MS).contains(&default_dwell_ms)
        {
            return Err(PassError::Bounds);
        }
        let centers = records.clone().map(|record| record.requested_center_hz);
        if let Some(expected) = expected_centers {
            if !centers.eq(expected.iter().copied()) {
                return Err(PassError::Schedule);
            }
        } else if !centers.is_sorted_by(|left, right| left < right) {
            return Err(PassError::Order);
        }
        // Both record count and duration are bounded before accumulating bytes.
        let mut total_bytes = 0;
        for (index, record) in records.clone().enumerate() {
            record.validate(index)?;
            total_bytes += record.samples(default_dwell_ms)? * 4;
        }
        if total_bytes != iq_bytes {
            return Err(PassError::Extent);
        }
        Ok(self.admit(
            default_dwell_ms,
            records.map(|record| record.visit(default_dwell_ms)),
        )?)
    }
}
