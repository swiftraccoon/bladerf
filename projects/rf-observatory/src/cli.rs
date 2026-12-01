//! Process arguments, dispatch and shutdown for the RF observatory executable.

mod fpga;
mod receive;

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use serde_json::json;

use crate::{
    SAMPLE_RATE, acquisition, budget, cellular_inventory, center_hz, directory, dsp, event_slices,
    fpga_capture, gateware, identify, json_file, lora, profile2_adapter, profile2_image,
    profile2_session, receiver, sweep, transport, transport_v2, triage, waveform,
};

#[derive(Debug, Parser)]
#[command(about = "Wideband receiver references and verified FPGA channel-bank experiments")]
struct Cli {
    /// Workspace root used to resolve relative command paths.
    #[arg(long, global = true)]
    workspace: Option<PathBuf>,
    #[command(subcommand)]
    command: Action,
}

#[derive(Debug, Subcommand)]
enum Action {
    /// Check local tools without opening the radio or loading gateware.
    Doctor,
    /// Record ordinary hosted-image IQ, optionally extract selected FM stations.
    Capture(Capture),
    /// RAM-load profile 1, capture framed RX, validate it, and restore stock.
    CaptureFpga(fpga_capture::CaptureArgs),
    /// RAM-load profile 2, capture bounded RX, restore stock, and publish evidence.
    ///
    /// This claims the selected bladeRF USB interface, changes its RX
    /// configuration, RAM-loads profile 2 and restores the frozen stock image.
    /// RX1 or RX2 must be selected explicitly; that selection does not identify
    /// which connector is physically antenna-fed. This receive-only action
    /// never flashes, transmits, or enables a bias tee.
    CaptureProfile2(profile2_session::CaptureArgs),
    /// Produce a bounded DC-aware spectrum and unclassified activity regions.
    Survey(Survey),
    /// Plan or record a bounded receive sweep across multiple tunings.
    Sweep(Box<sweep::Args>),
    /// Measure saved listening time for selected bands in a completed sweep or series.
    SweepCoverage(triage::coverage::Args),
    /// Score verified decoder observations against independent source-relative reference windows.
    SweepScorecard(triage::scorecard::Args),
    /// Find transient RF activity and export evidence clips from a saved sweep.
    TriageSweep(triage::Args),
    /// Find frequency bands with repeated detector evidence across a saved sweep series.
    TriageSeries(triage::series::Args),
    /// Check saved follow-up bands and controls against original IQ.
    AnalyzeFollowUp(triage::follow_up::Args),
    /// Identify protocols in saved IQ or a completed sweep.
    Identify(identify::Request),
    /// Maintain a persistent inventory from cellular identification reports.
    CellularInventory(cellular_inventory::Args),
    /// Export bounded full-band IQ ranges from a verified dense event report.
    SliceEvents(event_slices::SliceEvents),
    /// Measure candidate modulation features in a saved IQ clip.
    ProbeWaveform(waveform::ProbeWaveform),
    /// Locate power bursts in a selected band of a saved IQ clip.
    ProbeBursts(waveform::burst::ProbeBursts),
    /// Search a saved IQ interval for repeated cyclic-prefix structure.
    ProbeOfdm(waveform::ofdm::ProbeOfdm),
    /// Search a saved IQ channel for repeated LoRa chirps and an opposite-slope delimiter.
    #[command(name = "probe-lora")]
    ProbeLoRa(lora::ProbeLoRa),
    /// Search multiple LoRa profiles across a completed sweep or series.
    #[command(name = "probe-lora-sweep")]
    ProbeLoRaSweep(triage::lora_sweep::Args),
    /// Decode CRC-valid LoRa frames from one channel in a saved IQ interval.
    #[command(name = "decode-lora")]
    DecodeLoRa(lora::decode::DecodeLoRa),
    /// Decode CRC-valid LoRa frames in a completed sweep or series.
    #[command(name = "decode-lora-sweep")]
    DecodeLoRaSweep(triage::lora_decode_sweep::Args),
    /// Run the bit-exact and floating reference receivers on saved 20 MSps IQ.
    Receive(Receive),
    /// Generate deterministic multi-carrier FM input for host/HDL experiments.
    Fixture(Fixture),
    /// Compile, simulate and generically synthesize HDL using GHDL.
    VerifyHdl {
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long, default_value_t = 120.0)]
        timeout: f64,
    },
    /// Decode the explicit custom-FPGA stream format from a saved file.
    DecodeFpga {
        input: PathBuf,
        #[arg(long)]
        output: Option<PathBuf>,
        /// Validate the complete stream without producing channel IQ or audio.
        #[arg(long)]
        validate_only: bool,
        /// Bound derived output; defaults to one million records.
        #[arg(long)]
        max_records: Option<u64>,
    },
    /// Validate a complete saved profile-2 CONFIG/DATA stream offline on Linux.
    ValidateProfile2 { input: PathBuf },
    /// Analyze saved profile-2 payloads offline with bounded memory.
    ///
    /// The default validates and analyzes the complete file. A DATA-record
    /// limit below the available extent selects and labels a CONFIG-plus-DATA
    /// prefix instead. This action opens no device and performs no USB, FPGA,
    /// RF, bias-tee or TX work.
    AnalyzeProfile2(AnalyzeProfile2),
    /// Validate and relatively analyze saved profile-1 channel samples offline.
    AnalyzeFpga(AnalyzeFpga),
    /// Verify the locally approved Profile-2 FPGA image bundle offline on Linux.
    VerifyProfile2Image {
        /// Strict bundle manifest, relative to the workspace by default.
        #[arg(long)]
        manifest: PathBuf,
        /// Separately recorded 64-character lowercase manifest SHA-256.
        #[arg(long)]
        manifest_sha256: String,
    },
    /// Exercise profile-2 control and guarded session policy with CPU fixtures.
    VerifyProfile2Adapter {
        /// Fixture adapter executable, relative to the workspace by default.
        #[arg(long, default_value = "target/debug/bladerf-profile2-adapter")]
        adapter: PathBuf,
        /// Seconds allowed for each framed fixture transaction (maximum 60).
        #[arg(long, default_value_t = 2.0)]
        timeout: f64,
    },
    /// Open one already loaded profile-2 image and verify typed register control.
    ///
    /// This claims the selected bladeRF USB interface and changes its transport
    /// alternate settings. It does not load an FPGA image, configure RF, capture
    /// samples, enable a bias tee or transmit.
    VerifyProfile2NativeAdapter {
        /// Exact adapter executable to launch; no PATH lookup is used.
        #[arg(long)]
        adapter: PathBuf,
        /// Exact specialized libbladeRF file selected by its trusted digest.
        #[arg(long)]
        library: PathBuf,
        /// Expected 64-character lowercase hexadecimal library SHA-256.
        #[arg(long)]
        sha256: String,
        /// Complete 32-character lowercase hexadecimal bladeRF serial.
        #[arg(long)]
        serial: String,
        /// Seconds allowed for each framed/native transaction (maximum 60).
        #[arg(long, default_value_t = 2.0)]
        timeout: f64,
    },
}

