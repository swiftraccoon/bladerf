//! Read the selected channel from a bounded combined replay receipt.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::AtomicBool;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;

use super::super::admission::{CompletedCapture, Tune};
use super::super::channel_sweep::Protocol;
use super::{Identifier, Interval, Window};
use crate::SAMPLE_RATE;

/// An indexed decoder prefix, including its frame-record retention losses.
#[derive(Deserialize)]
pub(super) struct Prefix {
    schema_version: u32,
    operation: String,
    sample_rate_hz: u32,
    center_frequency_hz: u64,
    channel_frequency_hz: u64,
    source_samples: u64,
    pub(super) analyzed_samples: u64,
    analyzed_iq_sha256: String,
    validated_frames: usize,
    pub(super) omitted_valid_frames: usize,
    pub(super) frames: Vec<Frame>,
}

#[derive(Deserialize)]
pub(super) struct Frame {
    #[serde(flatten)]
    pub(super) span: Interval,
    #[serde(flatten)]
    identifiers: BTreeMap<String, Value>,
}

impl Frame {
    pub(super) fn matches(&self, field: &str, expected: &Identifier) -> bool {
        self.identifiers
            .get(field)
            .is_some_and(|value| expected.matches(value))
    }
}

impl Protocol {
    pub(super) fn identity_field(self) -> &'static str {
        match self {
            Self::Ais => "mmsi",
            Self::Dmr => "source_id",
            Self::Dect => "rfpi",
            Self::Halow => "bssid",
            Self::Scm | Self::ScmPlus => "endpoint_id",
            Self::Uat => "frame_hex",
        }
    }
}

#[derive(Deserialize)]
struct Attempt {
    pass_index: usize,
    tune_directory: String,
    source_sidecar_sha256: String,
    source_sweep_sha256: String,
    replay: Prefix,
}

#[derive(Deserialize)]
struct Channel {
    channel_frequency_hz: u64,
    attempts: Vec<Attempt>,
}

#[derive(Deserialize)]
struct Lane {
    schema_version: u32,
    operation: String,
    source_capture_sha256: String,
    sample_rate_hz: u32,
    max_samples_per_dwell: u64,
    channels: Vec<Channel>,
}

pub(super) struct Selected<'a> {
    pub(super) limit: u64,
    pub(super) prefixes: BTreeMap<(usize, &'a str), Prefix>,
}

pub(super) type DwellMap<'a> = BTreeMap<(usize, &'a str), (&'a str, &'a Tune)>;

pub(super) fn dwells(capture: &CompletedCapture) -> DwellMap<'_> {
    let mut dwells = DwellMap::new();
    for (index, pass) in capture.passes().iter().enumerate() {
        for tune in &pass.sweep.tunes {
            dwells.insert(
                (index + 1, tune.directory.as_str()),
                (pass.sweep.source_receipt_sha256.as_str(), tune),
            );
        }
    }
    dwells
}

#[derive(Deserialize)]
struct Combined<'a> {
    schema_version: u32,
    operation: &'a str,
    source_capture_sha256: &'a str,
    capture_kind: &'a str,
    ais: Option<&'a serde_json::value::RawValue>,
    dmr: Option<&'a serde_json::value::RawValue>,
    dect: Option<&'a serde_json::value::RawValue>,
    halow: Option<&'a serde_json::value::RawValue>,
    scm: Option<&'a serde_json::value::RawValue>,
    scm_plus: Option<&'a serde_json::value::RawValue>,
    uat: Option<&'a serde_json::value::RawValue>,
}

