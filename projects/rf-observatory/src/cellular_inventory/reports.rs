//! Project only the cellular paths belonging to a supported report operation.

mod gsm;
mod lte;
mod narrowband;
mod nr;

use super::{
    ActivityCoverage, CellObservation, DifferentialSample, LoadedReport,
    MAX_OBSERVATIONS_PER_UPDATE, MeasurementSample, RarTotals, Rat, check_stop,
};
use anyhow::{Context, Result, ensure};
use gsm::gsm_observation;
use lte::lte_observation;
use narrowband::nb_iot_observation;
use nr::{NrBroadcasts, nr_observation};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

fn finite_f64(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
}

fn field_u64(object: &Map<String, Value>, name: &str) -> Option<u64> {
    object.get(name).and_then(Value::as_u64)
}

fn field_string<'a>(object: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    object.get(name).and_then(Value::as_str)
}

fn digits(value: Option<&Value>) -> Option<Vec<u8>> {
    value?
        .as_array()?
        .iter()
        .map(|digit| {
            let digit = digit.as_u64()?;
            (digit <= 9).then_some(digit as u8)
        })
        .collect()
}

fn format_digits(digits: &[u8]) -> String {
    digits.iter().map(u8::to_string).collect()
}

fn plmns_from_lte(sib1: &Map<String, Value>) -> Vec<String> {
    let mut result = BTreeSet::new();
    if let Some(plmns) = sib1.get("plmns").and_then(Value::as_array) {
        for plmn in plmns {
            let Some(plmn) = plmn.as_object() else {
                continue;
            };
            if let (Some(mcc), Some(mnc)) = (digits(plmn.get("mcc")), digits(plmn.get("mnc")))
                && mcc.len() == 3
                && (2..=3).contains(&mnc.len())
            {
                result.insert(format!("{}-{}", format_digits(&mcc), format_digits(&mnc)));
            }
        }
    }
    result.into_iter().collect()
}

fn plmns_from_nr(sib1: &Map<String, Value>) -> Vec<String> {
    let mut result = BTreeSet::new();
    let mut inherited_mcc: Option<Vec<u8>> = None;
    if let Some(plmns) = sib1.get("plmns").and_then(Value::as_array) {
        for plmn in plmns {
            let Some(plmn) = plmn.as_object() else {
                continue;
            };
            if let Some(mcc) = digits(plmn.get("mcc")) {
                inherited_mcc = Some(mcc);
            }
            if let (Some(mcc), Some(mnc)) = (inherited_mcc.clone(), digits(plmn.get("mnc")))
                && mcc.len() == 3
                && (2..=3).contains(&mnc.len())
            {
                result.insert(format!("{}-{}", format_digits(&mcc), format_digits(&mnc)));
            }
        }
    }
    result.into_iter().collect()
}

fn bands_from_contexts(contexts: &[Value]) -> Vec<u16> {
    contexts
        .iter()
        .filter_map(|context| context.get("band").and_then(Value::as_u64))
        .filter_map(|band| u16::try_from(band).ok())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn measurement_sample(cell: &Map<String, Value>) -> MeasurementSample {
    let measurements = cell.get("measurements");
    let get = |name: &str| finite_f64(measurements.and_then(|value| value.get(name)));
    let differential = cell
        .get("differential_fingerprint")
        .and_then(Value::as_object)
        .and_then(|value| {
            Some(DifferentialSample {
                reference_physical_cell_id: u16::try_from(field_u64(
                    value,
                    "reference_physical_cell_id",
                )?)
                .ok()?,
                cfo_offset_hz: finite_f64(value.get("cfo_offset_hz"))?,
                timing_drift_offset_ppm: finite_f64(value.get("timing_drift_offset_ppm"))?,
            })
        });
    MeasurementSample {
        mean_carrier_offset_hz: get("mean_carrier_offset_hz"),
        timing_drift_ppm: get("timing_drift_ppm"),
        strongest_sync_score: get("strongest_pss_score"),
        secondary_sync_score: get("strongest_sss_score"),
        differential,
    }
}

/// Paging record identities partition one bounded ASN.1 list. Legacy
/// summaries can omit zero counters.
fn record_counts<const N: usize>(
    summary: &Map<String, Value>,
    names: [&str; N],
    limit: u64,
) -> Option<[u64; N]> {
    let mut counts = [0; N];
    let mut remaining = limit;
    for (count, field) in counts.iter_mut().zip(names) {
        *count = match summary.get(field) {
            Some(value) => value.as_u64()?,
            None => 0,
        };
        remaining = remaining.checked_sub(*count)?;
    }
    Some(counts)
}

fn rar_totals_from_summaries<'a>(
    summaries: impl Iterator<Item = &'a Map<String, Value>>,
) -> RarTotals {
    let mut totals = RarTotals::default();
    for summary in summaries {
        totals.messages += 1;
        totals.entries += summary
            .get("entries")
            .and_then(Value::as_array)
            .map_or(0, |entries| entries.len() as u64);
        totals.backoff_messages += u64::from(
            summary
                .get("backoff_indicator")
                .is_some_and(|value| !value.is_null()),
        );
    }
    totals
}

