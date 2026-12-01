//! Plan and replay selected protocols from one admitted capture.

mod analyzers;
mod execution;
pub(crate) mod preflight;
mod reports;
pub(super) mod shared;

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use anyhow::{Context, Result, ensure};
use serde::Serialize;

use crate::MAX_SAMPLES;
use crate::dmr::raster::Bounds as DmrBounds;
use crate::lora::bank::Profile;
use crate::lte::raster::{DEFAULT_ANALYSIS_SAMPLES, MAX_PREFIX_SAMPLES};
use crate::morse::Profile as MorseProfile;
use crate::nr::{self, Profile as NrProfile};
use crate::private_output::publish_json_file;
use crate::rs41::raster::Bounds as Rs41Bounds;
use crate::signal_profile::{self, LteRange, SignalProfile};

use super::admission::CompletedCapture;
use super::channel_sweep::{self, Protocol};
use super::{
    adsb_sweep, aprs_sweep, check_stop, dmr_raster, lora_sweep, lte_sweep, morse_sweep, nr_sweep,
    ook_sweep, rds_sweep, rs41_raster,
    sensor_sweep::{self, Sensor},
};

const _: () = assert!(aprs_sweep::MAX_TOTAL_SAMPLES == adsb_sweep::MAX_TOTAL_SAMPLES);
const _: () = assert!(aprs_sweep::MAX_TOTAL_SAMPLES == ook_sweep::MAX_TOTAL_SAMPLES);
const _: () = assert!(aprs_sweep::MAX_TOTAL_SAMPLES == sensor_sweep::MAX_TOTAL_SAMPLES);
const _: () =
    assert!(lora_sweep::MAX_TOTAL_PROFILE_SAMPLES == morse_sweep::MAX_TOTAL_PROFILE_SAMPLES);
const IQ_SAMPLE_BYTES: u64 = 4;

/// Select which protocol analyzers to run on a completed capture.
#[derive(Debug, clap::Args)]
pub(crate) struct Args {
    /// Directory containing a completed sweep or sweep series.
    capture_directory: PathBuf,
    /// Versioned decoder selections shared with sweep capture planning.
    #[arg(long, conflicts_with_all = ["aprs_channel_hz", "ais_channel_hz", "dmr_channel_hz", "dmr_raster_hz", "dect_channel_hz", "halow_channel_hz", "scm_channel_hz", "scm_plus_channel_hz", "adsb", "uat", "lora_profile",
        "lte_range_hz", "lte_pbch", "lte_sib1", "lte_paging", "lte_system_information", "nr_profile", "nr_raster", "nr_raster_hz",
        "nr_scs_hz", "nr_pbch", "nr_sib1", "nr_paging", "nr_system_information", "rds_channel_hz", "rds_raster_hz", "morse_profile",
        "ook_channel_hz", "efergy_channel_hz", "wh51_channel_hz", "ws90_channel_hz", "tpms_channel_hz",
        "rs41_channel_hz", "rs41_raster_hz"])]
    signal_profile: Option<PathBuf>,
    #[command(flatten)]
    selection: Selection,
    #[command(flatten)]
    limits: ReplayLimits,
    /// Reuse common IQ prefixes in memory across compatible dwell routes.
    #[arg(long)]
    share_iq: bool,
    /// Print the validated replay plan to stdout without reading IQ payloads.
    #[arg(long)]
    plan_only: bool,
    /// New private JSON report file in an existing directory.
    #[arg(
        long,
        required_unless_present = "plan_only",
        conflicts_with = "plan_only"
    )]
    output: Option<PathBuf>,
}

impl Args {
    /// Configure shared offline replay from a versioned signal profile.
    pub(crate) fn from_profile_file(
        capture_directory: PathBuf,
        signal_profile: PathBuf,
        output: PathBuf,
    ) -> Self {
        Self {
            capture_directory,
            signal_profile: Some(signal_profile),
            selection: Selection::default(),
            limits: ReplayLimits::default(),
            share_iq: true,
            plan_only: false,
            output: Some(output),
        }
    }
}

