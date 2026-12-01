//! Match recovered source to native terminal receipts before retiring its tree.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::evidence::{self, read_json};
use crate::scan::{MIXED_SEGMENTS, ScanPlan};

const REPORT_BYTES: u64 = 16 * 1024 * 1024;

/// Every retained report and raw-source directory must be a native numbered entry.
pub(super) fn ordinals(root: &Path) -> Result<BTreeSet<u64>> {
    ensure!(
        fs::symlink_metadata(root)?.is_dir(),
        "invalid numbered directory"
    );
    fs::read_dir(root)?
        .enumerate()
        .map(|(index, entry)| {
            // Native keep + twice the raw spool is at most 360 entries.
            ensure!(index < 360, "saved rolling window exceeds native bounds");
            let entry = entry?;
            let name = entry.file_name();
            let n: u64 = name.to_str().context("invalid segment name")?.parse()?;
            ensure!(
                entry.file_type()?.is_dir() && n > 0 && name.to_str() == Some(&format!("{n:06}")),
                "unknown segment entry at {}",
                entry.path().display()
            );
            Ok(n)
        })
        .collect()
}

#[derive(Deserialize)]
struct Run {
    schema_version: u32,
    operation: String,
    overall_state: String,
    center_frequency_hz: u64,
    segments_requested: Option<u64>,
    finished_on_request: Option<bool>,
    #[serde(default)]
    await_evidence_ack: bool,
    published_segments: u64,
    released_iq_segments: u64,
    retired_prefix: Option<Prefix>,
}

#[derive(Deserialize)]
struct Prefix {
    retired_segments: u64,
}

pub(super) fn rolling(output: &Path, plan: ScanPlan, continuous: bool) -> Result<()> {
    let run: Run = read_json(&output.join("run.json"), REPORT_BYTES)?
        .context("missing native run.json; keep remaining input for offline analysis")?;
    ensure!(
        run.schema_version == if continuous { 3 } else { 2 }
            && run.operation == "rolling_rx1_detector"
            && run.overall_state == "complete"
            && run.await_evidence_ack == continuous
            && run.center_frequency_hz == u64::from(plan.center_mhz) * 1_000_000
            && run.finished_on_request == continuous.then_some(true)
            && run.segments_requested == (!continuous).then_some(u64::from(MIXED_SEGMENTS))
            && run
                .segments_requested
                .is_none_or(|count| count == run.published_segments)
            && run.published_segments == run.released_iq_segments
            && run.published_segments > 0,
        "rolling terminal receipt does not confirm complete capture, decoding and IQ release"
    );
    let retired = run.retired_prefix.map_or(0, |p| p.retired_segments);
    let segments = ordinals(&output.join("segments"))?;
    ensure!(
        retired <= run.published_segments
            && (continuous || retired == 0)
            && (retired..run.published_segments)
                .map(|i| i + 1)
                .eq(segments.iter().copied())
            && segments == ordinals(&output.join("capture"))?
            && retired == checkpoint(output)?,
        "rolling source or checkpoint does not cover the complete published suffix"
    );
    for n in segments {
        let reports = output.join(format!("segments/{n:06}"));
        only_entries(
            &reports,
            &["release.json", "archive.ack"],
            &["survey", "logs", "direct", "ieee802154"],
        )?;
        let source = output.join(format!("capture/{n:06}"));
        only_entries(&source, &["segment.json", "iq.sc16q11.json"], &[])?;
        for name in ["segment.json", "iq.sc16q11.json"] {
            ensure!(
                fs::symlink_metadata(source.join(name))?.is_file(),
                "missing segment metadata"
            );
        }
    }
    only_entries(
        output,
        &[
            "run.json",
            "finish",
            "retired.json",
            "receiver-released.json",
        ],
        &["capture", "segments", "logs"],
    )
}

fn checkpoint(output: &Path) -> Result<u64> {
    #[derive(Deserialize)]
    struct Checkpoint {
        schema_version: u32,
        operation: String,
        retired_segments: u64,
    }
    let Some(prefix) = read_json::<Checkpoint>(&output.join("retired.json"), 4096)? else {
        return Ok(0);
    };
    ensure!(
        prefix.schema_version == 2 && prefix.operation == "rolling_rx1_retired_prefix",
        "unknown rolling retirement checkpoint"
    );
    Ok(prefix.retired_segments)
}

#[derive(Deserialize)]
struct Replay {
    capture_kind: String,
    source_capture_sha256: String,
    signal_profile_sha256: String,
}

#[derive(Deserialize)]
struct Sweep {
    schema_version: u32,
    operation: String,
    antenna: u8,
    signal_profile_sha256: String,
    tunes: Vec<Tune>,
}

#[derive(Deserialize)]
struct Tune {
    directory: String,
}

pub(super) fn sweep(output: &Path, profile: &Path, plan: &ScanPlan) -> Result<()> {
    let replay: Replay = read_json(&crate::sweep::publication(output, plan), REPORT_BYTES)?
        .context("missing native decode receipt; keep the captured IQ for offline replay")?;
    let path = output.join("sweep.json");
    let capture: Sweep = read_json(&path, REPORT_BYTES)?.context("missing source sweep.json")?;
    ensure!(
        capture.schema_version == 1
            && capture.operation == "targeted_rf_sweep"
            && capture.antenna == 1
            && replay.capture_kind == "sweep"
            && replay.source_capture_sha256 == sha256(&path, REPORT_BYTES)?
            && replay.signal_profile_sha256 == capture.signal_profile_sha256
            && replay.signal_profile_sha256 == sha256(profile, 64 * 1024)?
            && !capture.tunes.is_empty(),
        "replay receipt differs from the saved RX1 sweep or signal profile"
    );
    let mut dirs = Vec::with_capacity(capture.tunes.len());
    for (n, tune) in capture.tunes.iter().enumerate() {
        ensure!(
            tune.directory == format!("tune-{:04}", n + 1),
            "unexpected sweep tune directory"
        );
        dirs.push(tune.directory.as_str());
        only_entries(
            &output.join(&tune.directory),
            &[
                "capture.json",
                "request.json",
                "wideband.sc16q11",
                "wideband.sc16q11.json",
            ],
            &[],
        )?;
    }
    if plan.lora {
        dirs.push("lora-packets");
    }
    only_entries(
        output,
        &[
            "acquisition-request.json",
            "acquisition-timing.json",
            "acquisition.log",
            "plan.json",
            "receiver-released.json",
            "replay.json",
            "sweep.json",
        ],
        &dirs,
    )
}

fn only_entries(root: &Path, files: &[&str], directories: &[&str]) -> Result<()> {
    ensure!(
        fs::symlink_metadata(root)?.is_dir(),
        "invalid recovery directory {}",
        root.display()
    );
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        let kind = entry.file_type()?;
        ensure!(
            name.to_str()
                .is_some_and(|s| (kind.is_file() && files.contains(&s))
                    || (kind.is_dir() && directories.contains(&s))),
            "unknown entry preserved at {}",
            entry.path().display()
        );
    }
    Ok(())
}

fn sha256(path: &Path, limit: u64) -> Result<String> {
    let bytes = evidence::read_bytes(path, limit)?.context("missing recovery receipt")?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
