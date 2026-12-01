//! Maintain a persistent, privacy-preserving inventory of observed cells.
//!
//! The inventory consumes JSON reports produced by the LTE, NR,
//! NB-IoT and GSM identifiers. It links a synchronization-only physical identity to a
//! later SIB1 global identity, retains bounded measurement and configuration
//! history, and reports changes that merit review. A finding is evidence for
//! investigation, not a claim that a transmitter is a stingray or honeypot.

mod activity;
mod configuration;
mod findings;
mod identity;
mod measurements;
mod reconcile;
mod reports;
mod storage;
#[cfg(test)]
mod tests;

use crate::private_output::publish_json_file;
use activity::{ActivityCoverage, ActivityTotals, PagingTotals, RarTotals};
use anyhow::{Context, Result, ensure};
use configuration::{configuration_sha256, conflicting_paths, merge_configuration};
use findings::assess_observation;
use identity::global_keys;
use measurements::{DifferentialSample, LatestMeasurements, MeasurementHistory, MeasurementSample};
use reconcile::{InitialInventory, apply_observation};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use storage::{load_report, load_state, lock_state, validate_state, write_state};

const SCHEMA_VERSION: u32 = 2;
const STATE_OPERATION: &str = "cellular_inventory_state";
const UPDATE_OPERATION: &str = "update_cellular_inventory";
const MAX_REPORTS: usize = 256;
const MAX_REPORT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_STATE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_OBSERVATIONS_PER_UPDATE: usize = 100_000;
const MAX_INVENTORY_CELLS: usize = 100_000;
const MAX_SOURCE_REPORTS: usize = 100_000;
const MAX_CONFIGURATION_HISTORY: usize = 32;
const DIFFERENTIAL_CFO_THRESHOLD_HZ: f64 = 250.0;
const DIFFERENTIAL_DRIFT_THRESHOLD_PPM: f64 = 2.0;
const ACTIVITY_BASELINE_MIN_US: u64 = 10_000_000;
const ACTIVITY_CURRENT_MIN_US: u64 = 1_000_000;
const ACTIVITY_SPIKE_MIN_EVENTS: u64 = 10;

/// Update a persistent cellular inventory from saved identifier reports.
#[derive(Debug, clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Ingest cellular reports and report inventory changes.
    Update(Box<UpdateArgs>),
}

#[derive(Debug, clap::Args)]
struct UpdateArgs {
    /// Persistent private inventory state JSON; created when absent.
    #[arg(long)]
    state: PathBuf,
    /// New private update report JSON. Prints the report when omitted.
    #[arg(long)]
    output: Option<PathBuf>,
    /// Observation time for every report, in Unix epoch milliseconds.
    /// Defaults to each report file's modification time.
    #[arg(long)]
    observed_at_unix_ms: Option<i64>,
    /// Extract and assess reports without creating or changing state.
    #[arg(long)]
    dry_run: bool,
    /// Saved LTE, NR, NB-IoT, GSM, sweep, series or combined replay reports.
    #[arg(required = true, num_args = 1..)]
    reports: Vec<PathBuf>,
}

