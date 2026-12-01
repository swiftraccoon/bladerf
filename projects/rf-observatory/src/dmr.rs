//! Identify DMR voice link-control addresses in saved IQ.

mod demod;
mod frame;
pub(crate) mod raster;

use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, ensure};
use serde::Serialize;

use crate::dsp::{Iq16, NarrowFskChannel};
use crate::identify::{ChannelRecording, MAX_RETAINED_FRAMES};
use crate::{MAX_SAMPLES, SAMPLE_RATE, file_pin, private_output, receiver};

/// One-sided margin around a selected DMR carrier.
pub(crate) const CHANNEL_HALF_WIDTH_HZ: u64 = NarrowFskChannel::HALF_WIDTH_HZ;
/// Smallest saved 20 MSps interval that fits one 132-symbol physical burst.
pub(crate) const MIN_SWEEP_SAMPLES: u64 =
    (SAMPLE_RATE as u64 * (frame::BURST_BITS / 2) as u64).div_ceil(demod::BAUD);
/// Nominal dwell with room for one burst and its filter margins.
pub(crate) const FRAME_DWELL_MS: u64 = 30;
const IQ_BYTES: u64 = 4;

#[derive(Serialize)]
struct Observation {
    first_input_sample: u64,
    end_input_sample_exclusive: u64,
    estimated_carrier_offset_hz: i32,
    spectrum_inverted: bool,
    #[serde(flatten)]
    link_control: frame::VoiceLinkControl,
}

impl Observation {
    fn from_packet(
        frame: demod::Packet,
        stride: u64,
        delay: f64,
        analyzed_samples: u64,
    ) -> Option<Self> {
        let input_sample = |index: f64| ((index + 1.0) * stride as f64 - 1.0 - delay).round();
        let first = input_sample(frame.first_sample);
        let end = input_sample(frame.end_sample_exclusive);
        (first >= 0.0 && end <= analyzed_samples as f64).then_some(Self {
            first_input_sample: first as u64,
            end_input_sample_exclusive: end as u64,
            estimated_carrier_offset_hz: frame.carrier_offset_hz.round() as i32,
            spectrum_inverted: frame.spectrum_inverted,
            link_control: frame.link_control,
        })
    }
}

/// Source-bound observations from one DMR channel and IQ prefix.
#[derive(Serialize)]
pub(crate) struct Report {
    schema_version: u32,
    operation: &'static str,
    identifier_scope: &'static str,
    sample_format: &'static str,
    center_frequency_hz: u64,
    channel_frequency_hz: u64,
    sample_rate_hz: u32,
    demodulated_sample_rate_hz: u32,
    source_samples: u64,
    analyzed_samples: u64,
    analyzed_iq_sha256: String,
    sync_candidates: usize,
    validated_frames: usize,
    omitted_valid_frames: usize,
    frames: Vec<Observation>,
}

impl Report {
    /// Number of integrity-checked physical bursts.
    pub(crate) fn validated_frames(&self) -> usize {
        self.validated_frames
    }

    /// Number of detailed observations retained.
    pub(crate) fn retained_frames(&self) -> usize {
        self.frames.len()
    }
}

/// RF geometry for one DMR channel in a saved capture.
#[derive(Clone, Copy)]
pub(crate) struct Channel {
    pub(crate) center_hz: u64,
    pub(crate) channel_hz: u64,
    pub(crate) sample_rate_hz: u32,
}

impl Channel {
    /// Check sample rate, usable band edges and the wideband center guard.
    pub(crate) fn is_covered(self) -> bool {
        receiver::valid_center_readback(self.center_hz)
            && self.channel_hz != 0
            && NarrowFskChannel::is_covered(
                self.sample_rate_hz,
                self.center_hz.abs_diff(self.channel_hz),
            )
    }

    /// Read one bounded prefix and count each verified link-control burst.
    /// A zero retention limit keeps aggregate evidence only.
    ///
    /// # Errors
    /// Rejects invalid geometry or IQ, incomplete reads, or interruption.
    pub(crate) fn replay(
        self,
        input: &mut dyn Read,
        source_samples: u64,
        sample_limit: u64,
        max_frames: usize,
        stop: &AtomicBool,
    ) -> Result<Report> {
        let mut stream = self.start(source_samples, sample_limit, max_frames)?;
        let analyzed_iq_sha256 =
            receiver::read_q11_prefix(input, stream.analyzed_samples, stop, |sample, index| {
                stream.push(sample, index);
                Ok(())
            })?;
        check_stop(stop)?;
        Ok(stream.finish(analyzed_iq_sha256, max_frames))
    }

