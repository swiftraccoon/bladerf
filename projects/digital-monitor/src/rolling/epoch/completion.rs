//! Verify a complete rolling prefix before decoding retained IQ or allowing recovery.

use anyhow::{Context, Result, ensure};
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};

use super::super::{
    DecodeSelection, Observer, Progress, Record, capture_fault, published_segments, rank_activity,
};
use super::{Acquisition, Epoch, EpochResult};
use crate::process::{self, CommandReport};
use crate::report::OverallState;

impl Epoch<'_> {
    pub(super) fn finish(
        &self,
        observer: &Observer<'_>,
        progress: &mut Progress,
        acquisition: Acquisition,
        stop: &AtomicBool,
    ) -> EpochResult {
        let tree = published_segments(
            &self.capture_dir,
            self.limits.requested,
            progress.retired.retired_segments,
            self.limits.entry_limit,
        );
        let published = tree.as_ref().ok().copied();
        let finished_on_request = progress
            .records
            .back()
            .is_some_and(|record| record.segment.receipt.finished_on_request);
        let (capture, status) = match acquisition.capture {
            Ok(capture) => {
                let status = check_capture(&capture, self.args.until_finished);
                (Some(capture), status)
            }
            Err(error) => (None, Err(error).context("supervise rolling capture")),
        };
        let fault = capture
            .as_ref()
            .and_then(|report| capture_fault(&self.output, report, self.args.until_finished));
        let recoverable = self.session_finish.is_some()
            && status.is_err()
            && !finished_on_request
            && permits_recovery(fault, capture.as_ref());
        let observation_cancelled = acquisition.observation.is_err();
        // Preserve a detector/intake failure ahead of its consequent acquisition cancellation.
        let prefix = acquisition.observation.and_then(|()| {
            let prefix = match status {
                Ok(()) => Prefix::Ready,
                Err(error) if recoverable => Prefix::Restart(error),
                Err(error) => return Err(error),
            };
            self.verify_prefix(
                observer,
                progress,
                tree?,
                finished_on_request,
                recoverable,
                stop,
            )?;
            Ok(prefix)
        });
        let mut restartable = false;
        let mut decode_indices = None;
        let completion = prefix.and_then(|prefix| match prefix {
            Prefix::Ready => {
                let selected = self.select_decode(progress)?;
                let result = self.decode_selected(progress, &selected, stop);
                decode_indices = Some(selected);
                result
            }
            Prefix::Restart(error) => {
                restartable = true;
                Err(error)
            }
        });
        let interrupted =
            acquisition.interrupted || (!observation_cancelled && stop.load(Ordering::Relaxed));
        let overall_state = if interrupted {
            OverallState::Interrupted
        } else if completion.is_ok() {
            OverallState::Complete
        } else {
            OverallState::Failed
        };
        EpochResult {
            capture,
            fault,
            published,
            finished_on_request,
            decode_indices,
            overall_state,
            restartable: restartable && overall_state == OverallState::Failed,
            error: completion.err().map(|error| format!("{error:#}")),
        }
    }

    fn verify_prefix(
        &self,
        observer: &Observer<'_>,
        progress: &Progress,
        published: usize,
        finished_on_request: bool,
        check_recovery: bool,
        stop: &AtomicBool,
    ) -> Result<()> {
        let surveyed = published == progress.admitted()
            && progress
                .records
                .iter()
                .all(|record| record.detection.is_some());
        if let Some(count) = self.limits.requested {
            ensure!(
                published == count && surveyed,
                "rolling capture ended before all requested segments were surveyed"
            );
        } else if check_recovery {
            ensure!(
                published > 0
                    && surveyed
                    && progress
                        .records
                        .iter()
                        .all(|record| record.iq_release.is_some()),
                "recoverable capture exit needs a nonempty surveyed and released prefix"
            );
            for entry in fs::read_dir(&self.capture_dir)? {
                ensure!(
                    !entry?
                        .file_name()
                        .as_encoded_bytes()
                        .starts_with(b".segment-"),
                    "recoverable capture exit left a staged segment"
                );
            }
        } else {
            ensure!(
                finished_on_request && surveyed,
                "continuous capture needs a witnessed finish on its last published segment"
            );
        }
        ensure!(!stop.load(Ordering::Relaxed), "rolling watch interrupted");
        if let Some(keep) = self.args.keep_evidence_segments {
            let minimum = published.min(usize::from(keep));
            let maximum = if self.args.await_evidence_ack {
                self.limits.entry_limit
            } else {
                minimum
            };
            ensure!(
                (minimum..=maximum).contains(&progress.records.len()),
                "rolling evidence suffix differs from the requested retention"
            );
            progress.retired.verify(&self.output)?;
            ensure!(
                published_segments(
                    &self.reports_dir,
                    self.limits.requested,
                    progress.retired.retired_segments,
                    self.limits.entry_limit,
                )? == published,
                "rolling report directories differ from the verified suffix"
            );
        }
        for record in &progress.records {
            observer.verify_record(record)?;
        }
        ensure!(
            process::resolve_program(self.receiver.name, &self.receiver.path)? == self.receiver
                && process::resolve_program(self.detector.name, &self.detector.path)?
                    == self.detector,
            "rolling receiver or detector executable changed"
        );
        Ok(())
    }

    fn select_decode(&self, progress: &Progress) -> Result<Vec<usize>> {
        let selected: Vec<_> = match self.args.decode_selection {
            DecodeSelection::Earliest => (0..self.limits.decode_limit).collect(),
            DecodeSelection::Activity => {
                rank_activity(progress.records.iter().filter_map(Record::activity_score))
                    .into_iter()
                    .take(self.limits.decode_limit)
                    .collect()
            }
        };
        if self.args.spool_segments.is_some() {
            ensure!(
                progress
                    .records
                    .iter()
                    .all(|record| record.iq_release.is_none()
                        == selected.contains(&record.segment.receipt.index)),
                "retained IQ does not match the decode selection"
            );
        }
        Ok(selected)
    }

    fn decode_selected(
        &self,
        progress: &mut Progress,
        indices: &[usize],
        stop: &AtomicBool,
    ) -> Result<()> {
        let Some(plan) = &self.decode else {
            return Ok(());
        };
        for &index in indices {
            ensure!(!stop.load(Ordering::Relaxed), "rolling watch interrupted");
            progress.full_decode_attempts += 1;
            let record = progress.record_mut(index)?;
            record.segment.verify_unchanged()?;
            let ordinal = record.segment.receipt.index + 1;
            let output = self
                .reports_dir
                .join(format!("{ordinal:06}"))
                .join("decode");
            let decoded = plan
                .run(&record.segment.source, &output, stop)
                .with_context(|| format!("decode segment {ordinal}"))?;
            let complete = decoded.state == OverallState::Complete;
            record.segment.verify_unchanged()?;
            record.decode = Some(decoded);
            ensure!(
                complete,
                "full decode of segment {ordinal} did not complete"
            );
        }
        Ok(())
    }
}

enum Prefix {
    Ready,
    Restart(anyhow::Error),
}

fn permits_recovery(fault: Option<&str>, capture: Option<&CommandReport>) -> bool {
    matches!(
        fault,
        Some(
            "receive_overflow"
                | "receive_timeout"
                | "timestamp_discontinuity"
                | "writer_backlog"
                | "raw_spool_limit"
        )
    ) && capture.is_some_and(|child| {
        child.exit_code.is_some_and(|code| code != 0)
            && child.exit_signal.is_none()
            && !child.timed_out
            && !child.interrupted
            && !child.stdout.truncated
            && !child.stderr.truncated
    })
}

fn check_capture(capture: &CommandReport, continuous: bool) -> Result<()> {
    ensure!(
        !continuous || !capture.timed_out,
        "continuous capture exceeded its publication idle deadline"
    );
    process::require_success(capture)?;
    ensure!(
        !capture.stdout.truncated && !capture.stderr.truncated,
        "rolling capture exceeded its log bound"
    );
    Ok(())
}
