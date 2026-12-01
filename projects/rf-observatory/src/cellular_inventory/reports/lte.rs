//! Extract LTE broadcast configuration, synchronization and count-only observations.

use super::super::{
    ActivityCoverage, CellObservation, Identity, IdentityBasis, LoadedReport, PagingTotals,
    RarTotals, Rat, global_keys,
};
use super::{
    ChannelContext, bands_from_contexts, ensure_valid_pci, field_string, field_u64,
    measurement_sample, plmns_from_lte, rar_totals_from_summaries, record_counts,
};
use serde_json::{Map, Value, json};

fn lte_paging_totals(cell: &Map<String, Value>) -> Option<PagingTotals> {
    let mut totals = PagingTotals::default();
    if let Some(messages) = cell.get("paging").and_then(Value::as_array) {
        for message in messages {
            let Some(summary) = message.get("summary").and_then(Value::as_object) else {
                continue;
            };
            totals.messages += 1;
            let [s_tmsi, imsi, ng_5g, i_rnti, unknown] = record_counts(
                summary,
                [
                    "s_tmsi_records",
                    "imsi_records",
                    "ng_5g_s_tmsi_records",
                    "full_i_rnti_records",
                    "extension_unknown_records",
                ],
                16,
            )?;
            let [ps, cs] = record_counts(summary, ["ps_domain_records", "cs_domain_records"], 16)?;
            totals.s_tmsi_records += s_tmsi;
            totals.imsi_records += imsi;
            totals.ng_5g_s_tmsi_records += ng_5g;
            totals.full_i_rnti_records += i_rnti;
            totals.extension_unknown_records += unknown;
            totals.ps_domain_records += ps;
            totals.cs_domain_records += cs;
            totals.system_info_modification_messages += u64::from(
                summary
                    .get("system_info_modification")
                    .and_then(Value::as_bool)
                    == Some(true),
            );
            totals.etws_messages +=
                u64::from(summary.get("etws_indication").and_then(Value::as_bool) == Some(true));
        }
    }
    Some(totals)
}

fn lte_rar_totals(cell: &Map<String, Value>) -> RarTotals {
    let empty = Vec::new();
    let messages = cell.get("rar").and_then(Value::as_array).unwrap_or(&empty);
    rar_totals_from_summaries(
        messages
            .iter()
            .filter_map(|message| message.get("summary").and_then(Value::as_object)),
    )
}

fn lte_system_information_configuration(cell: &Map<String, Value>) -> Option<Value> {
    let mut combined = Map::new();
    for entry in cell
        .get("system_information")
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
            let Some(information) = occurrence
                .get("system_information")
                .and_then(Value::as_object)
            else {
                continue;
            };
            for key in ["sib2", "sib3", "sib4", "sib5", "sib6", "sib7", "sib8"] {
                if let Some(value) = information.get(key).filter(|value| !value.is_null()) {
                    combined.insert(key.to_owned(), value.clone());
                }
            }
        }
    }
    (!combined.is_empty()).then_some(Value::Object(combined))
}

fn lte_configuration(cell: &Map<String, Value>, sib1: Option<&Value>) -> Value {
    let mut configuration = Map::new();
    configuration.insert("rat".to_owned(), json!("lte"));
    if let Some(value) = field_string(cell, "duplex") {
        configuration.insert("duplex".to_owned(), json!(value));
    }
    if let Some(value) = field_string(cell, "cyclic_prefix") {
        configuration.insert("cyclic_prefix".to_owned(), json!(value));
    }
    if let Some(confirmation) = cell
        .get("pbch")
        .and_then(|pbch| pbch.get("confirmations"))
        .and_then(Value::as_array)
        .and_then(|confirmations| confirmations.first())
        .and_then(Value::as_object)
    {
        let mut mib = Map::new();
        if let Some(value) = confirmation.get("antenna_ports") {
            mib.insert("antenna_ports".to_owned(), value.clone());
        }
        if let Some(source) = confirmation
            .get("checks")
            .and_then(Value::as_array)
            .and_then(|checks| checks.first())
            .and_then(|check| check.get("mib"))
            .and_then(Value::as_object)
        {
            let mut source = source.clone();
            source.remove("system_frame_number");
            mib.extend(source);
        }
        configuration.insert("mib".to_owned(), Value::Object(mib));
    }
    if let Some(sib1) = sib1 {
        configuration.insert("sib1".to_owned(), sib1.clone());
    }
    if let Some(system_information) = lte_system_information_configuration(cell) {
        configuration.insert("system_information".to_owned(), system_information);
    }
    Value::Object(configuration)
}

pub(super) fn lte_observation(
    cell: &Map<String, Value>,
    context: &ChannelContext,
    report: &LoadedReport,
) -> Option<CellObservation> {
    let pci = u16::try_from(field_u64(cell, "physical_cell_id")?).ok()?;
    ensure_valid_pci(Rat::Lte, pci)?;
    let sib1 = cell
        .get("sib1")
        .and_then(|evidence| evidence.get("sib1"))
        .filter(|value| !value.is_null());
    let sib1_object = sib1.and_then(Value::as_object);
    let mut identity = Identity {
        rat: Rat::Lte,
        basis: IdentityBasis::Physical,
        plmns: Vec::new(),
        tracking_area_code: None,
        cell_identity: None,
        physical_cell_id: Some(pci),
        narrowband_cell_id: None,
        bsic: None,
    };
    if let Some(sib1) = sib1_object {
        identity.plmns = plmns_from_lte(sib1);
        identity.tracking_area_code =
            field_u64(sib1, "tracking_area_code").filter(|value| u16::try_from(*value).is_ok());
        identity.cell_identity =
            field_u64(sib1, "cell_identity").filter(|value| *value < (1_u64 << 28));
        if !identity.plmns.is_empty() && identity.cell_identity.is_some() {
            identity.basis = IdentityBasis::Sib1Global;
        }
    }
    let global_key = global_keys(&identity).next();
    let physical_alias = context.channel_frequency_hz.map_or_else(
        || format!("lte:pci:{pci}"),
        |frequency| format!("lte:channel:{frequency}:pci:{pci}"),
    );
    let pbch_confirmed = cell
        .get("pbch")
        .and_then(|pbch| pbch.get("confirmations"))
        .and_then(Value::as_array)
        .is_some_and(|confirmations| !confirmations.is_empty());
    Some(CellObservation {
        identity,
        global_key,
        physical_alias,
        frequency_hz: context.channel_frequency_hz,
        bands: bands_from_contexts(&context.frequency_contexts),
        configuration: lte_configuration(cell, sib1),
        measurements: measurement_sample(cell),
        pbch_confirmed,
        sib1_confirmed: sib1.is_some(),
        alternate_sync_run: cell
            .get("alternate_sync_run")
            .is_some_and(|value| !value.is_null()),
        paging: lte_paging_totals(cell)?,
        rar: lte_rar_totals(cell),
        coverage: ActivityCoverage::default(),
        observed_at_unix_ms: report.observed_at_unix_ms,
        source_sha256: report.sha256.clone(),
    })
}
