//! Admit a rolling capture and prepare its file and decoder resources.

use std::path::Path;
use std::time::Instant;

use crate::event_replay::replay::{WifiReplayOptions, WifiTuning};
use crate::orchestrate::ieee_nominal;
use crate::{process, report};
use anyhow::{Context, Result, ensure};

use super::super::{
    Arguments, ClipSelection, DEFAULT_KEEP_LIMIT, MAX_SPOOL_SEGMENTS, Observer, Progress,
    SEGMENT_SAMPLES, SegmentSettings, cadence, coded_sentinel, decode, direct, he_payload,
};
use super::{Epoch, EpochLimits};

impl EpochLimits {
    fn from_args(args: &Arguments) -> Result<Self> {
        let requested = (!args.until_finished).then_some(usize::from(args.segments));
        let decode_limit = usize::from(args.decode_limit);
        ensure!(
            requested.is_none_or(|count| decode_limit <= count),
            "decode-limit exceeds the segment count"
        );
        ensure!(args.gain.is_finite(), "gain must be finite");
        ensure!(
            requested.is_some_and(|count| count <= DEFAULT_KEEP_LIMIT)
                || args.spool_segments.is_some(),
            "long rolling runs require --spool-segments"
        );
        ensure!(
            requested.is_some_and(|count| count <= MAX_SPOOL_SEGMENTS as usize)
                || args.keep_evidence_segments.is_some(),
            "continuous or extended rolling runs require --keep-evidence-segments"
        );
        ensure!(
            args.keep_evidence_segments.is_none()
                || (args.spool_segments.is_some() && decode_limit == 0),
            "evidence retention requires --spool-segments and --decode-limit 0"
        );
        if let Some(slots) = args.spool_segments {
            let slots = usize::from(slots);
            ensure!(
                requested.is_some_and(|count| count <= slots) || decode_limit < slots,
                "IQ spool must leave room for a segment beyond the decode budget"
            );
        }
        // A continuous tree can contain the recent window, admitted work and raw
        // segments waiting for intake. One private staging name is allowed separately.
        let entry_limit = requested.unwrap_or_else(|| {
            usize::from(args.keep_evidence_segments.unwrap_or(0))
                + 2 * usize::from(args.spool_segments.unwrap_or(0))
        });
        Ok(Self {
            requested,
            decode_limit,
            entry_limit,
        })
    }
}

impl<'a> Epoch<'a> {
    pub(super) fn prepare(
        args: &'a Arguments,
        output_path: &Path,
        session_finish: Option<&'a Path>,
        coded_release_offset: usize,
    ) -> Result<(Self, Progress)> {
        let limits = EpochLimits::from_args(args)?;
        let settings = SegmentSettings {
            center_frequency_hz: u64::from(args.center_mhz) * 1_000_000,
            exact_samples: SEGMENT_SAMPLES,
            discarded_initial_samples: args.discard_initial_samples,
            gain_db: args.gain,
        };
        if let Some(band) = args.burst_band_hz {
            band.verify_context(&args.burst_context_band_hz, settings.center_frequency_hz)?;
        }
        let wifi_tuning = args
            .wifi_channel_center_mhz
            .map(|center| WifiTuning::new(settings.center_frequency_hz, center))
            .transpose()?
            .flatten();
        let receiver = process::resolve_program("bladerf-lab", &args.receiver)?;
        let detector = process::resolve_program("rf-observatory", &args.programs.rf_observatory)?;
        let decode = (limits.decode_limit != 0)
            .then(|| decode::prepare(args.programs.paths(), args.center_mhz))
            .transpose()?;
        let direct = args
            .decode_wifi_ble
            .map(|lanes| {
                ensure!(
                    lanes != direct::Lanes::Ble
                        || !(args.wifi_frame_context
                            || args.track_short_burst_cadence
                            || args.track_wifi_ht_modes
                            || args.wifi_double_q11
                            || args.wifi_channel_center_mhz.is_some()),
                    "Wi-Fi processing options require the Wi-Fi replay lane"
                );
                ensure!(
                    lanes != direct::Lanes::Wifi || args.blue_dragon.is_none(),
                    "--blue-dragon requires BLE replay"
                );
                ensure!(
                    (2400..=2480).contains(&args.center_mhz),
                    "direct Wi-Fi/BLE decode requires a center between 2400 and 2480 MHz"
                );
                direct::prepare(
                    lanes,
                    &args.programs.wifi_monitor,
                    &args.programs.bluetooth_monitor,
                    args.blue_dragon.as_deref(),
                    WifiReplayOptions {
                        frame_spans: args.wifi_frame_context
                            || args.track_short_burst_cadence
                            || args.track_wifi_ht_modes,
                        ht_signal_events: args.retain_ht_signal_clip || args.track_wifi_ht_modes,
                        he_su_signal_events: args.retain_he_su_signal_clip,
                        tuning: wifi_tuning,
                        double_q11: args.wifi_double_q11,
                    },
                    args.track_wifi_ht_modes,
                )
            })
            .transpose()?;
        let ieee_nominal = args
            .decode_ieee802154
            .then(|| {
                ieee_nominal::prepare(
                    &args.programs.ieee802154_monitor,
                    &args.programs.ieee_worker,
                    args.center_mhz,
                    args.decode_ieee802154_edge,
                    args.ieee_executor_threads,
                )
            })
            .transpose()?;
        let output = report::fresh_output(output_path)?;
        let coded_sentinel = prepare_sentinel(args, &output, coded_release_offset)?;
        let capture_dir = output.join("capture");
        let reports_dir = output.join("segments");
        let log_dir = output.join("logs");
        report::private_directory(&reports_dir)?;
        report::private_directory(&log_dir)?;
        let started = Instant::now();
        let progress = Progress {
            cadence: args
                .track_short_burst_cadence
                .then(cadence::Tracker::default),
            coded_sentinel,
            he_payload: args
                .wifi_he_decoder
                .as_ref()
                .map(|decoder| {
                    he_payload::Worker::prepare(&output, &args.programs.wifi_monitor, decoder)
                })
                .transpose()?,
            ..Progress::default()
        };
        let epoch = Self {
            args,
            session_finish,
            output,
            capture_dir,
            reports_dir,
            limits,
            settings,
            receiver,
            detector,
            decode,
            direct,
            ieee_nominal,
            wifi_tuning,
            started,
        };
        Ok((epoch, progress))
    }