    /// Start decoding one channel from a bounded prefix at sample zero.
    ///
    /// # Errors
    /// Rejects invalid channel geometry or frame retention limits.
    pub(crate) fn start(
        self,
        source_samples: u64,
        sample_limit: u64,
        max_frames: usize,
    ) -> Result<Stream> {
        ensure!(
            self.is_covered(),
            "DMR channel lies outside the supported receive geometry"
        );
        ensure!(
            max_frames <= MAX_RETAINED_FRAMES,
            "invalid DMR frame retention cap"
        );
        let offset_hz = self.channel_hz as i64 - self.center_hz as i64;
        let channel = NarrowFskChannel::interpolated(self.sample_rate_hz, offset_hz)?;
        let stride = channel.stride();
        let decoder = demod::Decoder::new(channel.rate_hz());
        let delay = channel.delay_input_samples() as f64 + decoder.delay_samples() * stride as f64;
        Ok(Stream {
            geometry: self,
            source_samples,
            analyzed_samples: source_samples.min(sample_limit),
            channel,
            decoder,
            stride,
            delay,
            max_frames,
            validated_frames: 0,
            frames: Vec::new(),
        })
    }
}

/// DMR demodulator and retained observations for one replay prefix.
pub(crate) struct Stream {
    geometry: Channel,
    source_samples: u64,
    analyzed_samples: u64,
    channel: NarrowFskChannel,
    decoder: demod::Decoder,
    stride: u64,
    delay: f64,
    max_frames: usize,
    validated_frames: usize,
    frames: Vec<Observation>,
}

impl Stream {
    /// Feed the next validated original-rate sample and its index in the prefix.
    pub(crate) fn push(&mut self, sample: Iq16, index: u64) {
        if let Some(iq) = self.channel.push(sample)
            && let Some(frame) = self.decoder.push(iq, index / self.stride)
            && let Some(observation) =
                Observation::from_packet(frame, self.stride, self.delay, self.analyzed_samples)
        {
            self.validated_frames += 1;
            if self.frames.len() < self.max_frames {
                self.frames.push(observation);
            }
        }
    }

    /// Bind the consumed IQ prefix and apply the remaining report retention limit.
    pub(crate) fn finish(mut self, analyzed_iq_sha256: String, retained_limit: usize) -> Report {
        self.frames.truncate(retained_limit);
        Report {
            schema_version: 1,
            operation: "identify_dmr_in_saved_iq",
            identifier_scope: "dmr_configured_addresses",
            sample_format: "SC16_Q11_LE",
            center_frequency_hz: self.geometry.center_hz,
            channel_frequency_hz: self.geometry.channel_hz,
            sample_rate_hz: self.geometry.sample_rate_hz,
            demodulated_sample_rate_hz: self.channel.rate_hz(),
            source_samples: self.source_samples,
            analyzed_samples: self.analyzed_samples,
            analyzed_iq_sha256,
            sync_candidates: self.decoder.synchronizations(),
            validated_frames: self.validated_frames,
            omitted_valid_frames: self.validated_frames - self.frames.len(),
            frames: self.frames,
        }
    }
}

fn check_stop(stop: &AtomicBool) -> Result<()> {
    ensure!(!stop.load(Ordering::Relaxed), "DMR replay interrupted");
    Ok(())
}

/// Decode saved IQ and privately publish its source-bound DMR report.
///
/// # Errors
/// Rejects invalid or changed input, interruption, and publication failures.
pub(crate) fn identify(root: &Path, args: ChannelRecording, stop: &AtomicBool) -> Result<()> {
    check_stop(stop)?;
    let source = root.join(args.recording.input);
    let output = root.join(args.output);
    let (mut input, length) = file_pin::open_regular(&source, MAX_SAMPLES * IQ_BYTES)?;
    let before = input.metadata()?;
    ensure!(
        length > 0 && length == before.len() && length.is_multiple_of(IQ_BYTES),
        "DMR input needs complete SC16 Q11 I/Q pairs"
    );
    let report = Channel {
        center_hz: args.recording.center_hz,
        channel_hz: args.channel_hz,
        sample_rate_hz: args.recording.sample_rate_hz,
    }
    .replay(
        &mut input,
        length / IQ_BYTES,
        args.max_samples,
        args.max_frames,
        stop,
    )?;
    private_output::publish_json_file(&output, &report, || {
        let path_stamp = source.symlink_metadata()?;
        ensure!(
            path_stamp.is_file()
                && file_pin::same_file(&before, &path_stamp)
                && file_pin::same_file(&before, &input.metadata()?),
            "DMR IQ input changed after admission"
        );
        check_stop(stop)
    })?;
    println!(
        "Validated {} DMR frames. Output: {}",
        report.validated_frames(),
        output.display()
    );
    Ok(())
}
