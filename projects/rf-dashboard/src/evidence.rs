//! A bounded display projection of published monitor receipts.

pub(crate) mod kind;
mod preview;
mod rolling;
pub(crate) use kind::TransmissionKind;
pub(crate) use preview::{Preview, sample_lanes};
pub(crate) use rolling::read_release;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{ErrorKind, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use serde::de::DeserializeOwned;

pub(crate) const RECENT_LIMIT: usize = 32;
pub(crate) const FRAME_LIMIT: usize = 32;

/// A retained decoder observation. Missing transmitter fields stay unknown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Frame {
    pub(crate) kind: TransmissionKind,
    pub(crate) transmitter: Option<String>,
    pub(crate) message: String,
    pub(crate) frequency_hz: Option<u64>,
    pub(crate) detail: Option<Arc<str>>,
}

/// Keep a bounded, immutable representation for the on-demand record inspector.
pub(crate) fn record_detail<T: serde::Serialize>(value: &T) -> Option<Arc<str>> {
    const LIMIT: usize = 32 * 1024;
    const EXCERPT: &str = "\n[Record excerpt: exceeds 32 KiB]";
    let pretty = serde_json::to_string_pretty(value).ok()?;
    if pretty.len() <= LIMIT {
        return Some(pretty.into());
    }
    let mut compact = serde_json::to_string(value).ok()?;
    if compact.len() > LIMIT {
        compact.truncate(compact.floor_char_boundary(LIMIT - EXCERPT.len()));
        compact.push_str(EXCERPT);
    }
    Some(compact.into())
}

/// Totals for the session and a chronological suffix for the activity display.
#[derive(Clone, Debug, Default)]
pub(crate) struct Evidence {
    pub(crate) segments: u64,
    pub(crate) counts: Counts,
    pub(crate) recent: Vec<Segment>,
}

/// Session totals for protocols that produced a decoder receipt.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) validated: BTreeMap<String, u64>,
}

impl Counts {
    pub(crate) fn add(&mut self, other: &Self) -> Result<()> {
        let mut combined = self.clone();
        for (name, increment) in &other.validated {
            let value = combined.validated.entry(name.clone()).or_default();
            *value = value
                .checked_add(*increment)
                .context("signal count overflow")?;
        }
        *self = combined;
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Segment {
    pub(crate) ordinal: u64,
    /// Offset on the rolling 20 MS/s capture grid.
    pub(crate) start_sample: Option<u64>,
    /// Receive tuning shared by this interval's counts, when known.
    pub(crate) center_hz: Option<u64>,
    pub(crate) counts: Counts,
    pub(crate) frames: Vec<Frame>,
}

/// Read only a direct, regular JSON file. A missing file is normal before
/// publication and during retirement. A malformed published file is an error.
pub(crate) fn read_json<T: DeserializeOwned>(path: &Path, limit: u64) -> Result<Option<T>> {
    let Some(bytes) = read_bytes(path, limit)? else {
        return Ok(None);
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .context("parse published evidence")
}

/// Read one bounded regular file without following its final path component.
pub(crate) fn read_bytes(path: &Path, limit: u64) -> Result<Option<Vec<u8>>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("open published evidence"),
    };
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() <= limit,
        "invalid evidence file type or size"
    );
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    ensure!(
        u64::try_from(bytes.len())? <= limit,
        "published evidence exceeds its byte limit"
    );
    Ok(Some(bytes))
}
