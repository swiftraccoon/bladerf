//! Compare independent single-channel reference windows with capture-bound decoder evidence.

mod evidence;
mod metrics;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::admission::{CompletedCapture, read_bounded};
use super::channel_sweep::Protocol;
use super::check_stop;
use crate::SAMPLE_RATE;
use crate::file_pin;
use crate::private_output::publish_json_file;

const MAX_WINDOWS: usize = 4096;

/// Score a single decoder channel from independently labeled saved-IQ windows.
#[derive(Debug, clap::Args)]
pub(crate) struct Args {
    /// Directory containing a completed sweep receipt.
    capture_directory: PathBuf,
    /// Select a completed sweep series.
    #[arg(long)]
    series: bool,
    /// Version 1 reference windows for one protocol and frequency.
    #[arg(long)]
    reference: PathBuf,
    /// Combined saved-sweep replay receipt.
    #[arg(long)]
    replay: PathBuf,
    /// Maximum original-rate samples to verify across distinct referenced decoder prefixes.
    #[arg(long, default_value_t = crate::MAX_SAMPLES, value_parser = clap::value_parser!(u64).range(1..=2_000_000_000))]
    max_verify_samples: u64,
    /// New private scorecard JSON file in an existing directory.
    #[arg(long)]
    output: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    schema_version: u32,
    source_capture_sha256: String,
    protocol: Protocol,
    channel_frequency_hz: u64,
    windows: Vec<Window>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Window {
    pass_index: usize,
    tune_directory: String,
    span: Interval,
    expectation: Expectation,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Expectation {
    Transmission { identifier: Identifier },
    Negative,
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum Identifier {
    Text(String),
    Number(u64),
}

impl Identifier {
    fn matches(&self, value: &Value) -> bool {
        match self {
            Self::Text(text) => value.as_str() == Some(text.as_str()),
            Self::Number(number) => value.as_u64() == Some(*number),
        }
    }

    fn validate(&self, protocol: Protocol) -> Result<()> {
        let valid = match (protocol, self) {
            (Protocol::Dmr, Self::Number(value)) => *value < (1 << 24),
            (Protocol::Scm, Self::Number(value)) => *value < (1 << 26),
            (Protocol::ScmPlus, Self::Number(value)) => u32::try_from(*value).is_ok(),
            (Protocol::Ais, Self::Text(value)) => {
                value.len() == 9 && value.bytes().all(|byte| byte.is_ascii_digit())
            }
            (Protocol::Dect, Self::Text(value)) => value.len() == 10 && lower_hex(value),
            (Protocol::Halow, Self::Text(value)) => {
                value.len() == 17
                    && value
                        .split(':')
                        .all(|part| part.len() == 2 && lower_hex(part))
            }
            (Protocol::Uat, Self::Text(value)) => {
                matches!(value.len(), 60 | 96) && lower_hex(value)
            }
            _ => false,
        };
        ensure!(
            valid,
            "invalid reference identifier for {}",
            protocol.report_key()
        );
        Ok(())
    }
}

fn lower_hex(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Half-open source sample indices within one dwell's original-rate IQ.
#[derive(Copy, Clone, Deserialize, Serialize)]
struct Interval {
    first_input_sample: u64,
    end_input_sample_exclusive: u64,
}

impl Interval {
    fn validate(self, limit: u64) -> Result<()> {
        ensure!(
            self.first_input_sample < self.end_input_sample_exclusive
                && self.end_input_sample_exclusive <= limit,
            "sample interval must be nonempty and within its source"
        );
        Ok(())
    }

    fn contains(self, other: Self) -> bool {
        self.first_input_sample <= other.first_input_sample
            && other.end_input_sample_exclusive <= self.end_input_sample_exclusive
    }

    fn overlaps(self, other: Self) -> bool {
        self.first_input_sample < other.end_input_sample_exclusive
            && other.first_input_sample < self.end_input_sample_exclusive
    }

    fn samples(self) -> u64 {
        self.end_input_sample_exclusive - self.first_input_sample
    }
}

#[derive(Serialize)]
struct Scorecard<'a> {
    schema_version: u32,
    operation: &'static str,
    source_capture_sha256: &'a str,
    source_reference_sha256: String,
    source_replay_sha256: String,
    protocol: Protocol,
    channel_frequency_hz: u64,
    sample_rate_hz: u32,
    verified_iq_samples: u64,
    metrics: metrics::Summary,
    windows: Vec<metrics::Row<'a>>,
}

impl Reference {
    fn validate(&mut self, capture: &CompletedCapture) -> Result<()> {
        ensure!(
            self.schema_version == 1
                && self.source_capture_sha256 == capture.source_receipt_sha256(),
            "expected a version 1 reference bound to the selected capture"
        );
        ensure!(
            (1..=MAX_WINDOWS).contains(&self.windows.len()),
            "supply 1 to {MAX_WINDOWS} reference windows"
        );
        self.protocol
            .requested_frequencies(&[self.channel_frequency_hz])?;
        ensure!(
            !matches!(self.protocol, Protocol::Uat)
                || self.channel_frequency_hz == crate::uat::CHANNEL_HZ,
            "UAT requires its fixed channel"
        );
        self.windows.sort_by(|left, right| {
            (
                left.pass_index,
                &left.tune_directory,
                left.span.first_input_sample,
            )
                .cmp(&(
                    right.pass_index,
                    &right.tune_directory,
                    right.span.first_input_sample,
                ))
        });
        for pair in self.windows.windows(2) {
            ensure!(
                pair[0].pass_index != pair[1].pass_index
                    || pair[0].tune_directory != pair[1].tune_directory
                    || !pair[0].span.overlaps(pair[1].span),
                "reference windows overlap within one dwell"
            );
        }
        Ok(())
    }
}

/// Publish a receiver scorecard for known transmissions and negative controls.
///
/// # Errors
/// Returns an error for invalid, inconsistent or changed evidence, overlapping
/// windows, interruption, or an occupied or unwritable output path.
pub(crate) fn run(root: &Path, args: Args, stop: &AtomicBool) -> Result<()> {
    check_stop(stop)?;
    let capture = CompletedCapture::open(&root.join(args.capture_directory), args.series)?;
    let reference_path = root.join(args.reference);
    let replay_path = root.join(args.replay);
    let (reference_bytes, reference_stamp) = read_bounded(&reference_path, 1024 * 1024)?;
    let (replay_bytes, replay_stamp) = read_bounded(&replay_path, 16 * 1024 * 1024)?;
    let mut reference: Reference =
        serde_json::from_slice(&reference_bytes).context("parse decoder reference windows")?;
    reference.validate(&capture)?;
    let dwells = evidence::dwells(&capture);
    let decoder = evidence::select(
        &replay_bytes,
        &capture,
        &dwells,
        reference.protocol,
        reference.channel_frequency_hz,
    )?;
    let mut windows = Vec::with_capacity(reference.windows.len());
    for window in &reference.windows {
        check_stop(stop)?;
        let (_, tune) = dwells
            .get(&(window.pass_index, window.tune_directory.as_str()))
            .context("unknown reference dwell")?;
        window.span.validate(tune.samples)?;
        if let Expectation::Transmission { identifier } = &window.expectation {
            identifier.validate(reference.protocol)?;
        }
        let status = metrics::classify(
            window,
            reference.protocol,
            reference.channel_frequency_hz,
            tune,
            decoder.as_ref(),
        )?;
        windows.push(metrics::Row { window, status });
    }
    let verified_iq_samples = decoder
        .as_ref()
        .map(|selected| selected.verify(&reference.windows, &dwells, args.max_verify_samples, stop))
        .transpose()?
        .unwrap_or(0);
    let report = Scorecard {
        schema_version: 1,
        operation: "score_saved_sweep_replay",
        source_capture_sha256: capture.source_receipt_sha256(),
        source_reference_sha256: format!("{:x}", Sha256::digest(&reference_bytes)),
        source_replay_sha256: format!("{:x}", Sha256::digest(&replay_bytes)),
        protocol: reference.protocol,
        channel_frequency_hz: reference.channel_frequency_hz,
        sample_rate_hz: SAMPLE_RATE,
        verified_iq_samples,
        metrics: metrics::Summary::from_rows(&windows),
        windows,
    };
    publish_json_file(&root.join(args.output), &report, || {
        capture.verify()?;
        ensure!(
            file_pin::same_file(
                &reference_stamp,
                &std::fs::symlink_metadata(&reference_path)?
            ) && file_pin::same_file(&replay_stamp, &std::fs::symlink_metadata(&replay_path)?),
            "scorecard input changed"
        );
        check_stop(stop)
    })
}
