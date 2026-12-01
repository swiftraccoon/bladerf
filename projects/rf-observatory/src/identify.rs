//! Identify protocols in a saved recording or a completed sweep.
//!
//! The same admitted request drives command-line and in-process replay. A call
//! reads finite input and writes a new report at the path selected by the caller.
//! It never initializes the radio or installs a process-wide interrupt handler.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};

use crate::{
    MAX_CENTER_HZ, MAX_SAMPLES, MIN_CENTER_HZ, SAMPLE_RATE, adsb, ais, aprs, dect, dmr, efergy,
    gsm, halow, lte, morse, nr, ook, rds, rs41, scm, tpms, triage, uat, wh51, ws90,
};

/// Default number of detailed channel-frame observations per report.
pub(crate) const DEFAULT_RETAINED_FRAMES: usize = 256;
/// Maximum detailed channel-frame observations retained in memory.
pub(crate) const MAX_RETAINED_FRAMES: usize = 4_096;

/// File and tuner geometry of a little-endian SC16 Q11 recording.
#[derive(Debug, Clone, clap::Args)]
pub struct Recording {
    /// Saved complex samples, interleaved I then Q.
    pub input: PathBuf,
    /// Measured center of the original acquisition in hertz.
    #[arg(long)]
    pub center_hz: u64,
    /// Original complex samples per second. Supported rates depend on the decoder.
    #[arg(long, default_value_t = SAMPLE_RATE)]
    pub sample_rate_hz: u32,
}

/// Frame decoder operating on one explicitly selected RF channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelProtocol {
    /// VHF automatic identification system.
    Ais,
    /// Digital Enhanced Cordless Telecommunications fixed-part broadcast.
    Dect,
    /// Digital Mobile Radio voice link control.
    Dmr,
    /// Two-megahertz IEEE 802.11ah beacon.
    Halow,
    /// Vaisala RS41 status frame.
    Rs41,
    /// Legacy standard consumption message.
    Scm,
    /// SCM+ endpoint frame.
    ScmPlus,
}

#[derive(Debug, clap::Args)]
pub(crate) struct ChannelRecording {
    #[command(flatten)]
    pub(crate) recording: Recording,
    /// Nominal decoder channel center in hertz.
    #[arg(long, value_parser = clap::value_parser!(u64).range(MIN_CENTER_HZ..=MAX_CENTER_HZ))]
    pub(crate) channel_hz: u64,
    /// Maximum original-rate samples from the beginning of the recording.
    #[arg(long, default_value_t = MAX_SAMPLES, value_parser = clap::value_parser!(u64).range(1..=MAX_SAMPLES))]
    pub(crate) max_samples: u64,
    /// Maximum retained frame observations.
    #[arg(long, default_value_t = DEFAULT_RETAINED_FRAMES, value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..=MAX_RETAINED_FRAMES as u64))]
    pub(crate) max_frames: usize,
    /// New private JSON report file in an existing directory.
    #[arg(long)]
    pub(crate) output: PathBuf,
}

/// A validated command selection for offline signal identification.
#[derive(Debug, Parser)]
#[command(name = "identify")]
pub struct Request {
    #[command(subcommand)]
    source: Input,
}

#[derive(Debug, Subcommand)]
enum Input {
    /// Decode one SC16 Q11 recording with the supplied RF geometry.
    #[command(subcommand)]
    Iq(RecordingDecoder),
    /// Decode one completed sweep.
    #[command(subcommand)]
    Sweep(SweepDecoder),
    /// Decode an ordered series of completed sweeps.
    #[command(subcommand)]
    Series(SweepDecoder),
}

#[derive(Clone, Copy)]
pub(crate) enum SweepKind {
    Single,
    Series,
}

impl SweepKind {
    pub(crate) fn is_series(self) -> bool {
        matches!(self, Self::Series)
    }
}

/// A directory holding one completed sweep or an ordered series of sweeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SavedSweep {
    /// Directory containing a terminal sweep receipt.
    Single(PathBuf),
    /// Directory containing the complete series receipt and its passes.
    Series(PathBuf),
}

