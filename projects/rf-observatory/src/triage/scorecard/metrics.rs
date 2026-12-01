//! Count independent reference transmissions and fully monitored negative controls.

use anyhow::{Context, Result};
use serde::Serialize;

use super::evidence::{Prefix, Selected};
use super::{Expectation, Window};
use crate::SAMPLE_RATE;
use crate::triage::admission::Tune;
use crate::triage::channel_sweep::Protocol;

#[derive(Serialize)]
pub(super) struct Row<'a> {
    #[serde(flatten)]
    pub(super) window: &'a Window,
    #[serde(flatten)]
    pub(super) status: Status,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(super) enum Status {
    Uncovered,
    Skipped { reason: &'static str },
    Unknown { reason: &'static str },
    Recovered,
    Missed,
    NegativeControl { false_identifications: usize },
}

pub(super) fn classify(
    window: &Window,
    protocol: Protocol,
    hz: u64,
    tune: &Tune,
    decoder: Option<&Selected<'_>>,
) -> Result<Status> {
    if !protocol.is_covered(tune.observed_center_hz, hz) {
        return Ok(Status::Uncovered);
    }
    let Some(decoder) = decoder else {
        return Ok(Status::Skipped {
            reason: "decoder_channel_unselected",
        });
    };
    let analyzed = decoder.limit.min(tune.samples);
    if analyzed < protocol.minimum_frame_samples() {
        return Ok(Status::Skipped {
            reason: "short_dwell",
        });
    }
    let prefix = decoder
        .prefixes
        .get(&(window.pass_index, window.tune_directory.as_str()))
        .context("missing eligible decoder dwell")?;
    if window.span.end_input_sample_exclusive > prefix.analyzed_samples {
        return Ok(Status::Skipped {
            reason: "outside_replayed_prefix",
        });
    }
    Ok(score_prefix(window, protocol, prefix))
}

fn score_prefix(window: &Window, protocol: Protocol, prefix: &Prefix) -> Status {
    let mut boundary = false;
    let mut false_identifications = 0;
    for frame in &prefix.frames {
        if !window.span.overlaps(frame.span) {
            continue;
        }
        if let Expectation::Transmission { identifier } = &window.expectation
            && !frame.matches(protocol.identity_field(), identifier)
        {
            continue;
        }
        if !window.span.contains(frame.span) {
            boundary = true;
        } else if matches!(window.expectation, Expectation::Transmission { .. }) {
            return Status::Recovered;
        } else {
            false_identifications += 1;
        }
    }
    if boundary {
        Status::Unknown {
            reason: "frame_crosses_reference_boundary",
        }
    } else if prefix.omitted_valid_frames > 0 {
        Status::Unknown {
            reason: "omitted_frame_details",
        }
    } else if matches!(window.expectation, Expectation::Negative) {
        Status::NegativeControl {
            false_identifications,
        }
    } else {
        Status::Missed
    }
}

#[derive(Default, Serialize)]
pub(super) struct Summary {
    known_transmissions: usize,
    covered_transmissions: usize,
    recovered_transmissions: usize,
    missed_transmissions: usize,
    skipped_transmissions: usize,
    unknown_transmissions: usize,
    uncovered_transmissions: usize,
    coverage_fraction: Option<f64>,
    conditional_recovery_fraction: Option<f64>,
    monitored_negative_windows: usize,
    skipped_negative_windows: usize,
    unknown_negative_windows: usize,
    uncovered_negative_windows: usize,
    monitored_negative_samples: u64,
    monitored_negative_receiver_hours: f64,
    false_identifications: usize,
    false_identifications_per_monitored_negative_receiver_hour: Option<f64>,
}

impl Summary {
    pub(super) fn from_rows(rows: &[Row<'_>]) -> Self {
        let mut result = Self::default();
        for row in rows {
            let positive = matches!(row.window.expectation, Expectation::Transmission { .. });
            result.known_transmissions += usize::from(positive);
            match row.status {
                Status::Recovered => result.recovered_transmissions += 1,
                Status::Missed => result.missed_transmissions += 1,
                Status::Skipped { .. } if positive => result.skipped_transmissions += 1,
                Status::Skipped { .. } => result.skipped_negative_windows += 1,
                Status::Unknown { .. } if positive => result.unknown_transmissions += 1,
                Status::Unknown { .. } => result.unknown_negative_windows += 1,
                Status::Uncovered if positive => result.uncovered_transmissions += 1,
                Status::Uncovered => result.uncovered_negative_windows += 1,
                Status::NegativeControl {
                    false_identifications,
                } => {
                    result.monitored_negative_windows += 1;
                    result.monitored_negative_samples += row.window.span.samples();
                    result.false_identifications += false_identifications;
                }
            }
        }
        result.covered_transmissions = result.known_transmissions - result.uncovered_transmissions;
        result.coverage_fraction =
            fraction(result.covered_transmissions, result.known_transmissions);
        result.conditional_recovery_fraction = fraction(
            result.recovered_transmissions,
            result.recovered_transmissions + result.missed_transmissions,
        );
        result.monitored_negative_receiver_hours =
            result.monitored_negative_samples as f64 / (f64::from(SAMPLE_RATE) * 3600.0);
        result.false_identifications_per_monitored_negative_receiver_hour = (result
            .monitored_negative_samples
            > 0)
        .then(|| result.false_identifications as f64 / result.monitored_negative_receiver_hours);
        result
    }
}

fn fraction(numerator: usize, denominator: usize) -> Option<f64> {
    (denominator > 0).then(|| numerator as f64 / denominator as f64)
}
