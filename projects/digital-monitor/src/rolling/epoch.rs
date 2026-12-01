//! Own one rolling acquisition, including its verified-prefix recovery decision.

mod acquisition;
mod completion;
mod prepare;
mod publication;

use super::{Arguments, DirectPlan, NominalPlan, SegmentSettings, decode, recovery};
use crate::event_replay::replay::WifiTuning;
use crate::process::{CommandReport, ProgramProvenance};
use crate::report::OverallState;
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

struct EpochLimits {
    requested: Option<usize>,
    decode_limit: usize,
    entry_limit: usize,
}

struct Epoch<'a> {
    args: &'a Arguments,
    session_finish: Option<&'a Path>,
    output: PathBuf,
    capture_dir: PathBuf,
    reports_dir: PathBuf,
    limits: EpochLimits,
    settings: SegmentSettings,
    receiver: ProgramProvenance,
    detector: ProgramProvenance,
    decode: Option<decode::DecodePlan>,
    direct: Option<DirectPlan>,
    ieee_nominal: Option<NominalPlan>,
    wifi_tuning: Option<WifiTuning>,
    started: Instant,
}

struct Acquisition {
    observation: Result<()>,
    capture: Result<CommandReport>,
    interrupted: bool,
}

struct EpochResult {
    capture: Option<CommandReport>,
    fault: Option<&'static str>,
    published: Option<usize>,
    finished_on_request: bool,
    decode_indices: Option<Vec<usize>>,
    overall_state: OverallState,
    restartable: bool,
    error: Option<String>,
}

pub(super) fn run_epoch(
    args: &Arguments,
    output_path: &Path,
    session_finish: Option<&Path>,
    stop: &AtomicBool,
    coded_release_offset: &mut usize,
) -> Result<recovery::EpochEnd> {
    let (epoch, mut progress) =
        Epoch::prepare(args, output_path, session_finish, *coded_release_offset)?;
    let observer = epoch.observer();
    let acquisition = epoch.supervise(&observer, &mut progress, stop);
    acquisition.finish_workers(&mut progress, args.until_finished, coded_release_offset);
    let end = epoch.finish(&observer, &mut progress, acquisition, stop);
    epoch.publish(&progress, end)
}