impl Request {
    /// Select a frame decoder and an explicit RF channel in a saved recording.
    ///
    /// Uses the same bounded prefix and retained-frame defaults as the CLI.
    /// Decoder-specific geometry is checked when executing the request.
    ///
    /// # Errors
    /// Returns an error for a zero sample rate or a frequency outside the
    /// supported tuning range, allowing the acquisition readback tolerance for
    /// the measured center.
    ///
    /// ```no_run
    /// use rf_observatory::identify::{ChannelProtocol, Recording, Request};
    /// use std::{path::Path, sync::atomic::AtomicBool};
    ///
    /// let iq = Recording { input: "radio.sc16q11".into(), center_hz: 162_400_000, sample_rate_hz: 20_000_000 };
    /// Request::channel(iq, ChannelProtocol::Ais, 161_975_000, "ais.json")?
    ///     .run(Path::new("."), &AtomicBool::new(false))?;
    /// # Ok::<(), anyhow::Error>(())
    /// ```
    pub fn channel(
        recording: Recording,
        protocol: ChannelProtocol,
        channel_hz: u64,
        output: impl Into<PathBuf>,
    ) -> Result<Self> {
        let supported = MIN_CENTER_HZ..=MAX_CENTER_HZ;
        ensure!(
            crate::receiver::valid_center_readback(recording.center_hz)
                && supported.contains(&channel_hz),
            "recording center and channel must be in the supported tuning range"
        );
        ensure!(recording.sample_rate_hz > 0, "sample rate must be positive");
        let options = ChannelRecording {
            recording,
            channel_hz,
            max_samples: MAX_SAMPLES,
            max_frames: DEFAULT_RETAINED_FRAMES,
            output: output.into(),
        };
        let decoder = match protocol {
            ChannelProtocol::Dmr => RecordingDecoder::Dmr(options),
            ChannelProtocol::Dect => RecordingDecoder::Dect(options),
            ChannelProtocol::Halow => RecordingDecoder::Halow(options),
            ChannelProtocol::Scm => RecordingDecoder::Scm(options),
            ChannelProtocol::ScmPlus => RecordingDecoder::ScmPlus(options),
            ChannelProtocol::Ais => RecordingDecoder::Ais(options),
            ChannelProtocol::Rs41 => RecordingDecoder::Rs41(options),
        };
        Ok(Self {
            source: Input::Iq(decoder),
        })
    }

    /// Replay several protocols selected by a versioned signal profile.
    ///
    /// The profile supplies the same bounded channel and protocol selections used
    /// by capture planning. Inputs are checked when [`Self::run`] executes.
    ///
    /// ```no_run
    /// use rf_observatory::identify::{Request, SavedSweep};
    /// use std::{path::Path, sync::atomic::AtomicBool};
    ///
    /// let capture = SavedSweep::Series("captures/survey".into());
    /// let replay = Request::from_profile(capture, "profiles/aviation.json", "reports/aviation.json");
    /// replay.run(Path::new("."), &AtomicBool::new(false))?;
    /// # Ok::<(), anyhow::Error>(())
    /// ```
    pub fn from_profile(
        capture: SavedSweep,
        profile: impl Into<PathBuf>,
        output: impl Into<PathBuf>,
    ) -> Self {
        let decoder = |directory| {
            SweepDecoder::Combined(Box::new(triage::replay::Args::from_profile_file(
                directory,
                profile.into(),
                output.into(),
            )))
        };
        let source = match capture {
            SavedSweep::Single(path) => Input::Sweep(decoder(path)),
            SavedSweep::Series(path) => Input::Series(decoder(path)),
        };
        Self { source }
    }

    /// Decode the source and publish its report using bounded, synchronous I/O.
    ///
    /// Relative paths are resolved against `root`. Set `stop` to cancel work.
    /// Each decoder documents its evidence and publication behavior in its guide.
    ///
    /// # Errors
    /// Returns an error for invalid capture geometry, unreadable or changing
    /// input, budget exhaustion, interruption or report publication failure.
    pub fn run(self, root: &Path, stop: &AtomicBool) -> Result<()> {
        match self.source {
            Input::Iq(decoder) => decoder.run(root, stop),
            Input::Sweep(decoder) => decoder.run(root, SweepKind::Single, stop),
            Input::Series(decoder) => decoder.run(root, SweepKind::Series, stop),
        }
    }
}