#[derive(Debug, Args)]
struct Capture {
    #[arg(long, default_value_t = 98.0)]
    center_mhz: f64,
    #[arg(long, default_value_t = 0.5)]
    duration: f64,
    #[arg(long, default_value_t = 40.0)]
    gain: f64,
    #[arg(long,default_value_t=1,value_parser=clap::value_parser!(u8).range(1..=2))]
    antenna: u8,
    #[arg(long, value_delimiter = ',')]
    stations: Vec<f64>,
    #[arg(long)]
    output: Option<PathBuf>,
    /// Existing native acquisition tool, built from this workspace.
    #[arg(long)]
    receiver: Option<PathBuf>,
}

#[derive(Clone, Debug, Args)]
struct Receive {
    input: PathBuf,
    #[arg(long, default_value_t = 98.0)]
    center_mhz: f64,
    #[arg(long, value_delimiter = ',', required = true)]
    stations: Vec<f64>,
    #[arg(long, default_value_t = 20_000_000)]
    max_samples: u64,
    #[arg(long, default_value_t = 120.0)]
    timeout: f64,
    #[arg(long)]
    output: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct Survey {
    input: PathBuf,
    #[arg(long, default_value_t = 98.0)]
    center_mhz: f64,
    #[arg(long, default_value_t = 20_000_000)]
    max_samples: u64,
    /// Number of FFT windows distributed across the selected prefix.
    #[arg(long, default_value_t = 128)]
    windows: usize,
    /// Analyze every complete consecutive FFT window in the selected file prefix.
    #[arg(long, conflicts_with = "windows")]
    dense: bool,
    /// Also report time-frequency events from the dense survey in events.json.
    #[arg(long, requires = "dense")]
    events: bool,
    /// Extend event detection to the nominal 20 MHz sampled band.
    #[arg(long, requires = "events")]
    include_band_edges: bool,
    /// Use half-overlapping FFT windows for event detection.
    #[arg(long, requires = "events")]
    overlap_events: bool,
    /// Record all runs of active FFT windows, including activity outside retained components.
    #[arg(long, requires = "events")]
    active_window_ranges: bool,
    #[arg(long)]
    output: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct AnalyzeFpga {
    input: PathBuf,
    /// Optional unverified RF center used only to label spectrum frequencies.
    #[arg(long)]
    center_mhz: Option<f64>,
    /// Analyze an explicit prefix instead of the complete stream.
    #[arg(long)]
    max_records: Option<u64>,
    #[arg(long, default_value_t = 128)]
    windows: usize,
    #[arg(long)]
    output: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct AnalyzeProfile2 {
    /// Saved profile-2 CONFIG/DATA stream to validate and analyze.
    input: PathBuf,
    /// Analyze at most this many DATA records after CONFIG; a shorter selection is a prefix.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    max_data_records: Option<u64>,
    /// Fresh private directory for the terminal analysis.json report.
    #[arg(long)]
    output: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct Fixture {
    #[arg(long, default_value_t = 0.1)]
    duration: f64,
    #[arg(long)]
    output: Option<PathBuf>,
}

fn workspace(explicit: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        let path = path.canonicalize()?;
        ensure!(
            path.join("Cargo.toml").is_file() && path.join("repos/bladeRF").is_dir(),
            "expected this workspace root"
        );
        return Ok(path);
    }
    let cwd = std::env::current_dir()?;
    cwd.ancestors()
        .find(|p| p.join("Cargo.toml").is_file() && p.join("repos/bladeRF").is_dir())
        .map(Path::to_path_buf)
        .context("workspace not found; pass --workspace")
}

fn station_words(center: u64, stations: &[f64]) -> Result<Vec<u32>> {
    ensure!(
        !stations.is_empty() && stations.len() <= 4,
        "select 1..=4 station frequencies"
    );
    let mut words = Vec::new();
    for station in stations {
        center_hz(*station)?;
        let offset = station * 1_000_000.0 - center as f64;
        ensure!(
            offset.abs() <= 8_000_000.0,
            "station must be within the central 16 MHz input window"
        );
        let word = dsp::tuning_word(offset, SAMPLE_RATE)?;
        ensure!(!words.contains(&word), "duplicate station frequencies");
        words.push(word);
    }
    Ok(words)
}

fn run(cli: Cli) -> Result<()> {
    let offline = !matches!(
        cli.command,
        Action::Capture(_)
            | Action::Sweep(_)
            | Action::CaptureFpga(_)
            | Action::CaptureProfile2(_)
            | Action::Doctor
            | Action::VerifyHdl { .. }
            | Action::VerifyProfile2NativeAdapter { .. }
    );
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    ctrlc::set_handler(move || flag.store(true, Ordering::Relaxed))?;
    if let Action::Sweep(args) = &cli.command
        && args.plan_only
    {
        return sweep::print_plan(args, &stop);
    }
    let root = if offline && cli.workspace.is_none() {
        workspace(None).or_else(|_| std::env::current_dir())?
    } else {
        workspace(cli.workspace)?
    };
    match cli.command {
        Action::Doctor => {
            for name in ["ghdl", "quartus_sh", "nios2-bsp"] {
                let present = std::env::var_os("PATH").is_some_and(|paths| {
                    std::env::split_paths(&paths).any(|directory| {
                        fs::metadata(directory.join(name))
                            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                    })
                });
                println!("{name}: {}", if present { "available" } else { "missing" });
            }
            println!(
                "Native acquisition binary: {}",
                root.join("target/release/bladerf-lab").is_file()
            );
            println!(
                "No radio opened. Tool availability does not establish a fitted or loaded FPGA design."
            );
        }
        Action::Capture(args) => capture(&root, args, &stop)?,
        Action::Sweep(args) => sweep::run(&root, *args, &stop)?,
        Action::SweepCoverage(args) => triage::coverage::run(&root, args, &stop)?,
        Action::SweepScorecard(args) => triage::scorecard::run(&root, args, &stop)?,
        Action::TriageSweep(args) => triage::run(&root, args, &stop)?,
        Action::TriageSeries(args) => triage::series::run(&root, args, &stop)?,
        Action::AnalyzeFollowUp(args) => triage::follow_up::run(&root, args, &stop)?,
        Action::Identify(request) => request.run(&root, &stop)?,
        Action::CellularInventory(args) => args.run(&root, &stop)?,
        Action::CaptureFpga(args) => fpga_capture::capture(&root, args, &stop)?,
        Action::CaptureProfile2(args) => {
            let receipt = profile2_session::capture(&root, args, Arc::clone(&stop))?;
            println!(
                "Profile-2 receive session completed on {}; durable capture and stock-restoration evidence: {}. No FPGA flash, transmit stream, or bias tee was enabled.",
                receipt.receiver(),
                receipt.output().display()
            );
        }
        Action::Receive(args) => args.run(&root, &stop)?,
        Action::Survey(args) => args.run(&root, &stop)?,
        Action::SliceEvents(args) => event_slices::export(&root, &args, &stop)?,
        Action::ProbeWaveform(args) => waveform::probe(&root, &args, &stop)?,
        Action::ProbeLoRa(args) => lora::probe(&root, args, &stop)?,
        Action::ProbeLoRaSweep(args) => triage::lora_sweep::probe(&root, args, &stop)?,
        Action::DecodeLoRa(args) => lora::decode::run(&root, args, &stop)?,
        Action::DecodeLoRaSweep(args) => triage::lora_decode_sweep::decode(&root, args, &stop)?,
        Action::ProbeBursts(args) => waveform::burst::probe(&root, &args, &stop)?,
        Action::ProbeOfdm(args) => waveform::ofdm::probe(&root, &args, &stop)?,
        Action::Fixture(args) => args.run(&root, &stop)?,
        Action::VerifyHdl { output, timeout } => {
            let timeout = budget(timeout, 600.0)?;
            let output = directory(&root, output.as_deref(), "artifacts/rf-observatory/hdl")?;
            json_file(
                &output.join("request.json"),
                &json!({"tool":"GHDL","purpose":"simulation_and_generic_synthesis_not_quartus_fit_or_loaded_gateware"}),
            )?;
            let summary = gateware::verify_hdl_with_cancel(&root, &output, timeout, &stop)?;
            println!("{}", serde_json::to_string_pretty(&summary)?);
            println!("Output: {}", output.display());
        }
        Action::DecodeFpga {
            input,
            output,
            validate_only,
            max_records,
        } => {
            ensure!(
                !validate_only || max_records.is_none(),
                "--max-records is only valid when producing derived outputs"
            );
            let derived_limit = if validate_only {
                None
            } else {
                let limit = max_records.unwrap_or(1_000_000);
                ensure!(
                    (1..=1_000_000).contains(&limit),
                    "max records must be 1..=1000000"
                );
                Some(limit)
            };
            let input = input.canonicalize()?;
            let output = directory(
                &root,
                output.as_deref(),
                "artifacts/rf-observatory/fpga-stream",
            )?;
            let summary = if validate_only {
                transport::validate(&input, &stop)?
            } else {
                transport::decode(
                    &input,
                    &output,
                    derived_limit.context("derived record limit")?,
                    &stop,
                )?
            };
            json_file(&output.join("stream.json"), &summary)?;
            println!(
                "{} {} custom-format records. Output: {}",
                if validate_only {
                    "Validated"
                } else {
                    "Decoded"
                },
                summary.records,
                output.display()
            );
        }
        Action::ValidateProfile2 { input } => {
            ensure!(
                !stop.load(Ordering::Relaxed),
                "profile-2 file validation was interrupted before opening the input"
            );
            let validated = transport_v2::validate_file(&input, &stop)?;
            println!(
                "Validated one CONFIG and {} profile-2 DATA records: epoch {}, {}, source indices {}..={}, {} bytes, SHA-256 {}. This was offline file validation only.",
                validated.data_records,
                validated.config.epoch,
                if validated.config.status.rx2 {
                    "RX2"
                } else {
                    "RX1"
                },
                validated.first_source_index,
                validated.last_source_index,
                validated.processed_bytes,
                validated.processed_sha256
            );
        }
        Action::AnalyzeProfile2(args) => args.run(&root, &stop)?,
        Action::AnalyzeFpga(args) => args.run(&root, &stop)?,
        Action::VerifyProfile2Image {
            manifest,
            manifest_sha256,
        } => {
            let manifest = root.join(manifest);
            let report = profile2_image::verify(&root, &manifest, &manifest_sha256, &stop)?;
            println!(
                "Qualified profile-2 image verified offline: {} bytes, SHA-256 {}. Manifest: {} (SHA-256 {}). No device was opened and no FPGA, USB, RF, capture, bias-tee or TX operation was performed.",
                report.image_bytes(),
                report.image_sha256(),
                report.manifest().display(),
                report.manifest_sha256()
            );
            println!("Image at verification time: {}", report.image().display());
        }
        Action::VerifyProfile2Adapter { adapter, timeout } => {
            let timeout = budget(
                timeout,
                bladerf_profile2_ipc::MAX_TRANSACTION_TIMEOUT.as_secs_f64(),
            )?;
            let adapter = root.join(adapter);
            let applied = profile2_adapter::verify_fixture(&adapter, timeout)?;
            profile2_session::verify_policy()?;
            println!(
                "Profile-2 fixture verified through Controller: epoch {}, words {:08x?}. The guarded session policy also passed same-handle stock restoration and ambiguous-load fresh-worker recovery models. This action used only CPU fixtures and performed no device, USB, FPGA-load, RF, capture, bias-tee, flash or TX operation.",
                applied.epoch(),
                applied.phase_words()
            );
        }
        Action::VerifyProfile2NativeAdapter {
            adapter,
            library,
            sha256,
            serial,
            timeout,
        } => {
            let timeout = budget(
                timeout,
                bladerf_profile2_ipc::MAX_TRANSACTION_TIMEOUT.as_secs_f64(),
            )?;
            ensure!(
                !stop.load(Ordering::Relaxed),
                "native profile-2 verification was interrupted before startup"
            );
            let adapter = root.join(adapter);
            let library = root.join(library);
            let applied = profile2_adapter::verify_native(
                &adapter, &library, &sha256, &serial, timeout, &stop,
            )?;
            println!(
                "Profile-2 native register control verified through Controller: epoch {}, words {:08x?}. The child claimed USB, changed its transport alternate settings and changed only allowlisted profile-2 registers; this action did not load an FPGA image, configure RF, capture, enable a bias tee or transmit.",
                applied.epoch(),
                applied.phase_words()
            );
        }
    }
    Ok(())
}

fn capture(root: &Path, args: Capture, stop: &AtomicBool) -> Result<()> {
    let center = center_hz(args.center_mhz)?;
    let settings = acquisition::Settings::new(center, args.duration, args.antenna, args.gain)?;
    if !args.stations.is_empty() {
        station_words(center, &args.stations)?;
    }
    let program = acquisition::resolve_program(root, args.receiver.as_deref())?;
    let output = directory(root, args.output.as_deref(), "captures/rf-observatory")?;
    let window = acquisition::record(root, &program, &output, settings, stop)?;
    if !args.stations.is_empty() {
        let words = station_words(window.center_hz, &args.stations)?;
        let report = receiver::receive(
            &window.iq,
            &output,
            &words,
            settings.samples,
            Duration::from_secs(120),
            stop,
        )?;
        json_file(&output.join("receive.json"), &report)?;
    }
    let mut stdout = std::io::stdout().lock();
    writeln!(
        stdout,
        "Recorded {} complex samples. Output: {}",
        settings.samples,
        output.display()
    )?;
    stdout.flush().context("flush capture result")
}

/// Run the executable entry point with process arguments and a Ctrl-C handler.
///
/// Argument errors, help and version requests can exit the process during parsing.
/// For in-process decoding, use [`identify::Request::run`].
pub fn run_cli() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
