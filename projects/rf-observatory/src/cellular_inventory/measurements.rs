//! Accumulate synchronization observations and differential radio-clock measurements.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct MetricStats {
    pub(super) count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) minimum: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) maximum: Option<f64>,
    pub(super) mean: f64,
    pub(super) sum_squared_deviations: f64,
}

impl MetricStats {
    pub(super) fn add(&mut self, value: f64) {
        if !value.is_finite() {
            return;
        }
        self.count += 1;
        self.minimum = Some(self.minimum.map_or(value, |current| current.min(value)));
        self.maximum = Some(self.maximum.map_or(value, |current| current.max(value)));
        let delta = value - self.mean;
        self.mean += delta / self.count as f64;
        self.sum_squared_deviations += delta * (value - self.mean);
    }

    pub(super) fn merge(&mut self, other: Self) {
        if other.count == 0 {
            return;
        }
        if self.count == 0 {
            *self = other;
            return;
        }
        let count = self.count + other.count;
        let delta = other.mean - self.mean;
        self.sum_squared_deviations += other.sum_squared_deviations
            + delta * delta * self.count as f64 * other.count as f64 / count as f64;
        self.mean += delta * other.count as f64 / count as f64;
        self.count = count;
        self.minimum = match (self.minimum, other.minimum) {
            (Some(left), Some(right)) => Some(left.min(right)),
            (left, right) => left.or(right),
        };
        self.maximum = match (self.maximum, other.maximum) {
            (Some(left), Some(right)) => Some(left.max(right)),
            (left, right) => left.or(right),
        };
    }

    pub(super) fn is_valid(&self) -> bool {
        self.mean.is_finite()
            && self.sum_squared_deviations.is_finite()
            && self.sum_squared_deviations >= 0.0
            && self.minimum.is_none_or(f64::is_finite)
            && self.maximum.is_none_or(f64::is_finite)
            && (self.count != 0 || (self.minimum.is_none() && self.maximum.is_none()))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct MeasurementHistory {
    pub(super) mean_carrier_offset_hz: MetricStats,
    pub(super) timing_drift_ppm: MetricStats,
    pub(super) strongest_sync_score: MetricStats,
    pub(super) secondary_sync_score: MetricStats,
    pub(super) differential_cfo_offset_hz: MetricStats,
    pub(super) differential_timing_drift_offset_ppm: MetricStats,
}

impl MeasurementHistory {
    pub(super) fn add(&mut self, sample: &MeasurementSample) {
        if let Some(value) = sample.mean_carrier_offset_hz {
            self.mean_carrier_offset_hz.add(value);
        }
        if let Some(value) = sample.timing_drift_ppm {
            self.timing_drift_ppm.add(value);
        }
        if let Some(value) = sample.strongest_sync_score {
            self.strongest_sync_score.add(value);
        }
        if let Some(value) = sample.secondary_sync_score {
            self.secondary_sync_score.add(value);
        }
        if let Some(differential) = sample.differential {
            self.differential_cfo_offset_hz
                .add(differential.cfo_offset_hz);
            self.differential_timing_drift_offset_ppm
                .add(differential.timing_drift_offset_ppm);
        }
    }

    pub(super) fn merge(&mut self, other: Self) {
        self.mean_carrier_offset_hz
            .merge(other.mean_carrier_offset_hz);
        self.timing_drift_ppm.merge(other.timing_drift_ppm);
        self.strongest_sync_score.merge(other.strongest_sync_score);
        self.secondary_sync_score.merge(other.secondary_sync_score);
        self.differential_cfo_offset_hz
            .merge(other.differential_cfo_offset_hz);
        self.differential_timing_drift_offset_ppm
            .merge(other.differential_timing_drift_offset_ppm);
    }

    pub(super) fn is_valid(&self) -> bool {
        [
            self.mean_carrier_offset_hz,
            self.timing_drift_ppm,
            self.strongest_sync_score,
            self.secondary_sync_score,
            self.differential_cfo_offset_hz,
            self.differential_timing_drift_offset_ppm,
        ]
        .iter()
        .all(|metric| metric.is_valid())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct DifferentialSample {
    pub(super) reference_physical_cell_id: u16,
    pub(super) cfo_offset_hz: f64,
    pub(super) timing_drift_offset_ppm: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct MeasurementSample {
    pub(super) mean_carrier_offset_hz: Option<f64>,
    pub(super) timing_drift_ppm: Option<f64>,
    pub(super) strongest_sync_score: Option<f64>,
    pub(super) secondary_sync_score: Option<f64>,
    pub(super) differential: Option<DifferentialSample>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct LatestMeasurements {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) mean_carrier_offset_hz: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) timing_drift_ppm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) strongest_sync_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) secondary_sync_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) differential: Option<DifferentialSample>,
}
