//! Assemble and publish the terminal epoch evidence after all workers have finished.

use crate::event_replay::replay::WifiTuning;
use crate::report::{self, OverallState};
use anyhow::{Result, ensure};

use super::super::detection::SurveyCandidates;
use super::super::{Band, ClipSelection, RetiredPrefix};
use super::super::{
    BurstCounts, CONTEXT_SAMPLES, ClipReport, DecodeSelection, PREFIX_SAMPLES, ProbeCounts,
    Progress, Record, SAMPLE_RATE_HZ, SEGMENT_SAMPLES, SegmentReport, WifiActivityWindows, cadence,
    coded_sentinel, he_payload, recovery, wifi_ht,
};
use super::{Epoch, EpochResult};
use crate::process::{CommandReport, ProgramProvenance};
use serde::Serialize;

#[derive(Serialize)]
struct RunReport<'a> {
    schema_version: u8,
    operation: &'static str,
    center_frequency_hz: u64,
    sample_rate_hz: u64,
    gain_db: f64,
    discarded_initial_samples: u64,
    segments_requested: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    finished_on_request: Option<bool>,
    samples_per_segment: u64,
    decode_limit: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    decode_selection: Option<DecodeSelection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    decode_selected_segment_indices: Option<&'a [usize]>,
    survey_workers: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    spool_segments: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    writer_queue_depth: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usb_buffer_samples: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    keep_evidence_segments: Option<u8>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    await_evidence_ack: bool,
    #[serde(flatten)]
    counts: SegmentCounts<'a>,
    #[serde(flatten)]
    decoders: DecoderCounts,
    #[serde(flatten)]
    clips: ClipEvidence<'a>,
    #[serde(flatten)]
    bursts: BurstEvidence<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    direct_decodes_completed_before_capture_finished: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    decode_boundary_context_samples: Option<u64>,
    peak_ready_segments_observed: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    peak_in_flight_surveys: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    peak_in_flight_segment_workers: Option<usize>,
    surveys_started_before_capture_supervisor_finished: usize,
    elapsed_wall_seconds: f64,
    overall_state: OverallState,
    error: Option<String>,
    receiver: &'a ProgramProvenance,
    detector: &'a ProgramProvenance,
    capture: Option<&'a CommandReport>,
    capture_fault: Option<&'static str>,
    segments: Vec<SegmentReport<'a>>,
}

#[derive(Serialize)]
struct SegmentCounts<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    retired_prefix: Option<&'a RetiredPrefix>,
    #[serde(skip_serializing_if = "Option::is_none")]
    released_iq_segments: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    coded_sentinel: Option<&'a coded_sentinel::Summary>,
    survey_candidates: SurveyCandidates,
    full_decode_dispositions: FullDecodeDispositions,
    published_segments: Option<usize>,
    verified_segments: usize,
    surveyed_segments: usize,
    decoded_segments: usize,
}

/// Mutually exclusive outcomes for admitted segments at epoch publication.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
struct FullDecodeDispositions {
    disabled: usize,
    outside_limit: usize,
    selection_unfinished: usize,
    selected_unstarted: usize,
    attempted_incomplete: usize,
    completed: usize,
}

impl FullDecodeDispositions {
    fn summarize(
        admitted: usize,
        enabled: bool,
        released: usize,
        selected: Option<usize>,
        attempts: usize,
        completed: usize,
    ) -> Result<Self> {
        let count = selected.unwrap_or(0);
        ensure!(
            completed <= attempts
                && attempts <= count
                && count <= admitted
                && released <= admitted - count,
            "rolling full-decode counts exceed the admitted, selected or attempted segment count"
        );
        if !enabled {
            ensure!(count == 0, "disabled rolling full decode selected segments");
            return Ok(Self {
                disabled: admitted,
                ..Self::default()
            });
        }
        Ok(match selected {
            Some(_) => Self {
                outside_limit: admitted - count,
                selected_unstarted: count - attempts,
                attempted_incomplete: attempts - completed,
                completed,
                ..Self::default()
            },
            // The bounded spool can release lower-ranked IQ before final selection.
            None => Self {
                outside_limit: released,
                selection_unfinished: admitted - released,
                ..Self::default()
            },
        })
    }
}

#[derive(Serialize)]
struct DecoderCounts {
    #[serde(skip_serializing_if = "Option::is_none")]
    direct_decoded_segments: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wifi_channel_center_frequency_hz: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wifi_double_q11: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wifi_gain_clipped_components: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ieee_nominal_decoded_segments: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ieee_nominal_nyquist_edge: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ieee_boundary_prefix_samples: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ieee_executor_threads: Option<u8>,
}

