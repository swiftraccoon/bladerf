//! Show acquisition progress using the native receiver's publication boundaries.

use std::{collections::BTreeMap, fs, ops::Range, path::Path};

use askama::Template;
use serde::Deserialize;

use crate::engine::{ActiveVisit, Phase, Session};
use crate::evidence::read_json;
use crate::scan::ScanPlan;
use crate::view::{format_frequency, signals};

/// Snapshot only scheduling fields while the receiver owner holds its state lock.
pub(crate) struct Activity {
    phase: Phase,
    plan: ScanPlan,
    visit: Option<ActiveVisit>,
    processing: usize,
    queue_full: bool,
    storage_wait: bool,
}

impl From<&Session> for Activity {
    fn from(session: &Session) -> Self {
        Self {
            phase: session.phase,
            plan: session.plan,
            visit: session.active_visit.clone(),
            processing: session.processing_visits,
            queue_full: session.queue_full,
            storage_wait: session.storage_wait,
        }
    }
}

impl Activity {
    pub(crate) fn panel(&self) -> Receiver {
        let mut panel = Receiver::observe(self.phase, self.plan, self.visit.as_ref());
        panel.processing = self.processing;
        if self.visit.is_none() && self.phase == Phase::Running {
            if self.storage_wait {
                panel.stage = "Waiting for disk space";
                panel.detail = "RX1 will resume when the capture reserve is available.".into();
            } else if self.queue_full {
                panel.stage = "Waiting for decoder capacity";
                panel.detail =
                    "Both visit slots are in use. The next capture starts when a slot is released."
                        .into();
            }
        }
        panel
    }
}

#[derive(Template)]
#[template(path = "receiver.html")]
pub(crate) struct Receiver {
    stage: &'static str,
    detail: String,
    visit: Option<u64>,
    steps: Vec<Step>,
    active: bool,
    processing: usize,
}

struct Step {
    targets: String,
    frequency: String,
    state: &'static str,
    dwell_ms: Option<u64>,
}

#[derive(Deserialize)]
struct SweepPlan {
    centers_hz: Vec<u64>,
    visit_centers_hz: Option<Vec<u64>>,
    dwell_ms: u64,
    #[serde(default)]
    dwell_ms_by_center: BTreeMap<u64, u64>,
    activity_half_span_hz: u64,
    center_guard_hz: u64,
    center_readback_tolerance_hz: u64,
}

impl SweepPlan {
    /// Shrink both passbands by the native planner's readback allowance.
    fn passbands(&self, center: u64) -> [Range<u64>; 2] {
        let outer = self
            .activity_half_span_hz
            .saturating_sub(self.center_readback_tolerance_hz);
        let inner = self
            .center_guard_hz
            .saturating_add(self.center_readback_tolerance_hz);
        [
            center.saturating_sub(outer)..center.saturating_sub(inner),
            center.saturating_add(inner)..center.saturating_add(outer),
        ]
    }
}

impl Receiver {
    pub(crate) fn observe(phase: Phase, plan: ScanPlan, visit: Option<&ActiveVisit>) -> Self {
        let (stage, detail) = match phase {
            Phase::Idle | Phase::Stopped => ("Idle", "RX1 is available."),
            Phase::Failed => ("Stopped on error", "See the monitor message for details."),
            Phase::Stopping => ("Stopping", "Finishing capture and draining the decoders."),
            Phase::Running => ("Preparing receiver", "Waiting for acquisition to start."),
        };
        let mut panel = Self {
            stage,
            detail: detail.into(),
            visit: None,
            steps: vec![],
            processing: 0,
            active: matches!(phase, Phase::Running | Phase::Stopping),
        };
        if let Some(visit) = visit.filter(|_| phase == Phase::Running) {
            panel.visit = Some(visit.ordinal);
            if visit.sweep {
                panel.sweep(&visit.directory, plan);
            } else {
                panel.rolling(&visit.directory, plan);
            }
        }
        panel
    }

    fn sweep(&mut self, directory: &Path, selection: ScanPlan) {
        let Ok(Some(plan)) = read_json::<SweepPlan>(&directory.join("plan.json"), 64 * 1024) else {
            return;
        };
        let centers = plan.visit_centers_hz.as_ref().unwrap_or(&plan.centers_hz);
        if centers.is_empty() || centers.len() > 32 {
            return;
        }
        let mut completed = 0;
        let signals = signals::options(selection);
        // capture-sweep creates tune-N only after a successful retune. Its IQ
        // sidecar is the completion witness used by the acquisition supervisor.
        for (index, &center) in centers.iter().enumerate() {
            let tune = directory.join(format!("tune-{:04}", index + 1));
            let frequency = format_frequency(center);
            let state = if tune.join("wideband.sc16q11.json").is_file() {
                completed += 1;
                "captured"
            } else if tune.is_dir() {
                self.stage = "Capturing dwell";
                self.detail = format!("Tune {} of {} · {frequency}", index + 1, centers.len());
                "tuned"
            } else {
                "queued"
            };
            let spans = plan.passbands(center);
            let targets = signals
                .iter()
                .filter(|signal| {
                    signal.selected
                        && signal.sweep_band.as_ref().is_some_and(|band| {
                            spans
                                .iter()
                                .any(|span| span.start <= band.start && band.end <= span.end)
                        })
                })
                .map(|signal| signal.name)
                .collect::<Vec<_>>()
                .join(" / ");
            self.steps.push(Step {
                frequency,
                dwell_ms: Some(
                    *plan
                        .dwell_ms_by_center
                        .get(&center)
                        .unwrap_or(&plan.dwell_ms),
                ),
                state,
                targets,
            });
        }
        if completed == centers.len() {
            self.stage = if crate::sweep::publication(directory, &selection).is_file() {
                "Pass complete"
            } else if directory.join("sweep.json").is_file() {
                "Decoding sweep"
            } else {
                "Verifying capture"
            };
            self.detail = format!("{completed} of {completed} tuning visits captured.");
        } else if self.stage != "Capturing dwell" && completed > 0 {
            self.stage = "Retuning";
            self.detail = format!("{completed} of {} tuning visits captured.", centers.len());
        }
    }