#[derive(Debug, Default, clap::Args)]
struct Selection {
    /// APRS channel in hertz. Repeat for additional channels.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    aprs_channel_hz: Vec<u64>,
    /// AIS channel center in hertz. Repeat for additional channels.
    #[arg(long, value_parser = clap::value_parser!(u64).range(crate::MIN_CENTER_HZ..=crate::MAX_CENTER_HZ))]
    ais_channel_hz: Vec<u64>,
    /// DMR channel center in hertz. Repeat for additional channels.
    #[arg(long, value_parser = clap::value_parser!(u64).range(crate::MIN_CENTER_HZ..=crate::MAX_CENTER_HZ))]
    dmr_channel_hz: Vec<u64>,
    /// Inclusive DMR raster limits in hertz, anchored at the first channel.
    #[arg(long, value_name = "LOWER:UPPER", value_parser = DmrBounds::parse)]
    dmr_raster_hz: Option<DmrBounds>,
    /// DECT channel center in hertz. Repeat for additional channels.
    #[arg(long, value_parser = clap::value_parser!(u64).range(crate::MIN_CENTER_HZ..=crate::MAX_CENTER_HZ))]
    dect_channel_hz: Vec<u64>,
    /// Wi-Fi HaLow 2 MHz channel center in hertz. Repeat for additional channels.
    #[arg(long, value_parser = clap::value_parser!(u64).range(crate::MIN_CENTER_HZ..=crate::MAX_CENTER_HZ))]
    halow_channel_hz: Vec<u64>,
    /// Legacy SCM carrier in hertz. Repeat for additional channels.
    #[arg(long, value_parser = clap::value_parser!(u64).range(crate::MIN_CENTER_HZ..=crate::MAX_CENTER_HZ))]
    scm_channel_hz: Vec<u64>,
    /// SCM+ carrier in hertz. Repeat for additional channels.
    #[arg(long, value_parser = clap::value_parser!(u64).range(crate::MIN_CENTER_HZ..=crate::MAX_CENTER_HZ))]
    scm_plus_channel_hz: Vec<u64>,
    /// Decode extended squitters on the 1090 MHz channel.
    #[arg(long)]
    adsb: bool,
    /// Decode airborne frames on the 978 MHz UAT channel.
    #[arg(long)]
    uat: bool,
    /// LoRa hypothesis as CENTER_HZ:BANDWIDTH_HZ:SF. Repeat for additional profiles.
    #[arg(long, value_name = "CENTER_HZ:BANDWIDTH_HZ:SF", value_parser = Profile::parse)]
    lora_profile: Vec<Profile>,
    /// First and last LTE carrier candidates in hertz, inclusive, aligned to 100 kHz.
    #[arg(long, value_name = "LOWER:UPPER", value_parser = LteRange::parse)]
    lte_range_hz: Option<LteRange>,
    /// Verify public LTE broadcast information for the selected LTE carriers.
    #[arg(long, requires = "lte_range_hz")]
    lte_pbch: bool,
    /// Decode SIB1 for PBCH-confirmed LTE cells.
    #[arg(long, requires = "lte_range_hz")]
    lte_sib1: bool,
    /// Blind-search count-only LTE paging/RAR metadata.
    #[arg(long, requires = "lte_range_hz")]
    lte_paging: bool,
    /// Decode SIB1-scheduled later LTE system information.
    #[arg(long, requires = "lte_range_hz")]
    lte_system_information: bool,
    /// NR synchronization profile as SS_REF_HZ:SCS_KHZ. Repeat for additional profiles.
    #[arg(long, conflicts_with = "nr_raster", value_name = "SS_REF_HZ:SCS_KHZ", value_parser = NrProfile::parse)]
    nr_profile: Vec<NrProfile>,
    #[command(flatten)]
    nr_raster: nr_sweep::RasterArgs,
    /// Verify public NR broadcast blocks with the selected NR profiles.
    #[arg(long)]
    nr_pbch: bool,
    /// Decode SIB1 for PBCH-confirmed NR cells.
    #[arg(long)]
    nr_sib1: bool,
    /// Blind-search count-only NR paging/RAR metadata.
    #[arg(long)]
    nr_paging: bool,
    /// Decode SIB1-scheduled later NR system information.
    #[arg(long)]
    nr_system_information: bool,
    /// Broadcast FM station center in hertz. Repeat for additional stations.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    rds_channel_hz: Vec<u64>,
    /// First station, last station, and step in hertz. Both endpoints are included.
    #[arg(long, conflicts_with = "rds_channel_hz", value_name = "LOWER:UPPER:STEP",
        value_parser = rds_sweep::StationRaster::parse)]
    rds_raster_hz: Option<rds_sweep::StationRaster>,
    /// Morse hypothesis as `cw:CHANNEL_HZ[:WPM]` or `nfm:CHANNEL_HZ:TONE_HZ[:WPM]`.
    #[arg(long, value_name = "PROFILE", value_parser = MorseProfile::parse)]
    morse_profile: Vec<MorseProfile>,
    /// RF channel in hertz for the supported OOK sensor formats.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    ook_channel_hz: Option<u64>,
    /// RF channel in hertz for the Efergy e2 FSK format.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    efergy_channel_hz: Option<u64>,
    /// RF channel in hertz for the WH51 FSK format.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    wh51_channel_hz: Option<u64>,
    /// RF channel in hertz for the WS90 FSK format.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    ws90_channel_hz: Option<u64>,
    /// RF channel in hertz for the supported Pacific TPMS formats.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    tpms_channel_hz: Option<u64>,
    /// RF channel in hertz for Vaisala RS41 radiosondes.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    rs41_channel_hz: Option<u64>,
    /// Inclusive RS41 raster limits in hertz, on the 12.5 kHz grid.
    #[arg(long, value_name = "LOWER:UPPER", value_parser = Rs41Bounds::parse)]
    rs41_raster_hz: Option<Rs41Bounds>,
}

