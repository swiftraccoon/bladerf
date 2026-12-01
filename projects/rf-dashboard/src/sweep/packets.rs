//! Read the CRC-checked LoRa worker output bound by the native decode receipts.

mod attempt;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

use super::RecordSink;
use crate::evidence::{Counts, Preview, read_bytes, read_json};
use crate::scan::ScanPlan;

const PROTOCOL: &str = "LoRa packets";
const RECEIPT_LIMIT: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, Serialize)]
struct Profile {
    #[serde(alias = "channel_frequency_hz")]
    channel_hz: u64,
    bandwidth_hz: u32,
    spreading_factor: u8,
    sync_word: u8,
}

#[derive(Deserialize)]
struct Report {
    schema_version: u32,
    operation: String,
    capture_kind: String,
    source_capture_sha256: String,
    signal_profile_sha256: String,
    sample_rate_hz: u64,
    pass_count: u64,
    dwell_count: usize,
    attempt_count: usize,
    validated_frames: usize,
    omitted_valid_frames: usize,
    profiles: Vec<Coverage>,
    attempts: Vec<Attempt>,
}

#[derive(Deserialize)]
struct Coverage {
    #[serde(flatten)]
    profile: Profile,
    replayed_dwells: usize,
    replayed_samples: u64,
}

#[derive(Deserialize)]
struct Attempt {
    directory: String,
    tune_directory: String,
    pass_index: usize,
    pass_directory: Option<String>,
    source_sweep_sha256: String,
    source_sidecar_sha256: String,
    decode_receipt_sha256: String,
    worker_receipt_sha256: String,
    #[serde(flatten)]
    profile: Profile,
    saved_samples: u64,
    selected_samples: u64,
    observed_center_hz: u64,
    validated_frames: usize,
    omitted_valid_frames: usize,
}

#[derive(Deserialize)]
struct Capture {
    schema_version: u32,
    operation: String,
    antenna: u8,
    signal_profile_sha256: String,
    tunes: Vec<Tune>,
}

#[derive(Deserialize)]
struct Tune {
    directory: String,
    observed_center_hz: u64,
}

fn direct_directory(parent: &Path, name: &str) -> Result<PathBuf> {
    let path = parent.join(name);
    ensure!(
        fs::symlink_metadata(&path)?.is_dir(),
        "invalid LoRa receipt directory"
    );
    Ok(path)
}

/// Match the serialized bytes the producer verified before publishing the parent receipt.
fn pinned<T: DeserializeOwned>(path: &Path, expected: &str) -> Result<T> {
    let bytes = read_bytes(path, RECEIPT_LIMIT)?.context("missing LoRa source or child receipt")?;
    ensure!(
        format!("{:x}", Sha256::digest(&bytes)) == expected,
        "LoRa receipt digest mismatch"
    );
    Ok(serde_json::from_slice(&bytes)?)
}

pub(super) fn collect(
    output: &Path,
    plan: &ScanPlan,
    counts: &mut Counts,
    groups: &mut Vec<Preview>,
    emit: &mut RecordSink<'_>,
) -> Result<()> {
    let root = direct_directory(output, "lora-packets")?;
    let report: Report = read_json(&root.join("decode-sweep.json"), RECEIPT_LIMIT)?
        .context("missing LoRa packet replay")?;
    let expected = Profile {
        channel_hz: plan.lora_hz,
        bandwidth_hz: plan.lora_bandwidth_hz,
        spreading_factor: plan.lora_sf,
        sync_word: plan.lora_sync_word,
    };
    let capture: Capture = pinned(&output.join("sweep.json"), &report.source_capture_sha256)?;
    ensure!(
        capture.schema_version == 1
            && capture.operation == "targeted_rf_sweep"
            && capture.antenna == 1
            && !capture.tunes.is_empty()
            && report.schema_version == 1
            && report.operation == "decode_lora_in_saved_sweeps"
            && report.capture_kind == "sweep"
            && report.pass_count == 1
            && report.sample_rate_hz == 20_000_000
            && report.signal_profile_sha256 == capture.signal_profile_sha256
            && report.dwell_count == capture.tunes.len()
            && report.attempt_count == report.attempts.len()
            && report.omitted_valid_frames == 0,
        "invalid or incomplete LoRa sweep replay"
    );
    let [coverage] = report.profiles.as_slice() else {
        anyhow::bail!("expected one selected LoRa profile")
    };
    ensure!(
        coverage.profile == expected && coverage.replayed_dwells == report.attempt_count,
        "LoRa profile differs from selection or attempt count"
    );

    let mut preview = Preview::default();
    let mut seen = BTreeSet::new();
    let mut frames = 0usize;
    let mut samples = 0u64;
    for (index, attempt) in report.attempts.iter().enumerate() {
        let (tune_index, tune) = capture
            .tunes
            .iter()
            .enumerate()
            .find(|(_, tune)| tune.directory == attempt.tune_directory)
            .context("LoRa attempt does not belong to this sweep")?;
        ensure!(
            tune.directory == format!("tune-{:04}", tune_index + 1)
                && seen.insert(&attempt.tune_directory)
                && attempt.directory == format!("attempt-{:04}", index + 1)
                && attempt.pass_index == 1
                && attempt.pass_directory.is_none()
                && attempt.profile == expected
                && attempt.source_sweep_sha256 == report.source_capture_sha256
                && tune.observed_center_hz == attempt.observed_center_hz
                && attempt.selected_samples > 0
                && attempt.selected_samples <= attempt.saved_samples
                && attempt.omitted_valid_frames == 0,
            "LoRa attempt differs from selected capture or profile"
        );
        let tune = direct_directory(output, &attempt.tune_directory)?;
        let sidecar: Sidecar = pinned(
            &tune.join("wideband.sc16q11.json"),
            &attempt.source_sidecar_sha256,
        )?;
        ensure!(
            sidecar.num_samples == attempt.saved_samples,
            "LoRa sidecar sample count mismatch"
        );
        let directory = direct_directory(&root, &attempt.directory)?;
        attempt::project(&directory, attempt, &mut preview, emit)?;
        frames = frames
            .checked_add(attempt.validated_frames)
            .context("LoRa packet count overflow")?;
        samples = samples
            .checked_add(attempt.selected_samples)
            .context("LoRa sample count overflow")?;
    }
    ensure!(
        frames == report.validated_frames && samples == coverage.replayed_samples,
        "LoRa sweep totals differ from constituent attempts"
    );
    if samples > 0 {
        counts
            .validated
            .insert(PROTOCOL.into(), u64::try_from(frames)?);
    }
    groups.push(preview);
    Ok(())
}

#[derive(Deserialize)]
struct Sidecar {
    num_samples: u64,
}