    fn rolling(&mut self, directory: &Path, plan: ScanPlan) {
        let frequency = format_frequency(u64::from(plan.center_mhz) * 1_000_000);
        let latest = newest(&directory.join("capture"), "segment.json");
        let state = if let Some(ordinal) = latest {
            let verified = newest(&directory.join("segments"), "release.json").map_or_else(
                || "Awaiting first verified segment".to_owned(),
                |latest| format!("Latest verified segment {latest}"),
            );
            self.detail = format!("{frequency} · IQ through segment {ordinal} · {verified}");
            if plan.mixed() && ordinal == u64::from(crate::scan::MIXED_SEGMENTS) {
                self.stage = "Finishing rolling decoders";
                "captured"
            } else {
                self.stage = "Monitoring one band";
                "tuned"
            }
        } else {
            self.detail = format!("Requested {frequency} · Waiting for the first IQ segment.");
            "queued"
        };
        self.steps.push(Step {
            frequency,
            state,
            targets: "20 MHz receive window".into(),
            dwell_ms: None,
        });
    }
}

fn newest(directory: &Path, receipt: &str) -> Option<u64> {
    fs::read_dir(directory)
        .ok()?
        .take(512)
        .flatten()
        .filter_map(|entry| {
            let ordinal = entry.file_name().to_str()?.parse().ok()?;
            entry.path().join(receipt).is_file().then_some(ordinal)
        })
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweep_cursor_follows_native_tune_and_closed_iq() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::write(
            root.join("plan.json"),
            serde_json::to_vec(&serde_json::json!({
                "centers_hz": [100_000_000, 200_000_000], "activity_half_span_hz": 8_000_000,
                "center_guard_hz": 100_000, "center_readback_tolerance_hz": 1,
                "dwell_ms": 40, "dwell_ms_by_center": {"100000000": 400},
            }))?,
        )?;
        let visit = ActiveVisit {
            directory: root.to_owned(),
            sweep: true,
            ordinal: 7,
        };
        let panel = || Receiver::observe(Phase::Running, ScanPlan::default(), Some(&visit));
        assert_eq!(panel().steps[0].state, "queued");
        assert_eq!(panel().steps[0].dwell_ms, Some(400));
        assert_eq!(panel().steps[1].dwell_ms, Some(40));
        let first = root.join("tune-0001");
        fs::create_dir(&first)?;
        assert_eq!(panel().steps[0].state, "tuned");
        fs::write(first.join("wideband.sc16q11.json"), "{}")?;
        assert_eq!(panel().stage, "Retuning");
        let second = root.join("tune-0002");
        fs::create_dir(&second)?;
        assert_eq!(panel().steps[1].frequency, "200 MHz");
        fs::write(second.join("wideband.sc16q11.json"), "{}")?;
        fs::write(root.join("sweep.json"), "{}")?;
        assert_eq!(panel().stage, "Decoding sweep");
        assert!(panel().steps.iter().all(|step| step.state == "captured"));
        Ok(())
    }

    #[test]
    fn sweep_targets_require_the_entire_band_and_exclude_rolling_lanes() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let center = 2_437_000_000;
        fs::write(
            dir.path().join("plan.json"),
            serde_json::to_vec(&serde_json::json!({
                "centers_hz": [center], "activity_half_span_hz":8_000_000, "dwell_ms":40,
                "center_guard_hz":100_000, "center_readback_tolerance_hz":500,
            }))?,
        )?;
        let visit = ActiveVisit {
            directory: dir.path().into(),
            sweep: true,
            ordinal: 1,
        };
        let selection = ScanPlan {
            aprs: true,
            aprs_hz: center + 112_500,
            ais: true,
            ais_hz: center - 112_499,
            ook: true,
            ook_hz: center - 7_779_500,
            tpms: true,
            tpms_hz: center + 7_909_501,
            lora: true,
            lora_hz: center,
            ..ScanPlan::default()
        };
        let panel = Receiver::observe(Phase::Running, selection, Some(&visit));
        assert_eq!(panel.steps[0].targets, "APRS / OOK sensors");
        Ok(())
    }

    #[test]
    fn rolling_reports_the_latest_release_even_with_a_gap() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        for (path, receipt) in [
            ("capture/0004", "segment.json"),
            ("segments/0003", "release.json"),
        ] {
            let path = dir.path().join(path);
            fs::create_dir_all(&path)?;
            fs::write(path.join(receipt), "{}")?;
        }
        let visit = ActiveVisit {
            directory: dir.path().into(),
            sweep: false,
            ordinal: 1,
        };
        let panel = Receiver::observe(Phase::Running, ScanPlan::default(), Some(&visit));
        assert!(panel.detail.contains("Latest verified segment 3"));
        let mixed = ScanPlan {
            adsb: true,
            ..ScanPlan::default()
        };
        let closed = Receiver::observe(Phase::Running, mixed, Some(&visit));
        assert_eq!(closed.stage, "Finishing rolling decoders");
        assert_eq!(closed.steps[0].state, "captured");
        Ok(())
    }
}
