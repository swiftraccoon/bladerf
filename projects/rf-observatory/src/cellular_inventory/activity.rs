//! Accumulate checked paging and random-access observations in independent time windows.

use super::findings::is_spike;
use super::{
    ACTIVITY_BASELINE_MIN_US, ACTIVITY_CURRENT_MIN_US, CellObservation, Finding, FindingKind, Rat,
    Severity,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;

fn add_count(value: &mut u64, delta: u64) -> Result<()> {
    *value = value
        .checked_add(delta)
        .context("cellular activity counter overflow")?;
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct PagingTotals {
    pub(super) messages: u64,
    pub(super) s_tmsi_records: u64,
    pub(super) imsi_records: u64,
    pub(super) ng_5g_s_tmsi_records: u64,
    pub(super) full_i_rnti_records: u64,
    pub(super) extension_unknown_records: u64,
    pub(super) ps_domain_records: u64,
    pub(super) cs_domain_records: u64,
    pub(super) system_info_modification_messages: u64,
    pub(super) etws_messages: u64,
}

impl PagingTotals {
    fn add(&mut self, other: Self) -> Result<()> {
        add_count(&mut self.messages, other.messages)?;
        add_count(&mut self.s_tmsi_records, other.s_tmsi_records)?;
        add_count(&mut self.imsi_records, other.imsi_records)?;
        add_count(&mut self.ng_5g_s_tmsi_records, other.ng_5g_s_tmsi_records)?;
        add_count(&mut self.full_i_rnti_records, other.full_i_rnti_records)?;
        add_count(
            &mut self.extension_unknown_records,
            other.extension_unknown_records,
        )?;
        add_count(&mut self.ps_domain_records, other.ps_domain_records)?;
        add_count(&mut self.cs_domain_records, other.cs_domain_records)?;
        add_count(
            &mut self.system_info_modification_messages,
            other.system_info_modification_messages,
        )?;
        add_count(&mut self.etws_messages, other.etws_messages)?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct RarTotals {
    pub(super) messages: u64,
    pub(super) entries: u64,
    pub(super) backoff_messages: u64,
}

impl RarTotals {
    fn add(&mut self, other: Self) -> Result<()> {
        add_count(&mut self.messages, other.messages)?;
        add_count(&mut self.entries, other.entries)?;
        add_count(&mut self.backoff_messages, other.backoff_messages)?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
struct CheckedActivity {
    /// Time spent checking distinct radio occasions for this cell and search.
    pub(super) airtime_us: u64,
    /// Counts only events from reports that supplied checked airtime.
    pub(super) messages: u64,
}

impl CheckedActivity {
    fn add(&mut self, other: Self) -> Result<()> {
        add_count(&mut self.airtime_us, other.airtime_us)?;
        add_count(&mut self.messages, other.messages)?;
        Ok(())
    }

    fn observed(airtime_us: u64, messages: u64) -> Self {
        Self {
            airtime_us,
            messages: if airtime_us > 0 { messages } else { 0 },
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
struct SearchHistory {
    #[serde(flatten)]
    total: CheckedActivity,
    #[serde(default, skip_serializing_if = "CheckedActivity::is_empty")]
    pending: CheckedActivity,
}

impl CheckedActivity {
    fn is_empty(&self) -> bool {
        self.airtime_us == 0 && self.messages == 0
    }
}

impl SearchHistory {
    fn valid(&self, observed_messages: u64) -> bool {
        self.pending.airtime_us < ACTIVITY_CURRENT_MIN_US
            && self.pending.airtime_us <= self.total.airtime_us
            && self.pending.messages <= self.total.messages
            && self.total.messages <= observed_messages
    }

    fn merge(&mut self, other: Self) -> Result<()> {
        self.total.add(other.total)?;
        // Independent cell histories cannot establish an ordering between
        // unfinished windows. Their checked counts still belong in the baseline.
        self.pending = CheckedActivity::default();
        Ok(())
    }

    fn record(
        &mut self,
        checked: CheckedActivity,
        chronological: bool,
    ) -> Result<Option<(CheckedActivity, CheckedActivity)>> {
        let mut spike = None;
        if checked.airtime_us > 0
            && chronological
            && self.total.airtime_us >= ACTIVITY_BASELINE_MIN_US
        {
            let baseline = CheckedActivity {
                airtime_us: self
                    .total
                    .airtime_us
                    .checked_sub(self.pending.airtime_us)
                    .context("invalid pending cellular airtime")?,
                messages: self
                    .total
                    .messages
                    .checked_sub(self.pending.messages)
                    .context("invalid pending cellular counts")?,
            };
            self.pending.add(checked)?;
            if self.pending.airtime_us >= ACTIVITY_CURRENT_MIN_US {
                let window = std::mem::take(&mut self.pending);
                if is_spike(
                    baseline.messages,
                    baseline.airtime_us,
                    window.messages,
                    window.airtime_us,
                ) {
                    spike = Some((baseline, window));
                }
            }
        }
        self.total.add(checked)?;
        Ok(spike)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct ActivityTotals {
    paging: PagingTotals,
    rar: RarTotals,
    checked_paging: SearchHistory,
    checked_rar: SearchHistory,
}

impl ActivityTotals {
    pub(super) fn is_valid(&self) -> bool {
        self.checked_paging.valid(self.paging.messages) && self.checked_rar.valid(self.rar.messages)
    }

    pub(super) fn merge(&mut self, other: Self) -> Result<()> {
        self.paging.add(other.paging)?;
        self.rar.add(other.rar)?;
        self.checked_paging.merge(other.checked_paging)?;
        self.checked_rar.merge(other.checked_rar)
    }

    pub(super) fn record(
        &mut self,
        observation: &CellObservation,
        chronological: bool,
        findings: &mut Vec<Finding>,
    ) -> Result<()> {
        self.paging.add(observation.paging)?;
        self.rar.add(observation.rar)?;
        for (history, checked, count, kind, detail) in [
            (
                &mut self.checked_paging,
                observation.coverage.paging_checked_us,
                observation.paging.messages,
                FindingKind::PagingRateSpike,
                "Count-only paging activity is far above the recorded baseline rate.",
            ),
            (
                &mut self.checked_rar,
                observation.coverage.rar_checked_us,
                observation.rar.messages,
                FindingKind::RarRateSpike,
                "Random-access response activity is far above the recorded baseline rate.",
            ),
        ] {
            if let Some((baseline, current)) =
                history.record(CheckedActivity::observed(checked, count), chronological)?
            {
                findings.push(Finding::new(kind, Severity::Medium, detail, json!({
                    "baseline_messages": baseline.messages, "baseline_airtime_us": baseline.airtime_us,
                    "current_messages": current.messages, "current_airtime_us": current.airtime_us,
                })));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub(super) struct ActivityCoverage {
    pub(super) paging_checked_us: u64,
    pub(super) rar_checked_us: u64,
}

impl ActivityCoverage {
    /// A checked occasion cannot extend past the largest input prefix the producer accepts.
    pub(super) fn validate(self, rat: Rat) -> Result<()> {
        let (samples, quantum_us) = match rat {
            Rat::Lte => (crate::lte::raster::MAX_PREFIX_SAMPLES, 1_000),
            Rat::Nr => (crate::nr::MAX_PREFIX_SAMPLES, 500),
            _ => return Ok(()),
        };
        let max_us = samples * 1_000_000 / u64::from(crate::SAMPLE_RATE);
        ensure!(
            [self.paging_checked_us, self.rar_checked_us]
                .iter()
                .all(|&us| us <= max_us && us.is_multiple_of(quantum_us)),
            "checked cellular airtime exceeds the producer prefix or is not a whole radio occasion"
        );
        Ok(())
    }
}
