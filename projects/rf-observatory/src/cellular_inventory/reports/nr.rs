//! Attribute NR broadcast and activity records to their physical cell.

use super::super::configuration::canonical_json;
use super::super::{
    ActivityCoverage, CellObservation, Identity, IdentityBasis, LoadedReport, PagingTotals,
    RarTotals, Rat, global_keys,
};
use super::{
    ChannelContext, bands_from_contexts, ensure_valid_pci, field_u64, measurement_sample,
    plmns_from_nr, rar_totals_from_summaries, record_counts,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct NrBroadcasts<'a> {
    pub(super) sib1: BTreeMap<u16, &'a Value>,
    pub(super) exposure: BTreeMap<u16, ActivityCoverage>,
}

impl<'a> NrBroadcasts<'a> {
    pub(super) fn read(channel: &'a Value, version: u32) -> Result<Self> {
        let mut result = Self {
            sib1: BTreeMap::new(),
            exposure: nr_coverage(channel)?,
        };
        if let Some(evidence) = channel["pbch"].get("sib1").filter(|value| !value.is_null()) {
            let rows = if version == 1 {
                ensure!(evidence.is_object(), "schema 1 NR SIB1 must be one object");
                std::slice::from_ref(evidence)
            } else {
                evidence
                    .as_array()
                    .context("schema 2 NR SIB1 must be an array")?
                    .as_slice()
            };
            for row in rows {
                let pci = row["physical_cell_id"]
                    .as_u64()
                    .and_then(|id| u16::try_from(id).ok())
                    .context("NR SIB1 lacks PCI")?;
                let data = row
                    .get("sib1")
                    .filter(|value| value.is_object())
                    .context("NR SIB1 lacks decoded fields")?;
                ensure!(
                    result.sib1.insert(pci, data).is_none(),
                    "duplicate NR SIB1 for PCI {pci}"
                );
            }
        }
        if version == 2
            && let Some(entries) = channel["pbch"].get("system_information")
        {
            let cells: BTreeSet<_> = super::array(channel, "cells")?
                .iter()
                .filter_map(|cell| cell["physical_cell_id"].as_u64())
                .collect();
            for entry in entries
                .as_array()
                .context("invalid NR system information")?
            {
                let pci = entry["physical_cell_id"]
                    .as_u64()
                    .context("NR system information lacks PCI")?;
                ensure!(
                    cells.contains(&pci),
                    "NR system information references an unreported cell"
                );
                if let Some(rows) = entry.get("occurrences") {
                    ensure!(
                        rows.as_array()
                            .context("invalid NR system information occurrences")?
                            .iter()
                            .all(|row| row["physical_cell_id"].as_u64() == Some(pci)),
                        "NR system information occurrence belongs to another cell"
                    );
                }
            }
        }
        Ok(result)
    }
}

#[derive(Deserialize)]
struct NrExposure {
    physical_cell_id: u16,
    paging_slots: u64,
    rar_slots: u64,
    slot_duration_us: u64,
}

fn nr_coverage(channel: &Value) -> Result<BTreeMap<u16, ActivityCoverage>> {
    let mut coverage = BTreeMap::new();
    if let Some(values) = channel["pbch"].get("activity_exposure") {
        for item in Vec::<NrExposure>::deserialize(values)? {
            ensure!(
                matches!(item.slot_duration_us, 500 | 1_000),
                "invalid NR slot duration"
            );
            let airtime = |slots: u64| {
                slots
                    .checked_mul(item.slot_duration_us)
                    .context("NR checked airtime overflow")
            };
            let entry = ActivityCoverage {
                paging_checked_us: airtime(item.paging_slots)?,
                rar_checked_us: airtime(item.rar_slots)?,
            };
            ensure!(
                coverage.insert(item.physical_cell_id, entry).is_none(),
                "duplicate NR cell exposure"
            );
        }
    }
    Ok(coverage)
}

fn nr_system_information_configuration(
    pbch: Option<&Map<String, Value>>,
    pci: u16,
) -> Option<Value> {
    let mut combined = Map::new();
    for entry in pbch
        .and_then(|pbch| pbch.get("system_information"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for occurrence in entry
            .get("occurrences")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if occurrence.get("physical_cell_id").and_then(Value::as_u64) != Some(u64::from(pci)) {
                continue;
            }
            let Some(information) = occurrence
                .get("system_information")
                .and_then(Value::as_object)
            else {
                continue;
            };
            for key in ["sib2", "sib3", "sib4", "sib5"] {
                if let Some(value) = information.get(key).filter(|value| !value.is_null()) {
                    combined.insert(key.to_owned(), value.clone());
                }
            }
        }
    }
    (!combined.is_empty()).then_some(Value::Object(combined))
}