#[derive(Serialize)]
struct ClipEvidence<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    retained_event_clips: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retained_event_clip_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    waveform_probes: Option<ProbeCounts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    event_clip_selection: Option<ClipSelection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wifi_frame_context: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wifi_ht_signal_clips: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wifi_ht_modes: Option<wifi_ht::WifiHtModes>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wifi_he_su_headers: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wifi_he_su_signal_clips: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_he_su_clip_sha256: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    he_su_payload: Option<&'a he_payload::Status>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wifi_activity_windows: Option<WifiActivityWindows>,
}

#[derive(Serialize)]
struct BurstEvidence<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    burst_band_hz: Option<Band>,
    #[serde(skip_serializing_if = "Option::is_none")]
    burst_context_band_hz: Option<&'a [Band]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    band_bursts: Option<BurstCounts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retain_band_burst_clip: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    band_burst_clips: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retain_short_band_burst_clip: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    short_band_burst_clips: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    track_short_burst_cadence: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    short_burst_cadence: Option<cadence::Counts>,
}

impl Epoch<'_> {
    pub(super) fn publish(
        &self,
        progress: &Progress,
        end: EpochResult,
    ) -> Result<recovery::EpochEnd> {
        let activity = self.args.decode_selection == DecodeSelection::Activity;
        let processing = self.args.decode_wifi_ble.is_some()
            || self.args.decode_ieee802154
            || self.args.retain_event_clips.is_some()
            || self.args.burst_band_hz.is_some();
        let result = RunReport {
            schema_version: if self.args.until_finished {
                3
            } else if self.args.keep_evidence_segments.is_some() {
                2
            } else {
                1
            },
            operation: "rolling_rx1_detector",
            center_frequency_hz: self.settings.center_frequency_hz,
            sample_rate_hz: SAMPLE_RATE_HZ,
            gain_db: self.settings.gain_db,
            discarded_initial_samples: self.settings.discarded_initial_samples,
            segments_requested: self.limits.requested,
            finished_on_request: self.args.until_finished.then_some(end.finished_on_request),
            samples_per_segment: SEGMENT_SAMPLES,
            decode_limit: self.limits.decode_limit,
            decode_selection: activity.then_some(self.args.decode_selection),
            decode_selected_segment_indices: end.decode_indices.as_deref().filter(|_| activity),
            survey_workers: self.args.survey_workers,
            spool_segments: self.args.spool_segments,
            writer_queue_depth: self.args.writer_queue_depth,
            usb_buffer_samples: self.args.usb_buffer_samples,
            keep_evidence_segments: self.args.keep_evidence_segments,
            await_evidence_ack: self.args.await_evidence_ack,
            counts: self.segment_counts(progress, &end)?,
            decoders: self.decoders(progress),
            clips: self.clips(progress)?,
            bursts: self.bursts(progress),
            direct_decodes_completed_before_capture_finished: self
                .args
                .decode_wifi_ble
                .is_some()
                .then_some(progress.direct_decodes_completed_before_capture_finished),
            decode_boundary_context_samples: self.args.decode_boundaries.then_some(CONTEXT_SAMPLES),
            peak_ready_segments_observed: progress.peak_ready_segments_observed,
            peak_in_flight_surveys: (!processing).then_some(progress.peak_in_flight_workers),
            peak_in_flight_segment_workers: processing.then_some(progress.peak_in_flight_workers),
            surveys_started_before_capture_supervisor_finished: progress
                .surveys_started_before_capture_supervisor_finished,
            elapsed_wall_seconds: self.started.elapsed().as_secs_f64(),
            overall_state: end.overall_state,
            error: end.error,
            receiver: &self.receiver,
            detector: &self.detector,
            capture: end.capture.as_ref(),
            capture_fault: end.fault,
            segments: progress.records.iter().map(SegmentReport::from).collect(),
        };
        report::publish_json(&self.output, "run.json", &result)?;
        let status_output = crate::print_status(format_args!(
            "Terminal rolling watch report: {}",
            self.output.join("run.json").display()
        ));
        if let Some(error) = &result.error {
            crate::print_error(format_args!("Rolling watch failed: {error}"));
        }
        // Recoverable sessions record the epoch before writing their own terminal status.
        if self.session_finish.is_none() {
            status_output?;
        }
        Ok(recovery::EpochEnd {
            overall_state: end.overall_state,
            capture_fault: result.capture_fault,
            published_segments: result.counts.published_segments,
            verified_segments: result.counts.verified_segments,
            released_iq_segments: result.counts.released_iq_segments,
            restartable: end.restartable,
            extra_run_report_bytes: result
                .clips
                .wifi_ht_modes
                .iter()
                .chain(
                    result
                        .counts
                        .retired_prefix
                        .and_then(|prefix| prefix.wifi_ht_modes.as_ref()),
                )
                .map(wifi_ht::WifiHtModes::json_budget)
                .sum(),
        })
    }

    fn segment_counts<'p>(
        &'p self,
        progress: &'p Progress,
        end: &EpochResult,
    ) -> Result<SegmentCounts<'p>> {
        let mut survey_candidates = progress.retired.survey_candidates;
        for survey in progress.records.iter().filter_map(|r| r.detection.as_ref()) {
            survey_candidates.include(survey)?;
        }
        let released = progress.retired.retired_segments
            + progress
                .records
                .iter()
                .filter(|record| record.iq_release.is_some())
                .count();
        let completed = progress
            .records
            .iter()
            .filter(|record| {
                record
                    .decode
                    .as_ref()
                    .is_some_and(|decode| decode.state == OverallState::Complete)
            })
            .count();
        Ok(SegmentCounts {
            survey_candidates,
            full_decode_dispositions: FullDecodeDispositions::summarize(
                progress.admitted(),
                self.decode.is_some(),
                released,
                end.decode_indices.as_ref().map(Vec::len),
                progress.full_decode_attempts,
                completed,
            )?,
            retired_prefix: self.args.keep_evidence_segments.map(|_| &progress.retired),
            coded_sentinel: progress
                .coded_sentinel
                .as_ref()
                .map(coded_sentinel::Sentinel::summary),
            released_iq_segments: self.args.spool_segments.map(|_| released),
            published_segments: end.published,
            verified_segments: progress.admitted(),
            surveyed_segments: progress.retired.retired_segments
                + progress
                    .records
                    .iter()
                    .filter(|record| record.detection.is_some())
                    .count(),
            decoded_segments: completed,
        })
    }

    fn decoders(&self, progress: &Progress) -> DecoderCounts {
        DecoderCounts {
            direct_decoded_segments: self.args.decode_wifi_ble.is_some().then(|| {
                progress.retired.direct_decoded_segments
                    + progress
                        .records
                        .iter()
                        .filter(|record| record.direct_decode.is_some())
                        .count()
            }),
            wifi_channel_center_frequency_hz: self.wifi_tuning.map(WifiTuning::center_frequency_hz),
            wifi_double_q11: self.args.wifi_double_q11.then_some(true),
            wifi_gain_clipped_components: progress
                .retired
                .wifi_gain_clipped_components
                .into_iter()
                .chain(
                    progress
                        .records
                        .iter()
                        .filter_map(Record::wifi_gain_clipped_components),
                )
                .reduce(|total, count| total + count),
            ieee_nominal_decoded_segments: self.args.decode_ieee802154.then(|| {
                progress.retired.ieee_nominal_decoded_segments
                    + progress
                        .records
                        .iter()
                        .filter(|record| record.ieee_nominal.is_some())
                        .count()
            }),
            ieee_nominal_nyquist_edge: self.args.decode_ieee802154_edge.then_some(true),
            ieee_boundary_prefix_samples: self
                .args
                .decode_ieee802154_boundaries
                .then_some(PREFIX_SAMPLES),
            ieee_executor_threads: self.args.ieee_executor_threads,
        }
    }

    fn clips<'p>(&'p self, progress: &'p Progress) -> Result<ClipEvidence<'p>> {
        let clip_reports = || {
            progress
                .records
                .iter()
                .filter_map(|record| record.event_clips.as_ref())
        };
        Ok(ClipEvidence {
            retained_event_clips: self
                .args
                .retain_event_clips
                .map(|_| clip_reports().map(ClipReport::count).sum()),
            retained_event_clip_bytes: self
                .args
                .retain_event_clips
                .map(|_| clip_reports().map(ClipReport::bytes).sum()),
            waveform_probes: self
                .args
                .probe_event_clips
                .then(|| ProbeCounts::total(clip_reports())),
            event_clip_selection: self.args.event_clip_selection,
            wifi_frame_context: self.args.wifi_frame_context.then_some(true),
            wifi_ht_signal_clips: self.args.retain_ht_signal_clip.then(|| {
                progress.retired.wifi_ht_signal_clips.unwrap_or(0)
                    + progress
                        .records
                        .iter()
                        .filter_map(Record::wifi_ht_signal_clip_count)
                        .sum::<u64>()
            }),
            wifi_ht_modes: wifi_ht::WifiHtModes::total(
                progress
                    .retired
                    .wifi_ht_modes
                    .iter()
                    .chain(progress.records.iter().filter_map(Record::wifi_ht_modes)),
            )?
            .or_else(|| {
                self.args
                    .track_wifi_ht_modes
                    .then(wifi_ht::WifiHtModes::default)
            }),
            wifi_he_su_headers: self.args.retain_he_su_signal_clip.then(|| {
                progress.retired.wifi_he_su_headers.unwrap_or(0)
                    + progress
                        .records
                        .iter()
                        .filter_map(Record::wifi_he_su_header_count)
                        .sum::<u64>()
            }),
            wifi_he_su_signal_clips: self.args.retain_he_su_signal_clip.then(|| {
                progress.retired.wifi_he_su_signal_clips.unwrap_or(0)
                    + progress
                        .records
                        .iter()
                        .filter_map(Record::wifi_he_su_signal_clip_count)
                        .sum::<u64>()
            }),
            first_he_su_clip_sha256: progress.first_he_su_clip_sha256.as_deref(),
            he_su_payload: progress.he_payload.as_ref().map(he_payload::Worker::status),
            wifi_activity_windows: WifiActivityWindows::total(
                progress.retired.wifi_activity_windows.into_iter().chain(
                    progress
                        .records
                        .iter()
                        .filter_map(Record::wifi_activity_windows),
                ),
            ),
        })
    }

    fn bursts<'p>(&'p self, progress: &'p Progress) -> BurstEvidence<'p> {
        BurstEvidence {
            burst_band_hz: self.args.burst_band_hz,
            burst_context_band_hz: (!self.args.burst_context_band_hz.is_empty())
                .then_some(self.args.burst_context_band_hz.as_slice()),
            band_bursts: BurstCounts::total(
                progress.retired.band_bursts.into_iter().chain(
                    progress
                        .records
                        .iter()
                        .filter_map(Record::band_burst_counts),
                ),
            ),
            retain_band_burst_clip: self.args.retain_band_burst_clip.then_some(true),
            band_burst_clips: progress
                .retired
                .band_burst_clips
                .into_iter()
                .chain(
                    progress
                        .records
                        .iter()
                        .filter_map(Record::band_burst_clip_count),
                )
                .reduce(|total, count| total + count),
            retain_short_band_burst_clip: self.args.retain_short_band_burst_clip.then_some(true),
            short_band_burst_clips: self.args.retain_short_band_burst_clip.then(|| {
                progress.retired.short_band_burst_clips.unwrap_or(0)
                    + progress
                        .records
                        .iter()
                        .filter_map(Record::short_band_burst_clip_count)
                        .sum::<u64>()
            }),
            track_short_burst_cadence: self.args.track_short_burst_cadence.then_some(true),
            short_burst_cadence: cadence::Counts::total(
                progress.retired.short_burst_cadence.into_iter().chain(
                    progress.records.iter().filter_map(|record| {
                        record
                            .short_burst_cadence
                            .as_ref()
                            .map(cadence::Score::counts)
                    }),
                ),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::FullDecodeDispositions;

    #[test]
    fn failed_or_interrupted_replay_still_accounts_for_every_admitted_segment() {
        type Counts = FullDecodeDispositions;
        assert_eq!(
            Counts::summarize(9, true, 5, Some(4), 2, 1).unwrap(),
            Counts {
                outside_limit: 5,
                selected_unstarted: 2,
                attempted_incomplete: 1,
                completed: 1,
                ..Counts::default()
            },
        );
        assert_eq!(
            Counts::summarize(9, true, 5, None, 0, 0).unwrap(),
            Counts {
                outside_limit: 5,
                selection_unfinished: 4,
                ..Counts::default()
            },
        );
        assert_eq!(
            Counts::summarize(9, false, 9, Some(0), 0, 0).unwrap(),
            Counts {
                disabled: 9,
                ..Counts::default()
            },
        );
        assert!(Counts::summarize(1, true, 1, Some(1), 1, 1).is_err());
    }
}
