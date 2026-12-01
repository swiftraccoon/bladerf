//! Assess observed changes relative to already ingested observations.

use super::{
    ACTIVITY_BASELINE_MIN_US, ACTIVITY_CURRENT_MIN_US, ACTIVITY_SPIKE_MIN_EVENTS, CellObservation,
    DIFFERENTIAL_CFO_THRESHOLD_HZ, DIFFERENTIAL_DRIFT_THRESHOLD_PPM, Finding, FindingKind,
    InventoryEntry, Severity, configuration_sha256, conflicting_paths,
};
use serde_json::json;

fn activity_rate(events: u64, airtime_us: u64) -> Option<f64> {
    (airtime_us > 0).then(|| events as f64 * 1_000_000.0 / airtime_us as f64)
}

pub(super) fn is_spike(
    baseline_events: u64,
    baseline_us: u64,
    current_events: u64,
    current_us: u64,
) -> bool {
    if baseline_us < ACTIVITY_BASELINE_MIN_US
        || current_us < ACTIVITY_CURRENT_MIN_US
        || current_events < ACTIVITY_SPIKE_MIN_EVENTS
    {
        return false;
    }
    let (Some(baseline), Some(current)) = (
        activity_rate(baseline_events, baseline_us),
        activity_rate(current_events, current_us),
    ) else {
        return false;
    };
    current >= (baseline * 10.0).max(baseline + 1.0)
}
pub(super) fn assess_observation(
    baseline: Option<&InventoryEntry>,
    observation: &CellObservation,
    reassigned: Option<&str>,
    ambiguous: bool,
    promoted: bool,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    if baseline.is_none() {
        findings.push(Finding::new(
            FindingKind::NewCell,
            Severity::Info,
            "Cell identity was not present in the inventory.",
            json!({"physical_alias": observation.physical_alias}),
        ));
    }
    if promoted {
        findings.push(Finding::new(
            FindingKind::IdentityLinkedToGlobalIdentity,
            Severity::Info,
            "A physical identity was linked to a SIB1 global identity.",
            json!({"physical_alias": observation.physical_alias}),
        ));
    }
    if let Some(previous) = reassigned {
        findings.push(Finding::new(
            FindingKind::PhysicalIdentityReassigned,
            Severity::High,
            "The same frequency and physical identity now carries a different global identity.",
            json!({
                "physical_alias": observation.physical_alias,
                "previous_key": previous,
            }),
        ));
    }
    if ambiguous {
        findings.push(Finding::new(
            FindingKind::AmbiguousPhysicalIdentity,
            Severity::Medium,
            "A synchronization-only observation matches more than one known global identity.",
            json!({"physical_alias": observation.physical_alias}),
        ));
    }
    if let Some(baseline) =
        baseline.filter(|entry| observation.observed_at_unix_ms >= entry.last_observed_at_unix_ms)
    {
        let mut paths = Vec::new();
        conflicting_paths(
            &baseline.latest_configuration,
            &observation.configuration,
            "",
            &mut paths,
        );
        if !paths.is_empty() {
            findings.push(Finding::new(
                FindingKind::ConfigurationChanged,
                Severity::Medium,
                "Broadcast configuration differs on fields observed previously.",
                json!({
                    "changed_paths": paths,
                    "previous_configuration_sha256": configuration_sha256(&baseline.latest_configuration),
                    "current_configuration_sha256": configuration_sha256(&observation.configuration),
                }),
            ));
        }
        if baseline.identity.basis.is_global()
            && let Some(pci) = observation.identity.physical_cell_id
            && !baseline.physical_cell_ids.is_empty()
            && !baseline.physical_cell_ids.contains(&pci)
        {
            findings.push(Finding::new(
                FindingKind::PhysicalIdentityChanged,
                Severity::Medium,
                "A known global identity appeared with a new physical cell ID.",
                json!({
                    "previous_physical_cell_ids": baseline.physical_cell_ids,
                    "current_physical_cell_id": pci,
                }),
            ));
        }
        if let Some(frequency) = observation.frequency_hz
            && !baseline.frequencies_hz.is_empty()
            && !baseline.frequencies_hz.contains(&frequency)
        {
            findings.push(Finding::new(
                FindingKind::FrequencyChanged,
                Severity::Medium,
                "A known cell appeared on a frequency not previously recorded for it.",
                json!({
                    "previous_frequencies_hz": baseline.frequencies_hz,
                    "current_frequency_hz": frequency,
                }),
            ));
        }
        if let (Some(previous), Some(current)) = (
            baseline.latest_measurements.differential,
            observation.measurements.differential,
        ) && previous.reference_physical_cell_id == current.reference_physical_cell_id
        {
            let cfo_delta = (current.cfo_offset_hz - previous.cfo_offset_hz).abs();
            let drift_delta =
                (current.timing_drift_offset_ppm - previous.timing_drift_offset_ppm).abs();
            if cfo_delta > DIFFERENTIAL_CFO_THRESHOLD_HZ
                || drift_delta > DIFFERENTIAL_DRIFT_THRESHOLD_PPM
            {
                findings.push(Finding::new(
                    FindingKind::DifferentialFingerprintChanged,
                    Severity::Medium,
                    "Differential clock evidence changed against the same co-channel reference.",
                    json!({
                        "reference_physical_cell_id": current.reference_physical_cell_id,
                        "cfo_delta_hz": cfo_delta,
                        "timing_drift_delta_ppm": drift_delta,
                    }),
                ));
            }
        }
    }
    if observation.alternate_sync_run {
        findings.push(Finding::new(
            FindingKind::AlternateSyncRun,
            Severity::Medium,
            "A second synchronization timing comb was observed for the same physical identity.",
            json!({"physical_alias": observation.physical_alias}),
        ));
    }
    if observation.paging.imsi_records > 0 {
        findings.push(Finding::new(
            FindingKind::ImsiPagingObserved,
            Severity::Medium,
            "Paging used IMSI identity records; only the count was retained.",
            json!({"imsi_records": observation.paging.imsi_records}),
        ));
    }
    findings
}
