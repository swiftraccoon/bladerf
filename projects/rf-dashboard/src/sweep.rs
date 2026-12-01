//! Project selected analyzer sections of a completed sweep replay into dashboard evidence.

mod cellular;
mod messages;
mod packets;
mod receipt;
mod sensors;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::value::RawValue;

use crate::evidence::{Counts, Evidence, Frame, RECENT_LIMIT, Segment, read_json, sample_lanes};
use crate::scan::ScanPlan;
use messages::{Adsb, Ais, Aprs};
use receipt::{ChannelLane, DwellLane, FrameList, TransmissionList};
use sensors::{Ook, Tpms};

pub(super) type RecordSink<'a> = dyn FnMut(&Frame, &RawValue, Option<&str>) -> Result<()> + 'a;

/// One wire record at the nominal decoder channel frequency.
trait Observation: DeserializeOwned {
    fn project(self, frequency_hz: u64) -> Result<Frame>;
}

#[derive(Default, Deserialize)]
struct Replay {
    schema_version: u32,
    operation: String,
    lte: Option<cellular::Lte>,
    nr: Option<cellular::Nr>,
    aprs: Option<ChannelLane>,
    ais: Option<ChannelLane>,
    adsb: Option<DwellLane<FrameList>>,
    tpms: Option<DwellLane<FrameList>>,
    ook: Option<DwellLane<TransmissionList>>,
}

/// Native packet-only sweeps publish their own terminal receipt.
pub(crate) fn publication(output: &Path, plan: &ScanPlan) -> PathBuf {
    if !plan.inline_sweep() && plan.lora {
        output.join("lora-packets/decode-sweep.json")
    } else {
        output.join("replay.json")
    }
}

#[cfg(test)]
fn read_pass(output: &Path, ordinal: u64, plan: &ScanPlan) -> Result<Segment> {
    read_pass_with(output, ordinal, plan, &mut |_, _, _| Ok(()))
}

/// Emit every native observation while retaining a bounded sample for the live view.
pub(crate) fn read_pass_with(
    output: &Path,
    ordinal: u64,
    plan: &ScanPlan,
    emit: &mut RecordSink<'_>,
) -> Result<Segment> {
    let report = if plan.inline_sweep() {
        let report: Replay = read_json(&output.join("replay.json"), 16 * 1024 * 1024)?
            .context("sweep finished without a replay report")?;
        ensure!(
            report.schema_version == 1 && report.operation == "replay_saved_sweep",
            "unrecognized sweep replay receipt"
        );
        report
    } else {
        Replay::default()
    };
    ensure!(
        (
            report.aprs.is_some(),
            report.ais.is_some(),
            report.adsb.is_some(),
            report.tpms.is_some(),
            report.ook.is_some()
        ) == (plan.aprs, plan.ais, plan.adsb, plan.tpms, plan.ook),
        "sweep receipt decoder sections differ from the scan selection"
    );
    let mut counts = Counts::default();
    let mut groups = Vec::new();
    for (name, result) in [
        (
            "APRS",
            report
                .aprs
                .map(|lane| lane.project::<Aprs>(plan.aprs_hz, emit)),
        ),
        (
            "AIS",
            report
                .ais
                .map(|lane| lane.project::<Ais>(plan.ais_hz, emit)),
        ),
        (
            "ADS-B",
            report
                .adsb
                .map(|lane| lane.project::<Adsb>(1_090_000_000, emit)),
        ),
        (
            "TPMS",
            report
                .tpms
                .map(|lane| lane.project::<Tpms>(plan.tpms_hz, emit)),
        ),
        (
            "OOK sensors",
            report
                .ook
                .map(|lane| lane.project::<Ook>(plan.ook_hz, emit)),
        ),
    ] {
        if let Some(lane) = result
            .transpose()
            .with_context(|| format!("read {name} records"))?
        {
            lane.collect(name, &mut counts.validated, &mut groups)?;
        }
    }
    if plan.lora {
        packets::collect(output, plan, &mut counts, &mut groups, emit)?;
    }
    cellular::collect(report.lte, report.nr, plan, &mut counts, &mut groups, emit)?;
    Ok(Segment {
        ordinal,
        start_sample: None,
        center_hz: None,
        counts,
        frames: sample_lanes(groups),
    })
}

pub(crate) fn record_pass(evidence: &mut Evidence, pass: Segment) -> Result<()> {
    // Visits retire independently, so acquisition ordinal and completion count
    // differ when a slower earlier decoder finishes last. Each visit is retired once.
    ensure!(pass.ordinal != 0, "report ordinals start at one");
    let segments = evidence
        .segments
        .checked_add(1)
        .context("report count overflow")?;
    let index = evidence
        .recent
        .binary_search_by_key(&pass.ordinal, |report| report.ordinal)
        .err()
        .context("duplicate report ordinal")?;
    evidence.counts.add(&pass.counts)?;
    evidence.segments = segments;
    if !pass.frames.is_empty() {
        evidence.recent.insert(index, pass);
        if evidence.recent.len() > RECENT_LIMIT {
            evidence.recent.remove(0);
        }
    }
    Ok(())
}
