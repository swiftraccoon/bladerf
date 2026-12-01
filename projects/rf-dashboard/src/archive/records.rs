//! Keep the decoded protocol record and its acquisition context together.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::SystemTime;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, value::RawValue};

use super::files::Key;
use crate::evidence::{self, Frame, Segment, read_json};
use crate::{scan::ScanPlan, sweep};

#[derive(Default, Deserialize, Serialize)]
struct Timing {
    /// Native host UTC before stream setup, shared by segments of a rolling stream.
    #[serde(skip_serializing_if = "Option::is_none")]
    host_setup_utc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_device_sample_ns: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    start_sample: Option<u64>,
}

#[derive(Deserialize)]
struct Sidecar {
    started_utc: Option<String>,
}

impl Timing {
    fn sidecar(path: &Path) -> Result<Self> {
        Ok(Self {
            host_setup_utc: read_json::<Sidecar>(path, 65536)?.and_then(|meta| meta.started_utc),
            ..Self::default()
        })
    }
}

#[derive(Serialize)]
struct Observation<'a, T> {
    schema_version: u8,
    session_started_unix_ns: u128,
    archive_ordinal: u64,
    report: u64,
    report_published_unix_ns: u128,
    capture: &'a Timing,
    #[serde(skip_serializing_if = "Option::is_none")]
    tune: Option<&'a str>,
    protocol: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    transmitter: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    frequency_hz: Option<u64>,
    message: &'a str,
    decoder_fields: T,
}

pub(super) struct Sink<'a> {
    out: &'a mut dyn Write,
    key: &'a Key,
}

struct Source<'a> {
    report: u64,
    published_ns: u128,
    timing: &'a Timing,
    tune: Option<&'a str>,
}

impl<'a> Sink<'a> {
    pub(super) fn new(out: &'a mut dyn Write, key: &'a Key) -> Self {
        Self { out, key }
    }

    fn put<T: Serialize>(&mut self, src: &Source<'_>, frame: &Frame, fields: T) -> Result<()> {
        serde_json::to_writer(
            &mut self.out,
            &Observation {
                schema_version: 1,
                session_started_unix_ns: self.key.session_id,
                archive_ordinal: self.key.ordinal,
                report: src.report,
                report_published_unix_ns: src.published_ns,
                capture: src.timing,
                tune: src.tune,
                protocol: frame.kind.protocol(),
                transmitter: frame.transmitter.as_deref(),
                frequency_hz: frame.frequency_hz,
                message: &frame.message,
                decoder_fields: fields,
            },
        )?;
        self.out.write_all(b"\n")?;
        Ok(())
    }
}

fn published(path: &Path) -> Result<u128> {
    Ok(fs::symlink_metadata(path)?
        .modified()?
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos())
}

pub(super) fn rolling(
    output: &Path,
    ordinal: u64,
    report: u64,
    plan: &ScanPlan,
    sink: &mut Sink<'_>,
) -> Result<Segment> {
    let name = format!("{ordinal:06}");
    let segment = output.join("segments").join(&name);
    let release = evidence::read_release(&segment, ordinal, plan)?;
    let mut source_clock = None;
    let start_sample = release.start_sample;
    let first_device_sample_ns = release.first_sample_ns;
    release.visit(&segment, &mut |frame, mut row| {
        // Empty segments need neither an archive file nor a sidecar/clock read.
        let (published_ns, timing) = match &mut source_clock {
            Some(clock) => clock,
            slot @ None => {
                let mut timing =
                    Timing::sidecar(&output.join("capture").join(&name).join("iq.sc16q11.json"))?;
                timing.first_device_sample_ns = first_device_sample_ns;
                timing.start_sample = Some(start_sample);
                slot.insert((published(&segment.join("release.json"))?, timing))
            }
        };
        let source = Source {
            report,
            published_ns: *published_ns,
            timing,
            tune: None,
        };
        // The Wi-Fi wire packet already embeds its radiotap header verbatim.
        // Keep the translated MAC fields and intact wire bytes.
        if frame.kind.protocol() == "Wi-Fi"
            && row["packet_hex"].is_string()
            && let Some(fields) = row.as_object_mut()
        {
            fields.remove("radiotap");
        }
        sink.put(&source, frame, &row)
    })
}

pub(super) fn sweep(
    directory: &Path,
    report: u64,
    plan: &ScanPlan,
    sink: &mut Sink<'_>,
) -> Result<Segment> {
    let published_ns = published(&sweep::publication(directory, plan))?;
    let mut clocks = BTreeMap::new();
    let unknown = Timing::default();
    let mut counts = BTreeMap::<&str, u64>::new();
    let result = sweep::read_pass_with(directory, report, plan, &mut |frame, raw, tune| {
        let timing = if let Some(name) = tune {
            // Only use native single-pass dwell directory names as local paths.
            ensure!(
                name.len() == 9
                    && name
                        .strip_prefix("tune-")
                        .is_some_and(|digits| digits.bytes().all(|b| b.is_ascii_digit())),
                "invalid sweep tune directory"
            );
            if !clocks.contains_key(name) {
                clocks.insert(
                    name.to_owned(),
                    Timing::sidecar(&directory.join(name).join("wideband.sc16q11.json"))?,
                );
            }
            &clocks[name]
        } else {
            &unknown
        };
        let source = Source {
            report,
            published_ns,
            timing,
            tune,
        };
        let (fields, copies) = compact(raw, frame.kind.protocol())?;
        let count = counts.entry(frame.kind.protocol()).or_default();
        *count = count
            .checked_add(copies)
            .context("archive protocol count overflow")?;
        sink.put(&source, frame, fields)
    })?;
    for name in ["APRS", "AIS", "ADS-B", "TPMS", "OOK sensors"] {
        ensure!(
            result.counts.validated.get(name).copied().unwrap_or(0)
                == counts.get(name).copied().unwrap_or(0),
            "native {name} decoder omitted frame data; retaining capture for recovery"
        );
    }
    Ok(result)
}

fn compact(raw: &RawValue, protocol: &str) -> Result<(Value, u64)> {
    // RawValue may include nested indentation and line breaks from native reports.
    // Reserialize as one compact JSON line while preserving the complete fields.
    let fields: Value = serde_json::from_str(raw.get())?;
    let copies = if protocol == "OOK sensors" {
        fields["valid_copies"]
            .as_u64()
            .context("missing OOK copy count")?
    } else {
        1
    };
    ensure!(copies > 0, "decoded transmission has no validated copies");
    Ok((fields, copies))
}
