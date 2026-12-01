//! Project GSM synchronization and decoded BCCH system information.

use super::super::{
    ActivityCoverage, CellObservation, Identity, IdentityBasis, LoadedReport, MeasurementSample,
    PagingTotals, RarTotals, Rat, global_keys,
};
use super::{ChannelContext, bands_from_contexts, digits, field_u64, finite_f64, format_digits};
use serde_json::{Map, Value, json};

fn gsm_plmn(location: &Map<String, Value>) -> Option<String> {
    let mcc = digits(location.get("mcc"))?;
    let mnc = digits(location.get("mnc"))?;
    (mcc.len() == 3 && (2..=3).contains(&mnc.len()))
        .then(|| format!("{}-{}", format_digits(&mcc), format_digits(&mnc)))
}

pub(super) fn gsm_observation(
    cell: &Map<String, Value>,
    context: &ChannelContext,
    report: &LoadedReport,
) -> Option<CellObservation> {
    let synchronization = cell.get("synchronization")?.as_object()?;
    let bsic = u8::try_from(field_u64(synchronization, "bsic")?).ok()?;
    if bsic > 63 {
        return None;
    }
    let messages = cell
        .get("bcch_messages")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let mut identity = Identity {
        rat: Rat::Gsm,
        basis: IdentityBasis::Physical,
        plmns: Vec::new(),
        tracking_area_code: None,
        cell_identity: None,
        physical_cell_id: None,
        narrowband_cell_id: None,
        bsic: Some(bsic),
    };
    let mut combined = Map::new();
    for message in messages {
        let Some(message_type) = message.get("message_type").and_then(Value::as_str) else {
            continue;
        };
        combined.insert(message_type.to_owned(), message.clone());
        if let Some(location) = message.get("location_area").and_then(Value::as_object)
            && let Some(plmn) = gsm_plmn(location)
        {
            identity.plmns = vec![plmn];
            identity.tracking_area_code =
                field_u64(location, "lac").filter(|value| u16::try_from(*value).is_ok());
        }
        if let Some(cell_identity) = field_u64(message.as_object()?, "cell_identity")
            .filter(|value| *value <= u64::from(u16::MAX))
        {
            identity.cell_identity = Some(cell_identity);
        }
    }
    if !identity.plmns.is_empty()
        && identity.tracking_area_code.is_some()
        && identity.cell_identity.is_some()
    {
        identity.basis = IdentityBasis::GsmGlobal;
    }
    let global_key = global_keys(&identity).next();
    let physical_alias = context.channel_frequency_hz.map_or_else(
        || format!("gsm:bsic:{bsic}"),
        |frequency| format!("gsm:channel:{frequency}:bsic:{bsic}"),
    );
    let mut configuration = Map::new();
    configuration.insert("rat".to_owned(), json!("gsm"));
    configuration.insert(
        "synchronization".to_owned(),
        json!({
            "bsic": bsic,
            "ncc": field_u64(synchronization, "ncc"),
            "bcc": field_u64(synchronization, "bcc"),
        }),
    );
    if !combined.is_empty() {
        configuration.insert("bcch_messages".to_owned(), Value::Object(combined));
    }
    Some(CellObservation {
        identity,
        global_key,
        physical_alias,
        frequency_hz: context.channel_frequency_hz,
        bands: bands_from_contexts(&context.frequency_contexts),
        configuration: Value::Object(configuration),
        measurements: MeasurementSample {
            mean_carrier_offset_hz: finite_f64(cell.get("carrier_offset_hz")),
            strongest_sync_score: finite_f64(cell.get("synchronization_score")),
            ..MeasurementSample::default()
        },
        pbch_confirmed: false,
        sib1_confirmed: false,
        alternate_sync_run: false,
        paging: PagingTotals::default(),
        rar: RarTotals::default(),
        coverage: ActivityCoverage::default(),
        observed_at_unix_ms: report.observed_at_unix_ms,
        source_sha256: report.sha256.clone(),
    })
}
