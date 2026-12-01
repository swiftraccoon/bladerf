//! Stream owned, validated decoder records and retain a bounded live preview.

mod bluetooth;
mod ieee;
mod messages;
#[cfg(test)]
mod tests;
mod wifi;

use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use anyhow::{Context, Result, ensure};
use nix::fcntl::{OFlag, openat};
use nix::sys::stat::Mode;
use serde::Deserialize;
use serde_json::Value;

use super::Release;
use crate::evidence::{Frame, Preview, sample_lanes};

const RECORD_BYTES: u64 = 1024 * 1024;

#[derive(Deserialize)]
struct Ownership {
    decoded_start_sample: u64,
    owned_start_sample: u64,
    owned_end_sample_exclusive: u64,
}

impl Ownership {
    fn owns(&self, packet: &Value) -> Option<bool> {
        let seconds = packet["timestamp_seconds"].as_u64()?;
        let fraction = packet["timestamp_fraction"].as_u64()?;
        let offset = match packet["timestamp_precision"].as_str()? {
            "nanoseconds" if fraction < 1_000_000_000 && fraction.is_multiple_of(50) => {
                fraction / 50
            }
            "microseconds" if fraction < 1_000_000 => fraction * 20,
            _ => return None,
        };
        let sample = self
            .decoded_start_sample
            .checked_add(seconds.checked_mul(20_000_000)?)?
            .checked_add(offset)?;
        Some((self.owned_start_sample..self.owned_end_sample_exclusive).contains(&sample))
    }
}

#[derive(Deserialize)]
struct Tuning {
    center_frequency_hz: u64,
}

#[derive(Deserialize)]
struct Direct {
    coverage: Option<Ownership>,
    wifi_tuning: Option<Tuning>,
}

#[derive(Clone, Copy)]
enum Decoder {
    Wifi(u64),
    Ble,
    Ieee(u8),
}

impl Decoder {
    fn project(self, row: &Value) -> Option<Frame> {
        match self {
            Self::Wifi(center) => wifi::project(row, center),
            Self::Ble => bluetooth::project(row),
            Self::Ieee(channel) => ieee::project(row, channel),
        }
    }
}

/// Stream all owned, validated observations. A mismatch with the producer's
/// release totals fails the archive transaction before scratch can be retired.
pub(super) fn visit(
    directory: &Path,
    receipt: &Release,
    emit: &mut dyn FnMut(&Frame, Value) -> Result<()>,
) -> Result<Vec<Frame>> {
    let mut lanes = Vec::new();
    let mut wifi = 0;
    let mut ble = 0;
    let mut ieee = 0;
    sources(directory, receipt, |path, coverage, decoder| {
        if let Some(file) = open(directory, path)? {
            let count = match decoder {
                Decoder::Wifi(_) => &mut wifi,
                Decoder::Ble => &mut ble,
                Decoder::Ieee(_) => &mut ieee,
            };
            let mut preview = Preview::default();
            stream(file, coverage, |row| {
                if let Some(frame) = decoder.project(&row) {
                    preview.observe(&frame, &row);
                    emit(&frame, row)?;
                    *count += 1;
                }
                Ok(())
            })?;
            lanes.push(preview);
        }
        Ok(())
    })?;
    for (actual, expected) in [
        (wifi, receipt.totals.validated_wifi_packets),
        (ble, receipt.totals.validated_bluetooth_packets),
        (ieee, receipt.totals.validated_ieee802154_frames),
    ] {
        ensure!(
            actual == expected.unwrap_or(0),
            "rolling archive count differs from release receipt"
        );
    }
    Ok(sample_lanes(lanes))
}

fn sources(
    directory: &Path,
    receipt: &Release,
    mut visit: impl FnMut(&[&str], Option<&Ownership>, Decoder) -> Result<()>,
) -> Result<()> {
    let has_wifi = receipt.totals.validated_wifi_packets.unwrap_or(0) > 0;
    let has_ble = receipt.totals.validated_bluetooth_packets.unwrap_or(0) > 0;
    if (has_wifi || has_ble)
        && let Some(file) = open(directory, &["direct", "direct.json"])?
    {
        ensure!(
            file.metadata()?.len() <= 8192,
            "oversized direct decoder receipt"
        );
        let direct: Direct =
            serde_json::from_reader(file.take(8193)).context("parse direct decoder coverage")?;
        if has_wifi {
            let center = direct
                .wifi_tuning
                .map_or(receipt.center_frequency_hz, |t| t.center_frequency_hz);
            visit(
                &["direct", "wifi", "decoded", "packets.jsonl"],
                direct.coverage.as_ref(),
                Decoder::Wifi(center),
            )?;
        }
        if has_ble {
            visit(
                &["direct", "bluetooth", "decoded", "packets.jsonl"],
                direct.coverage.as_ref(),
                Decoder::Ble,
            )?;
        }
    }
    if receipt.totals.validated_ieee802154_frames.unwrap_or(0) > 0 {
        // The native hard-lane inspector writes only owned indexed candidates.
        for channel in 16..=19 {
            let inspection = format!("channel-{channel}-hard-inspection");
            visit(
                &["ieee802154", &inspection, "packets.jsonl"],
                None,
                Decoder::Ieee(channel),
            )?;
        }
    }
    Ok(())
}

/// Traverse fixed relative names without following symlinks. A concurrent
/// retirement can remove a file between the release read and this open.
fn open(directory: &Path, names: &[&str]) -> Result<Option<File>> {
    let (filename, parents) = names.split_last().context("missing decoder filename")?;
    let flags = OFlag::O_RDONLY | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK;
    let result = (|| -> nix::Result<File> {
        let directory_flags = flags | OFlag::O_DIRECTORY;
        let mut parent = nix::fcntl::open(directory, directory_flags, Mode::empty())?;
        for name in parents {
            parent = openat(&parent, *name, directory_flags, Mode::empty())?;
        }
        Ok(openat(&parent, *filename, flags, Mode::empty())?.into())
    })();
    match result {
        Ok(file) => {
            ensure!(
                file.metadata()?.is_file(),
                "decoder evidence is not a regular file"
            );
            Ok(Some(file))
        }
        Err(nix::errno::Errno::ENOENT) => Ok(None),
        Err(error) => Err(error).context("open decoder evidence"),
    }
}

fn stream(
    file: File,
    ownership: Option<&Ownership>,
    mut accept: impl FnMut(Value) -> Result<()>,
) -> Result<()> {
    let mut stream = BufReader::new(file);
    let mut line = Vec::new();
    loop {
        line.clear();
        let bytes = (&mut stream)
            .take(RECORD_BYTES + 1)
            .read_until(b'\n', &mut line)?;
        if bytes == 0 {
            break;
        }
        ensure!(
            u64::try_from(bytes)? <= RECORD_BYTES,
            "decoder record exceeds per-packet bound"
        );
        ensure!(line.ends_with(b"\n"), "incomplete decoder record");
        let record: Value = serde_json::from_slice(&line).context("parse decoder packet record")?;
        if ownership.is_none_or(|window| window.owns(&record) == Some(true)) {
            accept(record)?;
        }
    }
    Ok(())
}