impl From<&SignalProfile> for Selection {
    fn from(profile: &SignalProfile) -> Self {
        Self {
            aprs_channel_hz: profile.aprs_channel_hz.clone(),
            ais_channel_hz: profile.ais_channel_hz.clone(),
            dmr_channel_hz: profile.dmr_channel_hz.clone(),
            dmr_raster_hz: profile.dmr_raster_hz,
            dect_channel_hz: profile.dect_channel_hz.clone(),
            halow_channel_hz: profile.halow_channel_hz.clone(),
            scm_channel_hz: profile.scm_channel_hz.clone(),
            scm_plus_channel_hz: profile.scm_plus_channel_hz.clone(),
            adsb: profile.adsb,
            uat: profile.uat,
            lora_profile: profile.lora_profile.clone(),
            lte_range_hz: profile.lte_range_hz,
            lte_pbch: profile.lte_pbch,
            lte_sib1: profile.lte_sib1,
            lte_paging: profile.lte_paging,
            lte_system_information: profile.lte_system_information,
            nr_profile: profile.nr_profile.clone(),
            nr_pbch: profile.nr_pbch,
            nr_sib1: profile.nr_sib1,
            nr_paging: profile.nr_paging,
            nr_system_information: profile.nr_system_information,
            rds_channel_hz: profile.rds_channel_hz.clone(),
            morse_profile: profile.morse_profile.clone(),
            ook_channel_hz: profile.ook_channel_hz,
            efergy_channel_hz: profile.efergy_channel_hz,
            wh51_channel_hz: profile.wh51_channel_hz,
            ws90_channel_hz: profile.ws90_channel_hz,
            tpms_channel_hz: profile.tpms_channel_hz,
            rs41_channel_hz: profile.rs41_channel_hz,
            rs41_raster_hz: profile.rs41_raster_hz,
            nr_raster: nr_sweep::RasterArgs::from_profile(
                profile.nr_raster_hz,
                profile.nr_scs_hz.clone(),
            ),
            rds_raster_hz: None,
        }
    }
}

/// Prefix and work limits shared by saved replay and capture followed by replay.
#[derive(Debug, Clone, Copy, Eq, PartialEq, clap::Args)]
pub(crate) struct ReplayLimits {
    /// Maximum original-rate samples per dwell. Uses each analyzer's default when omitted.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..=MAX_SAMPLES))]
    pub(crate) max_samples_per_dwell: Option<u64>,
    /// Total original-rate samples allowed per analyzer for IQ channels and raster sources.
    #[arg(long, default_value_t = MAX_SAMPLES, value_parser = clap::value_parser!(u64).range(1..=aprs_sweep::MAX_TOTAL_SAMPLES))]
    pub(crate) max_total_samples: u64,
    /// Total original-rate samples allowed separately for LoRa and Morse across eligible profiles.
    #[arg(long, default_value_t = MAX_SAMPLES, value_parser = clap::value_parser!(u64).range(1..=lora_sweep::MAX_TOTAL_PROFILE_SAMPLES))]
    pub(crate) max_total_profile_samples: u64,
    /// Total channelized samples allowed independently for LTE, NR, DMR raster, and RS41 raster replay.
    #[arg(long, default_value_t = lte_sweep::DEFAULT_TOTAL_CHANNELIZED_SAMPLES, value_parser = clap::value_parser!(u64).range(1..=lte_sweep::MAX_TOTAL_CHANNELIZED_SAMPLES))]
    pub(crate) max_total_channelized_samples: u64,
    /// Total original-rate samples charged once per eligible RDS station.
    #[arg(long, default_value_t = MAX_SAMPLES, value_parser = clap::value_parser!(u64).range(1..=rds_sweep::MAX_TOTAL_STATION_SAMPLES))]
    pub(crate) max_total_station_samples: u64,
}

