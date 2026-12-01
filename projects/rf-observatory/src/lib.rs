//! Wideband capture, saved-IQ analysis and FPGA verification for bladeRF.
//!
//! Use [`identify::Request`] to decode a saved channel or replay a signal profile
//! over a completed sweep. The caller supplies the working directory and
//! cancellation flag. See [`identify`] for supported inputs and examples.
//!
//! The executable also runs live acquisition and checks FPGA transports.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod acquisition;
mod adsb;
mod ais;
mod aprs;
mod cellular_inventory;
mod cli;
mod dect;
mod dmr;
mod dsp;
mod ecowitt;
mod efergy;
mod event_slices;
mod file_pin;
mod fpga_analysis;
mod fpga_capture;
mod gateware;
mod gsm;
mod halow;
pub mod identify;
mod lora;
mod lte;
mod morse;
mod nr;
mod ook;
mod private_output;
mod profile2_adapter;
mod profile2_analysis;
mod profile2_control;
mod profile2_image;
mod profile2_session;
mod rds;
mod receiver;
mod rs41;
mod scm;
mod signal_profile;
mod spectrum;
mod sweep;
mod tpms;
mod transport;
mod transport_v2;
mod triage;
mod uat;
mod waveform;
mod wh51;
mod ws90;

pub use cli::run_cli;

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use time::{UtcDateTime, macros::format_description};

pub(crate) use bladerf_sweep::{MAX_CENTER_HZ, MIN_CENTER_HZ};
const SAMPLE_RATE: u32 = 20_000_000;
const MAX_SAMPLES: u64 = 200_000_000;

fn directory(root: &Path, chosen: Option<&Path>, category: &str) -> Result<PathBuf> {
    let path = root.join(match chosen {
        Some(path) => path.to_owned(),
        None => Path::new(category).join(UtcDateTime::now().format(format_description!(
            version = 2,
            "[year][month][day]T[hour][minute][second].[subsecond digits:6]Z"
        ))?),
    });
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    DirBuilder::new()
        .mode(0o700)
        .create(&path)
        .with_context(|| {
            format!(
                "create new output {}; existing output is preserved",
                path.display()
            )
        })?;
    path.canonicalize().context("resolve output directory")
}

fn new_file(path: &Path) -> Result<File> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("create {}", path.display()))
}

fn json_file(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut file = BufWriter::new(new_file(path)?);
    serde_json::to_writer_pretty(&mut file, value)?;
    file.write_all(b"\n")?;
    file.flush()?;
    file.get_ref().sync_all()?;
    Ok(())
}

fn budget(seconds: f64, maximum: f64) -> Result<Duration> {
    ensure!(
        seconds.is_finite() && seconds > 0.0 && seconds <= maximum,
        "timeout/duration must be finite, positive and at most {maximum} seconds"
    );
    Ok(Duration::from_secs_f64(seconds))
}

fn center_hz(mhz: f64) -> Result<u64> {
    ensure!(
        mhz.is_finite()
            && (MIN_CENTER_HZ as f64 / 1_000_000.0..=MAX_CENTER_HZ as f64 / 1_000_000.0)
                .contains(&mhz),
        "center must be 70..=6000 MHz"
    );
    Ok((mhz * 1_000_000.0).round() as u64)
}