    pub(super) fn observer(&self) -> Observer<'_> {
        let args = self.args;
        Observer {
            capture_dir: &self.capture_dir,
            reports_dir: &self.reports_dir,
            detector: &self.detector,
            settings: self.settings,
            requested: self.limits.requested,
            spool: args.spool_segments.is_some(),
            keep_evidence: args.keep_evidence_segments.map(usize::from),
            await_evidence_ack: args.await_evidence_ack,
            record_limit: args
                .keep_evidence_segments
                .zip(args.spool_segments)
                .map(|(keep, spool)| usize::from(keep) + usize::from(spool)),
            entry_limit: self.limits.entry_limit,
            decode_selection: args.decode_selection,
            decode_limit: self.limits.decode_limit,
            direct: self.direct.as_ref(),
            ieee_nominal: self.ieee_nominal.as_ref(),
            event_clip_limit: args.retain_event_clips,
            event_clip_selection: args.event_clip_selection.unwrap_or(ClipSelection::Activity),
            probe_event_clips: args.probe_event_clips,
            burst_band_hz: args.burst_band_hz,
            burst_context_band_hz: &args.burst_context_band_hz,
            retain_band_burst_clip: args.retain_band_burst_clip,
            retain_short_band_burst_clip: args.retain_short_band_burst_clip,
            track_short_burst_cadence: args.track_short_burst_cadence,
            wifi_frame_context: args.wifi_frame_context,
            decode_boundaries: args.decode_boundaries,
            decode_ieee802154_boundaries: args.decode_ieee802154_boundaries,
        }
    }
}

fn prepare_sentinel(
    args: &Arguments,
    output: &Path,
    coded_release_offset: usize,
) -> Result<Option<coded_sentinel::Sentinel>> {
    args.coded_sentinel_every
        .map(|every| {
            let decoder = args
                .coded_sentinel_decoder
                .as_deref()
                .context("Coded sentinel requires its decoder executable")?;
            coded_sentinel::Sentinel::prepare(
                output,
                coded_sentinel::Options {
                    every: every as usize,
                    spool_slots: usize::from(
                        args.spool_segments
                            .context("Coded sentinel requires a spool")?,
                    ),
                    omit_squelch_iq: args.coded_sentinel_omit_squelch_iq,
                },
                args.center_mhz,
                args.coded_sentinel_wrapper
                    .as_deref()
                    .unwrap_or(&args.programs.bluetooth_monitor),
                decoder,
                coded_release_offset,
            )
        })
        .transpose()
}