impl Default for ReplayLimits {
    fn default() -> Self {
        Self {
            max_samples_per_dwell: None,
            max_total_samples: MAX_SAMPLES,
            max_total_profile_samples: MAX_SAMPLES,
            max_total_channelized_samples: lte_sweep::DEFAULT_TOTAL_CHANNELIZED_SAMPLES,
            max_total_station_samples: MAX_SAMPLES,
        }
    }
}

impl ReplayLimits {
    /// Original-rate prefix limit for analyzers with the general sample cap.
    pub(crate) fn general_prefix(&self) -> u64 {
        self.max_samples_per_dwell.unwrap_or(MAX_SAMPLES)
    }

    /// Original-rate LTE prefix limit after applying the LTE default and cap.
    pub(crate) fn lte_prefix(&self) -> u64 {
        self.max_samples_per_dwell
            .unwrap_or(DEFAULT_ANALYSIS_SAMPLES)
            .min(MAX_PREFIX_SAMPLES)
    }

    /// Original-rate NR prefix limit after applying the NR cap.
    pub(crate) fn nr_prefix(&self) -> u64 {
        self.general_prefix().min(nr::MAX_PREFIX_SAMPLES)
    }
}

/// Unit used to charge a protocol's replay budget.
#[derive(Clone, Copy, Debug, Serialize)]
pub(super) enum BudgetUnit {
    #[serde(rename = "iq_samples")]
    Iq,
    #[serde(rename = "profile_samples")]
    Profile,
    #[serde(rename = "station_samples")]
    Station,
    #[serde(rename = "channelized_samples")]
    Channelized,
}

/// Work derived from the same routes that will be replayed.
#[derive(Clone, Copy, Serialize)]
pub(super) struct Work {
    pub(super) replayed_iq_samples: u64,
    pub(super) eligible_attempts: usize,
    pub(super) short_attempts: usize,
    pub(super) budget_samples: u64,
    pub(super) max_budget_samples: u64,
    pub(super) budget_unit: BudgetUnit,
}

#[derive(Serialize)]
struct AnalyzerWork {
    analyzer: &'static str,
    #[serde(flatten)]
    work: Work,
}

#[derive(Serialize)]
struct CaptureScope<'a> {
    capture_kind: &'static str,
    source_capture_sha256: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    sample_continuity_checked: Option<bool>,
    pass_count: usize,
    dwell_count: usize,
}

#[derive(Serialize)]
struct Preview<'a> {
    schema_version: u32,
    operation: &'static str,
    #[serde(flatten)]
    source: CaptureScope<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    signal_profile_sha256: Option<String>,
    total_replayed_iq_samples: u64,
    total_replayed_iq_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    shared_iq: Option<shared::Work>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lte_pbch: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lte_sib1: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lte_paging: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lte_system_information: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nr_pbch_max_observations_per_profile: Option<usize>,
    analyzers: Vec<AnalyzerWork>,
}

impl Preview<'_> {
    fn print(&self) -> Result<()> {
        let mut stdout = io::stdout().lock();
        serde_json::to_writer_pretty(&mut stdout, self).context("write sweep replay plan")?;
        writeln!(stdout)?;
        stdout.flush().context("flush sweep replay plan")
    }
}

#[derive(Serialize)]
struct Report<'a> {
    schema_version: u32,
    operation: &'static str,
    #[serde(flatten)]
    source: CaptureScope<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    signal_profile_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shared_iq: Option<shared::Work>,
    #[serde(flatten)]
    analyzers: reports::Reports<'a>,
}