fn ensure_valid_pci(rat: Rat, pci: u16) -> Option<()> {
    match rat {
        Rat::Lte | Rat::NbIot if pci < 504 => Some(()),
        Rat::Nr if pci < 1008 => Some(()),
        _ => None,
    }
}

fn update_context(object: &Map<String, Value>, context: &mut ChannelContext) {
    if let Some(profile) = object.get("profile").and_then(Value::as_object) {
        if let Some(value) = field_u64(profile, "ss_ref_hz") {
            context.ss_ref_hz = Some(value);
        }
        if let Some(value) = field_u64(profile, "subcarrier_spacing_hz")
            && let Ok(value) = u32::try_from(value)
        {
            context.subcarrier_spacing_hz = Some(value);
        }
    }
    if let Some(value) = field_u64(object, "channel_frequency_hz") {
        context.channel_frequency_hz = Some(value);
    }
    if let Some(contexts) = object.get("frequency_contexts").and_then(Value::as_array) {
        context.frequency_contexts = contexts.clone();
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
enum ReportKind {
    #[serde(rename = "identify_lte_in_saved_iq")]
    Lte,
    #[serde(rename = "identify_lte_raster_in_saved_iq")]
    LteRaster,
    #[serde(rename = "identify_nr_in_saved_iq")]
    Nr,
    #[serde(rename = "identify_nb_iot_sync_in_saved_iq")]
    NbIot,
    #[serde(rename = "identify_gsm_bcch_in_saved_iq")]
    Gsm,
    #[serde(rename = "identify_lte_in_saved_sweeps")]
    LteSweep,
    #[serde(rename = "identify_nr_in_saved_sweeps")]
    NrSweep,
    #[serde(rename = "replay_saved_sweep")]
    Combined,
}

#[derive(Deserialize)]
struct Header {
    schema_version: u32,
    operation: ReportKind,
}

impl Header {
    fn read(value: &Value) -> Result<Self> {
        let header = Self::deserialize(value).context("invalid cellular report header")?;
        ensure!(
            header.schema_version == 1
                || (header.schema_version == 2
                    && matches!(header.operation, ReportKind::Nr | ReportKind::NrSweep)),
            "unsupported {:?} cellular report schema {}",
            header.operation,
            header.schema_version
        );
        Ok(header)
    }
}

fn array<'a>(value: &'a Value, field: &str) -> Result<&'a [Value]> {
    value[field]
        .as_array()
        .map(Vec::as_slice)
        .with_context(|| format!("cellular report lacks {field} array"))
}

pub(super) fn observations(
    report: &LoadedReport,
    stop: &AtomicBool,
) -> Result<Vec<CellObservation>> {
    let mut observations = Vec::new();
    Extraction {
        report,
        observations: &mut observations,
        stop,
    }
    .extract()?;
    Ok(observations)
}

/// Walk only the channel and dwell paths published by the selected producer.
struct Extraction<'a> {
    report: &'a LoadedReport,
    observations: &'a mut Vec<CellObservation>,
    stop: &'a AtomicBool,
}

