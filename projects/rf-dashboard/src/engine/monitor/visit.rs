//! Track the physical receiver boundary separately from native process exit.

use std::fs::File;
use std::io;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::super::process::MonitorProcess;
use super::ActiveVisit;
use crate::evidence::read_json;

const DRAIN: Duration = Duration::from_secs(45);
const INTERRUPT_GRACE: Duration = Duration::from_secs(20);
// Native packet replay runs one worker at a time. Each worker may use 60s
// after channelization; allow 15s more per eligible dwell for preparation.
const LORA_ATTEMPT_DRAIN: Duration = Duration::from_secs(75);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    Acquiring,
    Decoding,
    Complete,
    Failed,
}

impl Stage {
    pub(super) fn terminal(self) -> bool {
        matches!(self, Self::Complete | Self::Failed)
    }
}

#[derive(Deserialize)]
struct Release {
    schema_version: u32,
    operation: String,
}

#[derive(Deserialize)]
struct Tunings {
    centers_hz: Vec<u64>,
    activity_half_span_hz: u64,
    center_readback_tolerance_hz: u64,
}

fn lora_drain(directory: &Path, frequency_hz: u64) -> io::Result<Option<Duration>> {
    let Some(plan) =
        read_json::<Tunings>(&directory.join("plan.json"), 64 * 1024).map_err(io::Error::other)?
    else {
        // Stop can arrive while the supervisor is still preparing the plan.
        return Ok(None);
    };
    let span = plan
        .activity_half_span_hz
        .saturating_add(plan.center_readback_tolerance_hz);
    // The native sweep command accepts up to 64 attempts by default. Additional
    // routes fail native preflight and cannot justify increasing the stop deadline.
    let attempts = plan
        .centers_hz
        .iter()
        .filter(|center| center.abs_diff(frequency_hz) <= span)
        .take(64)
        .count();
    let attempts = u32::try_from(attempts).map_err(io::Error::other)?;
    Ok(Some(DRAIN + LORA_ATTEMPT_DRAIN * attempts))
}

pub(super) struct Visit {
    pub(super) info: ActiveVisit,
    process: MonitorProcess,
    pub(super) stage: Stage,
    interrupted: bool,
    drain_limit: Option<Duration>,
}

impl Visit {
    pub(super) fn spawn(
        command: &mut Command,
        session_lock: &File,
        info: ActiveVisit,
    ) -> io::Result<Self> {
        Ok(Self {
            info,
            process: MonitorProcess::spawn(command, session_lock)?,
            stage: Stage::Acquiring,
            interrupted: false,
            drain_limit: None,
        })
    }

    pub(super) fn poll(&mut self, drain: Option<Instant>, lora_hz: Option<u64>) -> io::Result<()> {
        if self.stage.terminal() {
            return Ok(());
        }
        self.process.read_stderr()?;
        if let Some(status) = self.process.group.try_wait()? {
            self.process.read_stderr()?;
            if status.success() {
                self.stage = Stage::Complete;
                return Ok(());
            }
            return Err(io::Error::other(self.process.failure(status)));
        }
        if self.stage == Stage::Acquiring
            && let Some(receipt) =
                read_json::<Release>(&self.info.directory.join("receiver-released.json"), 1024)
                    .map_err(io::Error::other)?
        {
            if receipt.schema_version != 1 || receipt.operation != "rx1_capture_released" {
                return Err(io::Error::other("invalid native RX1 release receipt"));
            }
            self.stage = Stage::Decoding;
        }
        if let Some(since) = drain {
            if self.drain_limit.is_none()
                && self.info.sweep
                && let Some(hz) = lora_hz
            {
                self.drain_limit = lora_drain(&self.info.directory, hz)?;
            }
            let limit = self.drain_limit.unwrap_or(DRAIN);
            let elapsed = since.elapsed();
            if !self.interrupted && elapsed >= limit {
                self.process.group.interrupt()?;
                self.interrupted = true;
            }
            if elapsed >= limit + INTERRUPT_GRACE {
                self.process.group.terminate()?;
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "monitor exceeded its drain deadline",
                ));
            }
        }
        Ok(())
    }
}

impl Drop for Visit {
    fn drop(&mut self) {
        if !self.process.group.is_reaped() {
            // Native monitors own decoder and capture subprocesses in their own
            // groups. Give the supervisor time to reap those on an exceptional
            // return before ChildGroup performs its last-resort kill.
            let _ = self.process.group.interrupt();
            let _ = self
                .process
                .group
                .wait_until(Instant::now() + INTERRUPT_GRACE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn lora_drain_covers_each_eligible_worker_without_charging_other_tunings() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        assert_eq!(lora_drain(directory.path(), 915_000_000)?, None);
        fs::write(directory.path().join("plan.json"), br#"{"centers_hz":[910000000,918000000,144390000],"activity_half_span_hz":8000000,"center_readback_tolerance_hz":50}"#)?;
        assert_eq!(
            lora_drain(directory.path(), 915_000_000)?,
            Some(DRAIN + LORA_ATTEMPT_DRAIN * 2)
        );
        assert_eq!(lora_drain(directory.path(), 433_000_000)?, Some(DRAIN));
        Ok(())
    }
}