impl Args {
    pub(crate) fn run(self, root: &Path, stop: &AtomicBool) -> Result<()> {
        match self.command {
            Command::Update(args) => {
                let report = run_update(root, &args, stop)?;
                eprintln!(
                    "Cellular inventory: {} cells total, {} new, {} updated; {} findings.",
                    report.total_inventory_cells,
                    report.new_cells,
                    report.updated_cells,
                    report.finding_count
                );
                if args.dry_run {
                    eprintln!("Dry run: inventory state was not written.");
                }
                Ok(())
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Rat {
    Lte,
    Nr,
    NbIot,
    Gsm,
}

impl Rat {
    fn label(self) -> &'static str {
        match self {
            Self::Lte => "lte",
            Self::Nr => "nr",
            Self::NbIot => "nb_iot",
            Self::Gsm => "gsm",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum IdentityBasis {
    Physical,
    Sib1Global,
    NarrowbandPhysical,
    GsmGlobal,
}

impl IdentityBasis {
    fn is_global(self) -> bool {
        matches!(self, Self::Sib1Global | Self::GsmGlobal)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Identity {
    rat: Rat,
    basis: IdentityBasis,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    plmns: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tracking_area_code: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cell_identity: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    physical_cell_id: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    narrowband_cell_id: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bsic: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ConfigurationRecord {
    sha256: String,
    first_observed_at_unix_ms: i64,
    last_observed_at_unix_ms: i64,
    observation_count: u64,
    configuration: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct InventoryEntry {
    key: String,
    identity: Identity,
    #[serde(default)]
    physical_aliases: Vec<String>,
    global_aliases: BTreeSet<String>,
    last_global_at_unix_ms: Option<i64>,
    report_sources: BTreeSet<String>,
    first_observed_at_unix_ms: i64,
    last_observed_at_unix_ms: i64,
    observation_count: u64,
    report_count: u64,
    #[serde(default)]
    frequencies_hz: Vec<u64>,
    #[serde(default)]
    bands: Vec<u16>,
    #[serde(default)]
    physical_cell_ids: Vec<u16>,
    latest_configuration: Value,
    #[serde(default)]
    configurations: Vec<ConfigurationRecord>,
    #[serde(default)]
    omitted_configuration_count: u64,
    #[serde(default)]
    measurements: MeasurementHistory,
    #[serde(default)]
    latest_measurements: LatestMeasurements,
    #[serde(default)]
    activity: ActivityTotals,
    pbch_confirmed_observations: u64,
    sib1_confirmed_observations: u64,
    #[serde(default)]
    last_source_report_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct SourceRecord {
    sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operation: Option<String>,
    observed_at_unix_ms: i64,
    ingested_at_unix_ms: i64,
    cell_observations: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InventoryFile {
    schema_version: u32,
    operation: String,
    created_at_unix_ms: i64,
    updated_at_unix_ms: i64,
    #[serde(default)]
    source_reports: Vec<SourceRecord>,
    #[serde(default)]
    cells: Vec<InventoryEntry>,
}

impl InventoryFile {
    fn new(now_unix_ms: i64) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            operation: STATE_OPERATION.to_owned(),
            created_at_unix_ms: now_unix_ms,
            updated_at_unix_ms: now_unix_ms,
            source_reports: Vec::new(),
            cells: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Severity {
    Info,
    Medium,
    High,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum FindingKind {
    NewCell,
    IdentityLinkedToGlobalIdentity,
    ConfigurationChanged,
    PhysicalIdentityChanged,
    PhysicalIdentityReassigned,
    AmbiguousPhysicalIdentity,
    FrequencyChanged,
    AlternateSyncRun,
    DifferentialFingerprintChanged,
    ImsiPagingObserved,
    PagingRateSpike,
    RarRateSpike,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Finding {
    kind: FindingKind,
    severity: Severity,
    summary: String,
    evidence: Value,
}

impl Finding {
    fn new(
        kind: FindingKind,
        severity: Severity,
        summary: impl Into<String>,
        evidence: Value,
    ) -> Self {
        Self {
            kind,
            severity,
            summary: summary.into(),
            evidence,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum CellUpdateStatus {
    New,
    IdentityLinked,
    Updated,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct CellUpdate {
    key: String,
    identity: Identity,
    status: CellUpdateStatus,
    observations_in_update: usize,
    findings: Vec<Finding>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct SourceUpdate {
    sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    operation: Option<String>,
    observed_at_unix_ms: i64,
    duplicate: bool,
    cell_observations: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct UpdateReport {
    schema_version: u32,
    operation: &'static str,
    dry_run: bool,
    state_written: bool,
    ingested_at_unix_ms: i64,
    sources: Vec<SourceUpdate>,
    total_inventory_cells: usize,
    new_cells: usize,
    updated_cells: usize,
    finding_count: usize,
    findings_by_severity: BTreeMap<String, usize>,
    cells: Vec<CellUpdate>,
    limitations: Vec<&'static str>,
}

#[derive(Clone, Debug)]
struct CellObservation {
    identity: Identity,
    global_key: Option<String>,
    physical_alias: String,
    frequency_hz: Option<u64>,
    bands: Vec<u16>,
    configuration: Value,
    measurements: MeasurementSample,
    pbch_confirmed: bool,
    sib1_confirmed: bool,
    alternate_sync_run: bool,
    paging: PagingTotals,
    rar: RarTotals,
    coverage: ActivityCoverage,
    observed_at_unix_ms: i64,
    source_sha256: String,
}

#[derive(Clone, Debug)]
struct LoadedReport {
    sha256: String,
    operation: Option<String>,
    observed_at_unix_ms: i64,
    value: Value,
}

fn check_stop(stop: &AtomicBool) -> Result<()> {
    ensure!(
        !stop.load(Ordering::Relaxed),
        "cellular inventory update interrupted"
    );
    Ok(())
}

fn now_unix_ms() -> Result<i64> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("system time is before the Unix epoch")?;
    i64::try_from(duration.as_millis()).context("system time is outside the supported range")
}

fn system_time_unix_ms(time: SystemTime) -> Result<i64> {
    let duration = time
        .duration_since(UNIX_EPOCH)
        .context("report modification time is before the Unix epoch")?;
    i64::try_from(duration.as_millis())
        .context("report modification time is outside the supported range")
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn run_update(root: &Path, args: &UpdateArgs, stop: &AtomicBool) -> Result<UpdateReport> {
    check_stop(stop)?;
    ensure!(
        !args.reports.is_empty() && args.reports.len() <= MAX_REPORTS,
        "supply 1 through {MAX_REPORTS} cellular reports"
    );
    if let Some(observed_at) = args.observed_at_unix_ms {
        ensure!(
            observed_at >= 0,
            "--observed-at-unix-ms must not be negative"
        );
    }
    let state_path = root.join(&args.state);
    let output_path = args.output.as_ref().map(|output| root.join(output));
    if let Some(output) = &output_path {
        ensure!(
            output != &state_path,
            "update output must differ from inventory state"
        );
        let parent = output
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        ensure!(parent.is_dir(), "update output parent must exist");
        ensure!(
            fs::symlink_metadata(output)
                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound),
            "update output already exists: {}",
            output.display()
        );
    }
    let report_paths: Vec<_> = args
        .reports
        .iter()
        .map(|report| root.join(report))
        .collect();
    ensure!(
        report_paths.iter().all(|path| path != &state_path),
        "inventory state cannot be ingested as a cellular report"
    );

    let ingested_at_unix_ms = now_unix_ms()?;
    let _lock = lock_state(&state_path)?;
    let mut state = load_state(&state_path, ingested_at_unix_ms)?;
    let initial = InitialInventory::from_state(&state);
    let mut known_sources: BTreeSet<String> = state
        .source_reports
        .iter()
        .map(|source| source.sha256.clone())
        .collect();
    let mut sources = Vec::new();
    let mut updates = BTreeMap::new();
    let mut total_observations = 0_usize;
    let mut changed = false;

    for path in &report_paths {
        check_stop(stop)?;
        let report = load_report(path, args.observed_at_unix_ms)?;
        if !known_sources.insert(report.sha256.clone()) {
            sources.push(SourceUpdate {
                sha256: report.sha256,
                operation: report.operation,
                observed_at_unix_ms: report.observed_at_unix_ms,
                duplicate: true,
                cell_observations: 0,
            });
            continue;
        }
        ensure!(
            state.source_reports.len() < MAX_SOURCE_REPORTS,
            "cellular inventory source history would exceed {MAX_SOURCE_REPORTS} reports"
        );
        let observations = reports::observations(&report, stop)?;
        total_observations += observations.len();
        ensure!(
            total_observations <= MAX_OBSERVATIONS_PER_UPDATE,
            "cellular reports contain more than {MAX_OBSERVATIONS_PER_UPDATE} cell observations"
        );
        for observation in &observations {
            check_stop(stop)?;
            apply_observation(&mut state, observation, &initial, &mut updates)?;
        }
        state.source_reports.push(SourceRecord {
            sha256: report.sha256.clone(),
            operation: report.operation.clone(),
            observed_at_unix_ms: report.observed_at_unix_ms,
            ingested_at_unix_ms,
            cell_observations: observations.len(),
        });
        sources.push(SourceUpdate {
            sha256: report.sha256,
            operation: report.operation,
            observed_at_unix_ms: report.observed_at_unix_ms,
            duplicate: false,
            cell_observations: observations.len(),
        });
        changed = true;
    }

    state.cells.sort_by(|left, right| left.key.cmp(&right.key));
    for update in updates.values_mut() {
        if let Some(entry) = state.cells.iter().find(|entry| entry.key == update.key) {
            update.identity = entry.identity.clone();
        }
    }
    validate_state(&state)?;
    let cells: Vec<_> = updates.into_values().collect();
    let new_cells = cells
        .iter()
        .filter(|cell| cell.status == CellUpdateStatus::New)
        .count();
    let updated_cells = cells.len() - new_cells;
    let finding_count = cells.iter().map(|cell| cell.findings.len()).sum();
    let mut findings_by_severity = BTreeMap::new();
    for finding in cells.iter().flat_map(|cell| &cell.findings) {
        let key = match finding.severity {
            Severity::Info => "info",
            Severity::Medium => "medium",
            Severity::High => "high",
        };
        *findings_by_severity.entry(key.to_owned()).or_default() += 1;
    }
    let state_written = changed && !args.dry_run;
    let report = UpdateReport {
        schema_version: SCHEMA_VERSION,
        operation: UPDATE_OPERATION,
        dry_run: args.dry_run,
        state_written,
        ingested_at_unix_ms,
        sources,
        total_inventory_cells: state.cells.len(),
        new_cells,
        updated_cells,
        finding_count,
        findings_by_severity,
        cells,
        limitations: vec![
            "Findings are change evidence, not a stingray or honeypot classification.",
            "Broadcast data does not identify base-station vendor, model or serial number.",
            "Synchronization-only identities are provisional until linked by SIB1.",
            "No absence is inferred from a report that did not cover a cell.",
        ],
    };

    if state_written {
        state.updated_at_unix_ms = ingested_at_unix_ms;
        check_stop(stop)?;
        write_state(&state_path, &state)?;
    }
    if let Some(output) = &output_path {
        publish_json_file(output, &report, || check_stop(stop)).map_err(|error| {
            if state_written {
                error
                    .context("inventory state was updated, but publishing the update report failed")
            } else {
                error
            }
        })?;
    } else {
        let mut stdout = io::stdout().lock();
        serde_json::to_writer_pretty(&mut stdout, &report)
            .context("write cellular inventory update report")?;
        writeln!(stdout)?;
        stdout.flush()?;
    }
    Ok(report)
}
