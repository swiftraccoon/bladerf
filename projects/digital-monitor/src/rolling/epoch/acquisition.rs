//! Supervise a capture child while the observer consumes its published segments.

use super::super::{
    BASE_CAPTURE_TIMEOUT_SECONDS, CAPTURE_IDLE_TIMEOUT, DEFAULT_KEEP_LIMIT, LOG_LIMIT_BYTES,
    Observer, PUBLICATION_POLL_INTERVAL, Progress, capture_arguments, publication_ordinals,
    recovery,
};
use super::{Acquisition, Epoch};
use crate::process::{self, CommandReport};
use anyhow::{Result, ensure};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

impl Epoch<'_> {
    fn capture(&self, stop: &AtomicBool) -> Result<CommandReport> {
        let arguments = capture_arguments(self.args, &self.capture_dir);
        ensure!(
            !stop.load(Ordering::Relaxed),
            "interrupted before rolling capture start"
        );
        if let Some(count) = self.limits.requested {
            let timeout = Duration::from_secs(
                BASE_CAPTURE_TIMEOUT_SECONDS + count.saturating_sub(DEFAULT_KEEP_LIMIT) as u64,
            );
            let capture = process::run(
                &self.receiver,
                &arguments,
                &self.output,
                "acquisition",
                LOG_LIMIT_BYTES,
                timeout,
                stop,
            )?;
            // A published segment alone cannot prove that the producer has closed RX1.
            // The subprocess runner has reaped it before returning its terminal status.
            if capture.success
                && self
                    .capture_dir
                    .join(format!("{count:06}/segment.json"))
                    .is_file()
            {
                crate::report::publish_json(
                    &self.output,
                    "receiver-released.json",
                    &serde_json::json!({"schema_version": 1, "operation": "rx1_capture_released"}),
                )?;
            }
            return Ok(capture);
        }
        if let Some(marker) = self.session_finish {
            recovery::relay_finish(marker, &self.output)?;
        }
        let mut newest = 0;
        let mut next_poll = Instant::now();
        process::run_with_idle_timeout(
            &self.receiver,
            &arguments,
            &self.output,
            "acquisition",
            LOG_LIMIT_BYTES,
            CAPTURE_IDLE_TIMEOUT,
            stop,
            || {
                let now = Instant::now();
                if now >= next_poll {
                    if let Some(marker) = self.session_finish {
                        recovery::relay_finish(marker, &self.output)?;
                    }
                    newest = newest.max(
                        publication_ordinals(&self.capture_dir, self.limits.entry_limit)?
                            .last()
                            .copied()
                            .unwrap_or(0),
                    );
                    next_poll = now + PUBLICATION_POLL_INTERVAL;
                }
                Ok(newest)
            },
        )
    }

    pub(super) fn supervise(
        &self,
        observer: &Observer<'_>,
        progress: &mut Progress,
        stop: &AtomicBool,
    ) -> Acquisition {
        thread::scope(|scope| {
            let capture = match thread::Builder::new()
                .name("rolling-rx1-capture".into())
                .spawn_scoped(scope, || self.capture(stop))
            {
                Ok(capture) => capture,
                Err(error) => {
                    return Acquisition {
                        observation: Ok(()),
                        capture: Err(error.into()),
                        interrupted: stop.load(Ordering::Relaxed),
                    };
                }
            };
            let finished = || capture.is_finished();
            let mut capture_cancelled = false;
            let observation = if self.args.survey_workers > 1 || self.args.await_evidence_ack {
                observer.collect_parallel(
                    usize::from(self.args.survey_workers),
                    finished,
                    progress,
                    stop,
                    &mut capture_cancelled,
                )
            } else {
                observer.collect(finished, progress, stop)
            };
            let interrupted = stop.load(Ordering::Relaxed) && !capture_cancelled;
            if observation.is_err() {
                // A detector or intake failure stops acquisition. Save the
                // primary failure and interruption status before signalling.
                stop.store(true, Ordering::Relaxed);
            }
            let acquisition = capture
                .join()
                .map_err(|_| anyhow::anyhow!("rolling capture supervisor panicked"))
                .and_then(|result| result);
            Acquisition {
                observation,
                capture: acquisition,
                interrupted,
            }
        })
    }
}

impl Acquisition {
    pub(super) fn finish_workers(
        &self,
        progress: &mut Progress,
        until_finished: bool,
        coded_release_offset: &mut usize,
    ) {
        let cancelled = self.interrupted
            || self.observation.is_err()
            || !self.capture.as_ref().is_ok_and(|report| report.success);
        if let Some(sentinel) = &mut progress.coded_sentinel {
            sentinel.finish(until_finished || cancelled);
            sentinel.publish_pending();
            *coded_release_offset = sentinel.next_release_offset();
        }
        if let Some(worker) = &mut progress.he_payload {
            worker.finish(cancelled);
        }
    }
}