pub(super) fn select<'a>(
    receipt: &[u8],
    capture: &CompletedCapture,
    dwells: &DwellMap<'a>,
    protocol: Protocol,
    frequency_hz: u64,
) -> Result<Option<Selected<'a>>> {
    let doc: Combined<'_> =
        serde_json::from_slice(receipt).context("parse combined replay receipt")?;
    ensure!(
        doc.schema_version == 1
            && doc.operation == "replay_saved_sweep"
            && doc.source_capture_sha256 == capture.source_receipt_sha256()
            && doc.capture_kind == capture.kind(),
        "expected a version 1 combined replay for the selected capture"
    );
    let section = match protocol {
        Protocol::Ais => doc.ais,
        Protocol::Dmr => doc.dmr,
        Protocol::Dect => doc.dect,
        Protocol::Halow => doc.halow,
        Protocol::Scm => doc.scm,
        Protocol::ScmPlus => doc.scm_plus,
        Protocol::Uat => doc.uat,
    };
    let Some(section) = section else {
        return Ok(None);
    };
    let lane: Lane =
        serde_json::from_str(section.get()).context("read selected decoder section")?;
    ensure!(
        lane.schema_version == 1
            && lane.operation == protocol.operation()
            && lane.source_capture_sha256 == capture.source_receipt_sha256()
            && lane.sample_rate_hz == SAMPLE_RATE
            && (1..=crate::MAX_SAMPLES).contains(&lane.max_samples_per_dwell),
        "inconsistent decoder section"
    );
    let mut channels = lane
        .channels
        .into_iter()
        .filter(|channel| channel.channel_frequency_hz == frequency_hz);
    let Some(channel) = channels.next() else {
        return Ok(None);
    };
    ensure!(
        channels.next().is_none(),
        "duplicate selected channel in replay"
    );
    let operation = format!("identify_{}_in_saved_iq", protocol.report_key());
    let mut prefixes = BTreeMap::new();
    for attempt in channel.attempts {
        let &(source_sha256, tune) = dwells
            .get(&(attempt.pass_index, attempt.tune_directory.as_str()))
            .context("unknown replay dwell")?;
        let prefix = attempt.replay;
        ensure!(
            attempt.source_sweep_sha256 == source_sha256
                && attempt.source_sidecar_sha256 == tune.sidecar_sha256
                && prefix.schema_version == 1
                && prefix.operation == operation
                && prefix.center_frequency_hz == tune.observed_center_hz
                && prefix.channel_frequency_hz == frequency_hz
                && prefix.sample_rate_hz == SAMPLE_RATE
                && prefix.source_samples == tune.samples
                && prefix.analyzed_samples == tune.samples.min(lane.max_samples_per_dwell)
                && prefix.analyzed_samples >= protocol.minimum_frame_samples()
                && protocol.is_covered(tune.observed_center_hz, frequency_hz),
            "decoder prefix differs from its admitted dwell"
        );
        ensure!(
            prefix
                .validated_frames
                .checked_sub(prefix.omitted_valid_frames)
                == Some(prefix.frames.len()),
            "inconsistent decoder retention counts"
        );
        for frame in &prefix.frames {
            frame.span.validate(prefix.analyzed_samples)?;
            let id = frame
                .identifiers
                .get(protocol.identity_field())
                .context("missing decoder frame identifier")?;
            let identifier: Identifier =
                serde_json::from_value(id.clone()).context("invalid decoder frame identifier")?;
            identifier.validate(protocol)?;
        }
        ensure!(
            prefixes
                .insert((attempt.pass_index, tune.directory.as_str()), prefix)
                .is_none(),
            "duplicate decoder dwell"
        );
    }
    Ok(Some(Selected {
        limit: lane.max_samples_per_dwell,
        prefixes,
    }))
}

impl Selected<'_> {
    /// Verify every annotated replayed prefix once, after checking their aggregate read budget.
    pub(super) fn verify(
        &self,
        windows: &[Window],
        dwells: &DwellMap<'_>,
        limit: u64,
        stop: &AtomicBool,
    ) -> Result<u64> {
        let keys: BTreeSet<_> = windows
            .iter()
            .map(|window| (window.pass_index, window.tune_directory.as_str()))
            .collect();
        let mut reads = Vec::new();
        let mut samples = 0;
        for (pass, directory) in keys {
            if let Some(prefix) = self.prefixes.get(&(pass, directory)) {
                let (_, tune) = dwells
                    .get(&(pass, directory))
                    .context("unknown decoder dwell")?;
                samples += prefix.analyzed_samples;
                ensure!(
                    samples <= limit,
                    "reference prefixes exceed --max-verify-samples ({limit})"
                );
                reads.push((tune, prefix));
            }
        }
        for (tune, prefix) in reads {
            let hash = crate::receiver::read_q11_prefix(
                &mut tune.open_iq()?,
                prefix.analyzed_samples,
                stop,
                |_, _| Ok(()),
            )?;
            ensure!(
                hash == prefix.analyzed_iq_sha256,
                "source IQ differs from decoder prefix digest"
            );
        }
        Ok(samples)
    }
}