#[derive(Debug, Subcommand)]
enum RecordingDecoder {
    /// Decode APRS-format AX.25 frames on one channel in saved IQ.
    Aprs(aprs::IdentifyAprs),
    /// Identify full DMR Voice Link Control in headers and terminators on one saved channel.
    Dmr(ChannelRecording),
    /// Identify DECT fixed-part broadcasts on one saved channel.
    Dect(ChannelRecording),
    /// Identify Wi-Fi HaLow 2 MHz S1G beacons on one saved channel.
    Halow(ChannelRecording),
    /// Identify legacy Itron SCM endpoints on one saved channel.
    Scm(ChannelRecording),
    /// Identify Itron SCM+ endpoints on one saved channel.
    ScmPlus(ChannelRecording),
    /// Identify VHF AIS stations on one saved channel.
    Ais(ChannelRecording),
    /// Identify supported 433 MHz OOK sensors in one saved IQ channel.
    Ook(ook::Args),
    /// Identify Efergy e2-compatible transmitters on one saved IQ channel.
    Efergy(efergy::Args),
    /// Decode WH51-format FSK packets on one saved IQ channel.
    Wh51(wh51::Args),
    /// Decode WS90-format FSK packets on one saved IQ channel.
    Ws90(ws90::Args),
    /// Identify supported Pacific TPMS frames on one saved IQ channel.
    Tpms(tpms::Args),
    /// Identify Vaisala RS41 radiosondes on one saved IQ channel.
    Rs41(ChannelRecording),
    /// Decode validated broadcast FM RDS groups and text from one saved channel.
    Rds(rds::Args),
    /// Identify LTE cells from broadcast synchronization in saved IQ.
    Lte(lte::Args),
    /// Identify NB-IoT FDD cells from NPSS/NSSS synchronization in saved IQ.
    NbIot(lte::nbiot::Args),
    /// Identify a GSM BCCH carrier and decode broadcast system information.
    Gsm(gsm::Args),
    /// Identify LTE cells across a carrier grid in one pass over saved IQ.
    LteRaster(lte::raster::Args),
    /// Identify repeated 5G NR broadcast synchronization in one saved IQ channel.
    Nr(nr::Args),
    /// Decode Morse from keyed RF or a selected narrowband FM tone in saved IQ.
    Morse(morse::Args),
    /// Recover validated 1090 MHz extended squitter frames from saved IQ.
    Adsb(adsb::Args),
    /// Recover verified 978 MHz UAT airborne frames from saved IQ.
    Uat(uat::Args),
}

impl RecordingDecoder {
    fn run(self, root: &Path, stop: &AtomicBool) -> Result<()> {
        match self {
            Self::Aprs(args) => aprs::identify(root, args, stop),
            Self::Dmr(args) => dmr::identify(root, args, stop),
            Self::Dect(args) => dect::identify(root, args, stop),
            Self::Halow(args) => halow::identify(root, args, stop),
            Self::Scm(args) => scm::identify(root, args, scm::Format::Legacy, stop),
            Self::ScmPlus(args) => scm::identify(root, args, scm::Format::Plus, stop),
            Self::Ais(args) => ais::identify(root, args, stop),
            Self::Ook(args) => ook::identify(root, args, stop),
            Self::Efergy(args) => efergy::identify(root, args, stop),
            Self::Wh51(args) => wh51::identify(root, args, stop),
            Self::Ws90(args) => ws90::identify(root, args, stop),
            Self::Tpms(args) => tpms::identify(root, args, stop),
            Self::Rs41(args) => rs41::identify(root, args, stop),
            Self::Rds(args) => rds::identify(root, args, stop),
            Self::Lte(args) => lte::identify(root, args, stop),
            Self::NbIot(args) => lte::nbiot::identify(root, args, stop),
            Self::Gsm(args) => args.run(root, stop),
            Self::LteRaster(args) => lte::raster::identify(root, args, stop),
            Self::Nr(args) => nr::identify(root, args, stop),
            Self::Morse(args) => morse::identify(root, args, stop),
            Self::Adsb(args) => adsb::identify(root, args, stop),
            Self::Uat(args) => uat::identify(root, args, stop),
        }
    }
}