/// Run selected offline analyzers and publish one source-bound report.
///
/// All selected analyzers check coverage and their replay budgets before any
/// reads of IQ payloads. A plan-only run prints the work without decoding.
/// All selected analyzers must finish before report publication.
///
/// # Errors
/// Fails for missing selections, invalid or changed inputs, exceeded budgets,
/// analysis errors, interruption or report publication failure.
pub(crate) fn run(
    root: &Path,
    kind: crate::identify::SweepKind,
    mut args: Args,
    stop: &AtomicBool,
) -> Result<()> {
    check_stop(stop)?;
    let signal_profile_sha256 = if let Some(path) = args.signal_profile.take() {
        let profile = signal_profile::read(&root.join(path))?;
        ensure!(
            profile.lora_packet_profile.is_empty(),
            "LoRa packet profiles require decode-lora-sweep --signal-profile or sweep --replay"
        );
        args.selection = Selection::from(&profile);
        Some(profile.sha256)
    } else {
        args.selection.rds_channel_hz = rds_sweep::select_stations(
            std::mem::take(&mut args.selection.rds_channel_hz),
            args.selection.rds_raster_hz.take(),
        )?;
        None
    };
    args.capture_directory = root.join(args.capture_directory);
    args.output = args.output.map(|output| root.join(output));
    run_resolved(args, kind.is_series(), signal_profile_sha256, stop)
}

/// Replay a completed capture using the same admitted profile used to plan it.
///
/// The existing sweep or series receipt binds the saved IQ. The private
/// replay receipt is published as `replay.json` in the capture directory.
///
/// # Errors
/// Returns an error for invalid or changed capture inputs, exceeded budgets,
/// analysis failure, interruption or replay receipt publication failure.
pub(crate) fn run_profile(
    capture_path: &Path,
    series: bool,
    profile: SignalProfile,
    limits: ReplayLimits,
    stop: &AtomicBool,
) -> Result<()> {
    let selection = Selection::from(&profile);
    let sha256 = profile.sha256;
    let args = Args {
        capture_directory: capture_path.to_path_buf(),
        signal_profile: None,
        selection,
        limits,
        share_iq: true,
        plan_only: false,
        output: Some(capture_path.join("replay.json")),
    };
    run_resolved(args, series, Some(sha256), stop)
}

fn run_resolved(
    args: Args,
    series: bool,
    signal_profile_sha256: Option<String>,
    stop: &AtomicBool,
) -> Result<()> {
    check_stop(stop)?;
    let lte_pbch = args.selection.lte_pbch.then_some(true);
    let lte_sib1 = args.selection.lte_sib1.then_some(true);
    let lte_paging = args.selection.lte_paging.then_some(true);
    let lte_system_information = args.selection.lte_system_information.then_some(true);
    let nr_pbch_max_observations_per_profile =
        args.selection.nr_pbch.then_some(nr::PBCH_MAX_OBSERVATIONS);
    let requests = args.selection.requests()?;
    let capture = CompletedCapture::open(&args.capture_directory, series)?;
    let mut analyzers = requests
        .into_iter()
        .map(|request| request.prepare(&capture, args.limits, stop))
        .collect::<Result<Vec<_>>>()?;
    let shared_iq = args
        .share_iq
        .then(|| execution::shared_reads(&mut analyzers, args.plan_only, stop))
        .transpose()?;
    let passes = capture.passes();
    let source = CaptureScope {
        capture_kind: capture.kind(),
        source_capture_sha256: capture.source_receipt_sha256(),
        sample_continuity_checked: capture.continuity_checked().then_some(true),
        pass_count: passes.len(),
        dwell_count: passes.iter().map(|pass| pass.sweep.tunes.len()).sum(),
    };
    if args.plan_only {
        let analyzers: Vec<_> = analyzers
            .iter()
            .flat_map(analyzers::Analyzer::budget)
            .collect();
        let total_replayed_iq_samples = analyzers.iter().map(|a| a.work.replayed_iq_samples).sum();
        capture.verify()?;
        check_stop(stop)?;
        return Preview {
            schema_version: 1,
            operation: "plan_saved_sweep_replay",
            source,
            signal_profile_sha256,
            total_replayed_iq_samples,
            total_replayed_iq_bytes: total_replayed_iq_samples * IQ_SAMPLE_BYTES,
            shared_iq,
            lte_pbch,
            lte_sib1,
            lte_paging,
            lte_system_information,
            nr_pbch_max_observations_per_profile,
            analyzers,
        }
        .print();
    }
    let count = analyzers.len();
    let report = Report {
        schema_version: 1,
        operation: "replay_saved_sweep",
        source,
        signal_profile_sha256,
        shared_iq,
        analyzers: reports::Reports::finish(analyzers, stop)?,
    };
    let output = args.output.context("supply --output for sweep replay")?;
    publish_json_file(&output, &report, || {
        capture.verify()?;
        check_stop(stop)
    })?;
    report.analyzers.summarize();
    println!(
        "Completed {count} sweep analyzers. Output: {}",
        output.display()
    );
    Ok(())
}