impl Extraction<'_> {
    fn channel(&mut self, rat: Rat, version: u32, channel: &Value) -> Result<()> {
        let mut context = ChannelContext::default();
        update_context(
            channel.as_object().context("invalid cellular channel")?,
            &mut context,
        );
        match rat {
            Rat::Nr => ensure!(
                context.ss_ref_hz.is_some_and(|hz| hz > 0)
                    && matches!(context.subcarrier_spacing_hz, Some(15_000 | 30_000)),
                "missing or invalid NR channel profile"
            ),
            _ => ensure!(
                context.channel_frequency_hz.is_some_and(|hz| hz > 0),
                "missing cellular channel frequency"
            ),
        }
        let mut broadcasts = if rat == Rat::Nr {
            NrBroadcasts::read(channel, version)?
        } else {
            NrBroadcasts::default()
        };
        for value in array(channel, "cells")? {
            check_stop(self.stop)?;
            let cell = value.as_object().context("invalid cellular observation")?;
            let samples = value["observations"].as_array().map_or(0, Vec::len);
            let confirmed = match rat {
                Rat::Lte => {
                    samples >= 3 && value["longest_sync_run"].as_u64() == Some(samples as u64)
                }
                Rat::NbIot => {
                    samples >= 3 && value["longest_npss_run"].as_u64() == Some(samples as u64)
                }
                Rat::Nr => {
                    samples >= 2
                        && matches!(
                            value["matched_spacing_ms"].as_u64(),
                            Some(5 | 10 | 20 | 40 | 80 | 160)
                        )
                }
                Rat::Gsm => value["synchronization"]["frame_number"]
                    .as_u64()
                    .is_some_and(|frame| frame < 2_715_648),
            };
            ensure!(
                confirmed,
                "invalid {} synchronization evidence",
                rat.label()
            );
            let mut observation = match rat {
                Rat::Lte => lte_observation(cell, &context, self.report),
                Rat::Nr => field_u64(cell, "physical_cell_id")
                    .and_then(|id| u16::try_from(id).ok())
                    .and_then(|pci| {
                        nr_observation(
                            cell,
                            pci,
                            channel["pbch"].as_object(),
                            broadcasts.sib1.remove(&pci),
                            &context,
                            self.report,
                        )
                    }),
                Rat::NbIot => nb_iot_observation(cell, &context, self.report),
                Rat::Gsm => gsm_observation(cell, &context, self.report),
            }
            .with_context(|| format!("invalid {} cell or activity evidence", rat.label()))?;
            if rat == Rat::Lte
                && let Some(checked) = cell.get("activity_coverage")
            {
                observation.coverage = ActivityCoverage::deserialize(checked)?;
            } else if let Some(pci) = observation.identity.physical_cell_id
                && let Some(checked) = broadcasts.exposure.remove(&pci)
            {
                observation.coverage = checked;
            }
            observation.coverage.validate(rat)?;
            ensure!(
                self.observations.len() < MAX_OBSERVATIONS_PER_UPDATE,
                "cellular reports contain more than {MAX_OBSERVATIONS_PER_UPDATE} cell observations"
            );
            self.observations.push(observation);
        }
        ensure!(
            broadcasts.exposure.is_empty() && broadcasts.sib1.is_empty(),
            "NR broadcast data references an unreported cell"
        );
        Ok(())
    }

    fn channels(&mut self, rat: Rat, version: u32, rows: &[Value]) -> Result<()> {
        for row in rows {
            self.channel(rat, version, row)?;
        }
        Ok(())
    }

    fn dwells(&mut self, rat: Rat, version: u32, payload: &Value) -> Result<()> {
        let field = if rat == Rat::Lte {
            "carriers"
        } else {
            "channels"
        };
        for dwell in array(payload, "dwells")? {
            check_stop(self.stop)?;
            match dwell["status"].as_str() {
                Some("short_dwell") => ensure!(
                    dwell.get("replay").is_none(),
                    "short dwell contains replay results"
                ),
                Some("replayed") => self.channels(rat, version, array(&dwell["replay"], field)?)?,
                _ => anyhow::bail!("unknown cellular dwell status"),
            }
        }
        Ok(())
    }

    fn extract(&mut self) -> Result<()> {
        let value = &self.report.value;
        check_stop(self.stop)?;
        let header = Header::read(value)?;
        let version = header.schema_version;
        match header.operation {
            ReportKind::Lte => self.channel(Rat::Lte, version, value),
            ReportKind::LteRaster => self.channels(Rat::Lte, version, array(value, "channels")?),
            ReportKind::Nr => self.channels(Rat::Nr, version, array(value, "channels")?),
            ReportKind::NbIot => self.channel(Rat::NbIot, version, value),
            ReportKind::Gsm => self.channel(Rat::Gsm, version, value),
            ReportKind::LteSweep => self.dwells(Rat::Lte, version, value),
            ReportKind::NrSweep => self.dwells(Rat::Nr, version, value),
            ReportKind::Combined => {
                let mut present = false;
                for (field, kind, rat) in [
                    ("lte", ReportKind::LteSweep, Rat::Lte),
                    ("nr", ReportKind::NrSweep, Rat::Nr),
                ] {
                    if let Some(lane) = value.get(field) {
                        let nested = Header::read(lane)?;
                        ensure!(
                            nested.operation == kind,
                            "unexpected {field} lane operation"
                        );
                        self.dwells(rat, nested.schema_version, lane)?;
                        present = true;
                    }
                }
                ensure!(present, "combined replay contains no cellular report");
                Ok(())
            }
        }
    }
}
#[derive(Clone, Default)]
struct ChannelContext {
    channel_frequency_hz: Option<u64>,
    ss_ref_hz: Option<u64>,
    subcarrier_spacing_hz: Option<u32>,
    frequency_contexts: Vec<Value>,
}