fn nr_configuration(
    pbch: Option<&Map<String, Value>>,
    pci: u16,
    sib1: Option<&Value>,
) -> (Value, bool) {
    let mut configuration = Map::new();
    configuration.insert("rat".to_owned(), json!("nr"));
    let mut interpretations = Vec::new();
    let mut seen = BTreeSet::new();
    let mut pbch_confirmed = false;
    if let Some(frames) = pbch
        .and_then(|pbch| pbch.get("frames"))
        .and_then(Value::as_array)
    {
        for frame in frames {
            if frame.get("physical_cell_id").and_then(Value::as_u64) != Some(u64::from(pci)) {
                continue;
            }
            pbch_confirmed = true;
            if let Some(values) = frame.get("interpretations").and_then(Value::as_array) {
                for value in values {
                    let Some(source) = value.get("mib").and_then(Value::as_object) else {
                        continue;
                    };
                    let mut mib = source.clone();
                    mib.remove("system_frame_number");
                    mib.remove("half_frame");
                    mib.remove("ssb_index");
                    let wrapped = json!({
                        "l_max": value.get("l_max").cloned().unwrap_or(Value::Null),
                        "mib": Value::Object(mib),
                    });
                    if seen.insert(canonical_json(&wrapped)) {
                        interpretations.push(wrapped);
                    }
                }
            }
        }
    }
    interpretations.sort_by_key(canonical_json);
    match interpretations.len() {
        1 => {
            configuration.insert("mib".to_owned(), interpretations.remove(0));
        }
        count if count > 1 => {
            configuration.insert(
                "mib_interpretations".to_owned(),
                Value::Array(interpretations),
            );
        }
        _ => {}
    }
    if let Some(sib1) = sib1 {
        configuration.insert("sib1".to_owned(), sib1.clone());
    }
    if let Some(system_information) = nr_system_information_configuration(pbch, pci) {
        configuration.insert("system_information".to_owned(), system_information);
    }
    (Value::Object(configuration), pbch_confirmed)
}

fn nr_paging_totals(pbch: Option<&Map<String, Value>>, pci: u16) -> Option<PagingTotals> {
    let mut totals = PagingTotals::default();
    if let Some(messages) = pbch
        .and_then(|pbch| pbch.get("paging"))
        .and_then(Value::as_array)
    {
        for message in messages {
            if message.get("physical_cell_id").and_then(Value::as_u64) != Some(u64::from(pci)) {
                continue;
            }
            totals.messages += 1;
            if let Some(summary) = message.get("summary").and_then(Value::as_object) {
                let [ng_5g, i_rnti] =
                    record_counts(summary, ["ng_5g_s_tmsi_records", "full_i_rnti_records"], 32)?;
                totals.ng_5g_s_tmsi_records += ng_5g;
                totals.full_i_rnti_records += i_rnti;
            }
        }
    }
    Some(totals)
}

fn nr_rar_totals(pbch: Option<&Map<String, Value>>, pci: u16) -> RarTotals {
    let empty = Vec::new();
    let messages = pbch
        .and_then(|pbch| pbch.get("rar"))
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    rar_totals_from_summaries(messages.iter().filter_map(|message| {
        (message.get("physical_cell_id").and_then(Value::as_u64) == Some(u64::from(pci)))
            .then(|| message.get("summary").and_then(Value::as_object))
            .flatten()
    }))
}

pub(super) fn nr_observation(
    cell: &Map<String, Value>,
    pci: u16,
    pbch: Option<&Map<String, Value>>,
    sib1: Option<&Value>,
    context: &ChannelContext,
    report: &LoadedReport,
) -> Option<CellObservation> {
    ensure_valid_pci(Rat::Nr, pci)?;
    let sib1_object = sib1.and_then(Value::as_object);
    let mut identity = Identity {
        rat: Rat::Nr,
        basis: IdentityBasis::Physical,
        plmns: Vec::new(),
        tracking_area_code: None,
        cell_identity: None,
        physical_cell_id: Some(pci),
        narrowband_cell_id: None,
        bsic: None,
    };
    if let Some(sib1) = sib1_object {
        identity.plmns = plmns_from_nr(sib1);
        identity.tracking_area_code =
            field_u64(sib1, "tracking_area_code").filter(|value| *value < (1_u64 << 24));
        identity.cell_identity =
            field_u64(sib1, "cell_identity").filter(|value| *value < (1_u64 << 36));
        if !identity.plmns.is_empty() && identity.cell_identity.is_some() {
            identity.basis = IdentityBasis::Sib1Global;
        }
    }
    let (configuration, pbch_confirmed) = nr_configuration(pbch, pci, sib1);
    let physical_alias = match (context.ss_ref_hz, context.subcarrier_spacing_hz) {
        (Some(frequency), Some(spacing)) => {
            format!("nr:ss_ref:{frequency}:scs:{spacing}:pci:{pci}")
        }
        _ => format!("nr:pci:{pci}"),
    };
    let global_key = global_keys(&identity).next();
    Some(CellObservation {
        identity,
        global_key,
        physical_alias,
        frequency_hz: context.ss_ref_hz,
        bands: bands_from_contexts(&context.frequency_contexts),
        configuration,
        measurements: measurement_sample(cell),
        pbch_confirmed: pbch_confirmed || sib1.is_some(),
        sib1_confirmed: sib1.is_some(),
        alternate_sync_run: false,
        paging: nr_paging_totals(pbch, pci)?,
        rar: nr_rar_totals(pbch, pci),
        coverage: ActivityCoverage::default(),
        observed_at_unix_ms: report.observed_at_unix_ms,
        source_sha256: report.sha256.clone(),
    })
}