#[derive(Debug, Subcommand)]
enum SweepDecoder {
    /// Replay multiple selected decoders from a shared source read.
    Combined(Box<triage::replay::Args>),
    /// Decode APRS channels in eligible dwells of a completed sweep or series.
    Aprs(triage::aprs_sweep::Args),
    /// Identify full DMR Voice Link Control across a completed sweep or series.
    Dmr(triage::channel_sweep::Args),
    /// Search a guarded 12.5 kHz DMR channel grid in a completed sweep or series.
    DmrRaster(triage::dmr_raster::Args),
    /// Identify DECT fixed-part broadcasts across a completed sweep or series.
    Dect(triage::channel_sweep::Args),
    /// Identify Wi-Fi HaLow 2 MHz S1G beacons across a completed sweep or series.
    Halow(triage::channel_sweep::Args),
    /// Identify legacy Itron SCM endpoints across a completed sweep or series.
    Scm(triage::channel_sweep::Args),
    /// Identify Itron SCM+ endpoints across a completed sweep or series.
    ScmPlus(triage::channel_sweep::Args),
    /// Identify VHF AIS stations across a completed sweep or series.
    Ais(triage::channel_sweep::Args),
    /// Identify supported OOK sensors across a completed sweep or series.
    Ook(triage::ook_sweep::Args),
    /// Identify Efergy e2-compatible transmitters across a completed sweep or series.
    Efergy(triage::sensor_sweep::Args),
    /// Decode WH51-format packets across a completed sweep or series.
    Wh51(triage::sensor_sweep::Args),
    /// Decode WS90-format packets across a completed sweep or series.
    Ws90(triage::sensor_sweep::Args),
    /// Identify supported Pacific TPMS frames across a completed sweep or series.
    Tpms(triage::sensor_sweep::Args),
    /// Identify Vaisala RS41 radiosondes across a completed sweep or series.
    Rs41(triage::sensor_sweep::Args),
    /// Search a Vaisala RS41 channel raster in a completed sweep or series.
    Rs41Raster(triage::rs41_raster::Args),
    /// Decode broadcast FM RDS stations in a completed sweep or series.
    Rds(triage::rds_sweep::Args),
    /// Identify LTE cells and carrier coverage in a completed sweep or series.
    Lte(triage::lte_sweep::Args),
    /// Identify 5G NR synchronization profiles across a completed sweep or series.
    Nr(triage::nr_sweep::Args),
    /// Decode configured Morse profiles in a completed sweep or series.
    Morse(triage::morse_sweep::Args),
    /// Recover validated 1090 MHz frames from a completed sweep or series.
    Adsb(triage::adsb_sweep::Args),
    /// Recover verified 978 MHz UAT airborne frames from a completed sweep or series.
    Uat(triage::channel_sweep::CaptureArgs),
}

impl SweepDecoder {
    fn run(self, root: &Path, kind: SweepKind, stop: &AtomicBool) -> Result<()> {
        match self {
            Self::Combined(options) => triage::replay::run(root, kind, *options, stop),
            Self::Aprs(args) => triage::aprs_sweep::identify(root, kind, args, stop),
            Self::Dmr(args) => triage::channel_sweep::identify(
                root,
                kind,
                args,
                triage::channel_sweep::Protocol::Dmr,
                stop,
            ),
            Self::DmrRaster(args) => triage::dmr_raster::identify(root, kind, args, stop),
            Self::Dect(args) => triage::channel_sweep::identify(
                root,
                kind,
                args,
                triage::channel_sweep::Protocol::Dect,
                stop,
            ),
            Self::Halow(args) => triage::channel_sweep::identify(
                root,
                kind,
                args,
                triage::channel_sweep::Protocol::Halow,
                stop,
            ),
            Self::Scm(args) => triage::channel_sweep::identify(
                root,
                kind,
                args,
                triage::channel_sweep::Protocol::Scm,
                stop,
            ),
            Self::ScmPlus(args) => triage::channel_sweep::identify(
                root,
                kind,
                args,
                triage::channel_sweep::Protocol::ScmPlus,
                stop,
            ),
            Self::Ais(args) => triage::channel_sweep::identify(
                root,
                kind,
                args,
                triage::channel_sweep::Protocol::Ais,
                stop,
            ),
            Self::Ook(args) => triage::ook_sweep::run(root, kind, args, stop),
            Self::Efergy(args) => triage::sensor_sweep::run(
                root,
                kind,
                args,
                triage::sensor_sweep::Sensor::Efergy,
                stop,
            ),
            Self::Wh51(args) => triage::sensor_sweep::run(
                root,
                kind,
                args,
                triage::sensor_sweep::Sensor::Wh51,
                stop,
            ),
            Self::Ws90(args) => triage::sensor_sweep::run(
                root,
                kind,
                args,
                triage::sensor_sweep::Sensor::Ws90,
                stop,
            ),
            Self::Tpms(args) => triage::sensor_sweep::run(
                root,
                kind,
                args,
                triage::sensor_sweep::Sensor::Tpms,
                stop,
            ),
            Self::Rs41(args) => triage::sensor_sweep::run(
                root,
                kind,
                args,
                triage::sensor_sweep::Sensor::Rs41,
                stop,
            ),
            Self::Rs41Raster(args) => triage::rs41_raster::identify(root, kind, args, stop),
            Self::Rds(args) => triage::rds_sweep::identify(root, kind, args, stop),
            Self::Lte(args) => triage::lte_sweep::identify(root, kind, args, stop),
            Self::Nr(args) => triage::nr_sweep::identify(root, kind, args, stop),
            Self::Morse(args) => triage::morse_sweep::identify(root, kind, args, stop),
            Self::Adsb(args) => triage::adsb_sweep::identify(root, kind, args, stop),
            Self::Uat(args) => triage::channel_sweep::identify_uat(root, kind, args, stop),
        }
    }
}
