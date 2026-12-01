//! Project narrowband synchronization and clock-independent configuration.

use super::super::{
    ActivityCoverage, CellObservation, Identity, IdentityBasis, LoadedReport, MeasurementSample,
    PagingTotals, RarTotals, Rat, global_keys,
};
use super::{
    ChannelContext, bands_from_contexts, ensure_valid_pci, field_u64, finite_f64, plmns_from_lte,
};
use serde_json::{Map, Value, json};

pub(super) fn nb_iot_observation(
    cell: &Map<String, Value>,
    context: &ChannelContext,
    report: &LoadedReport,
) -> Option<CellObservation> {
    let cell_id = u16::try_from(field_u64(cell, "narrowband_cell_id")?).ok()?;
    ensure_valid_pci(Rat::NbIot, cell_id)?;
    let mut measurements = MeasurementSample {
        secondary_sync_score: finite_f64(cell.get("nsss_score")),
        ..MeasurementSample::default()
    };
    if let Some(observations) = cell.get("observations").and_then(Value::as_array) {
        let offsets: Vec<f64> = observations
            .iter()
            .filter_map(|item| finite_f64(item.get("carrier_offset_hz")))
            .collect();
        if !offsets.is_empty() {
            measurements.mean_carrier_offset_hz =
                Some(offsets.iter().sum::<f64>() / offsets.len() as f64);
        }
        measurements.strongest_sync_score = observations
            .iter()
            .filter_map(|item| finite_f64(item.get("npss_score")))
            .fold(None, |best: Option<f64>, value| {
                Some(best.map_or(value, |current| current.max(value)))
            });
    }
    let mut configuration = Map::new();
    configuration.insert("rat".to_owned(), json!("nb_iot"));
    if let Some(broadcast) = cell.get("broadcast").and_then(Value::as_object) {
        let mut mib = Map::new();
        if let Some(value) = broadcast.get("antenna_ports") {
            mib.insert("antenna_ports".to_owned(), value.clone());
        }
        if let Some(source) = broadcast.get("mib").and_then(Value::as_object) {
            let mut source = source.clone();
            source.remove("system_frame_number_msb");
            source.remove("hyper_sfn_lsb");
            mib.extend(source);
        }
        configuration.insert("mib_nb".to_owned(), Value::Object(mib));
    }
    let sib1 = cell
        .get("sib1")
        .and_then(|evidence| evidence.get("sib1"))
        .filter(|value| !value.is_null());
    if let Some(fields) = sib1.and_then(Value::as_object) {
        let mut stable = fields.clone();
        stable.remove("hyper_sfn_msb");
        configuration.insert("sib1".to_owned(), Value::Object(stable));
    }
    let mut identity = Identity {
        rat: Rat::NbIot,
        basis: IdentityBasis::NarrowbandPhysical,
        plmns: Vec::new(),
        tracking_area_code: None,
        cell_identity: None,
        physical_cell_id: None,
        narrowband_cell_id: Some(cell_id),
        bsic: None,
    };
    if let Some(sib1_object) = sib1.and_then(Value::as_object) {
        identity.plmns = plmns_from_lte(sib1_object);
        identity.tracking_area_code = field_u64(sib1_object, "tracking_area_code")
            .filter(|value| u16::try_from(*value).is_ok());
        identity.cell_identity =
            field_u64(sib1_object, "cell_identity").filter(|value| *value < (1_u64 << 28));
        if !identity.plmns.is_empty() && identity.cell_identity.is_some() {
            identity.basis = IdentityBasis::Sib1Global;
        }
    }
    let global_key = global_keys(&identity).next();
    let physical_alias = context.channel_frequency_hz.map_or_else(
        || format!("nb_iot:ncellid:{cell_id}"),
        |frequency| format!("nb_iot:anchor:{frequency}:ncellid:{cell_id}"),
    );
    Some(CellObservation {
        identity,
        global_key,
        physical_alias,
        frequency_hz: context.channel_frequency_hz,
        bands: bands_from_contexts(&context.frequency_contexts),
        configuration: Value::Object(configuration),
        measurements,
        pbch_confirmed: cell.get("broadcast").is_some_and(|value| !value.is_null()),
        sib1_confirmed: sib1.is_some(),
        alternate_sync_run: false,
        paging: PagingTotals::default(),
        rar: RarTotals::default(),
        coverage: ActivityCoverage::default(),
        observed_at_unix_ms: report.observed_at_unix_ms,
        source_sha256: report.sha256.clone(),
    })
}
