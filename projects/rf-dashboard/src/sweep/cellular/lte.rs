//! Project each carrier's decoded cell into one archival record.
use super::{Details, Dwell, Findings, Outcome, Radio, ScanPlan, strongest};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Deserialize)]
pub(in crate::sweep) struct Lte {
    operation: String,
    schema_version: u32,
    lower_hz: u64,
    upper_hz: u64,
    pub(super) replayed_iq_samples: u64,
    pub(super) cell_reports: u64,
    pub(super) pbch_cell_reports: u64,
    dwells: Vec<Dwell<LteDwell>>,
}

#[derive(Deserialize)]
struct LteDwell {
    carriers: Vec<Carrier>,
}

#[derive(Deserialize)]
struct Carrier {
    channel_frequency_hz: u64,
    #[serde(default)]
    frequency_contexts: Vec<Value>,
    #[serde(default)]
    pss_candidates: usize,
    #[serde(default)]
    omitted_pss_candidates: usize,
    #[serde(default)]
    sss_matches: usize,
    cells: Vec<LteCell>,
}

#[derive(Deserialize, Serialize)]
struct LteCell {
    physical_cell_id: u16,
    #[serde(default)]
    duplex: Value,
    #[serde(default)]
    cyclic_prefix: Value,
    longest_sync_run: u64,
    #[serde(default)]
    measurements: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    differential_fingerprint: Option<Value>,
    observations: Vec<Value>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    tdd_activity: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    alternate_sync_run: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    activity_coverage: Value,
    pbch: LtePbch,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    sib1: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    system_information: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    paging: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    rar: Vec<Value>,
}

#[derive(Deserialize, Serialize)]
struct LtePbch {
    confirmations: Vec<Value>,
    #[serde(flatten)]
    checks: Map<String, Value>,
}

impl Lte {
    pub(super) fn collect(self, plan: &ScanPlan, out: &mut Findings<'_, '_>) -> Result<()> {
        ensure!(
            self.schema_version == 1 && self.operation == "identify_lte_in_saved_sweeps",
            "unrecognized LTE sweep receipt"
        );
        let (lower_hz, upper_hz) = plan.lte_range();
        ensure!(
            self.lower_hz == lower_hz && self.upper_hz == upper_hz,
            "unexpected LTE carrier range"
        );
        for dwell in self.dwells {
            let Outcome::Replayed { replay } = dwell.outcome else {
                continue;
            };
            for carrier in replay.carriers {
                ensure!(
                    (lower_hz..=upper_hz).contains(&carrier.channel_frequency_hz)
                        && carrier.channel_frequency_hz.is_multiple_of(100_000),
                    "LTE carrier differs from selection"
                );
                let frequency_contexts = carrier.frequency_contexts;
                let channel_frequency_hz = carrier.channel_frequency_hz;
                let search_counts = (
                    carrier.pss_candidates,
                    carrier.omitted_pss_candidates,
                    carrier.sss_matches,
                );
                for cell in carrier.cells {
                    let pci = cell.physical_cell_id;
                    ensure!(
                        pci < 504
                            && cell.longest_sync_run >= 3
                            && cell.longest_sync_run == cell.observations.len() as u64,
                        "invalid LTE synchronization finding"
                    );
                    let duplex_label = match cell.duplex.as_str() {
                        Some("tdd") => "TDD",
                        _ => "FDD",
                    };
                    let mut summary = format!(
                        "{duplex_label} downlink · {} consecutive synchronization matches",
                        cell.longest_sync_run
                    );
                    if cell.cyclic_prefix.as_str() == Some("extended") {
                        summary.push_str(" · extended cyclic prefix");
                    }
                    if let Some(offset) =
                        cell.alternate_sync_run["timing_offset_channel_samples"].as_i64()
                    {
                        summary.push_str(&format!(
                            " · alternate sync comb {offset:+} channel samples"
                        ));
                    }
                    let has_broadcast = !cell.pbch.confirmations.is_empty();
                    if let Some(first) = cell.pbch.confirmations.first() {
                        let mib = first.pointer("/checks/0/mib");
                        let blocks = mib.and_then(|v| v["downlink_resource_blocks"].as_u64());
                        let sfn = mib.and_then(|v| v["system_frame_number"].as_u64());
                        let (Some(blocks), Some(sfn), Some(mib)) = (blocks, sfn, mib) else {
                            anyhow::bail!("missing confirmed LTE MIB fields");
                        };
                        summary.push_str(&format!(
                            " · MIB {blocks} resource blocks{} · system frame {sfn}",
                            lte_bandwidth_label(blocks)
                        ));
                        if let Some(ports) = first["antenna_ports"].as_u64() {
                            summary.push_str(&format!(" · {ports} antenna port(s)"));
                        }
                        if let (Some(duration), Some(resource)) = (
                            mib.pointer("/phich/duration").and_then(Value::as_str),
                            mib.pointer("/phich/resource").and_then(Value::as_str),
                        ) {
                            summary.push_str(&format!(" · PHICH {duration}/{resource}"));
                        }
                        if mib["sib1_br_scheduled"].as_bool() == Some(true) {
                            summary.push_str(" · SIB1-BR scheduled");
                        }
                        if let Some(pss) = strongest(&cell.observations, "pss_score") {
                            summary.push_str(&format!(" · strongest PSS {pss:.2}"));
                        }
                        if let Some(sss) = strongest(&cell.observations, "sss_score") {
                            summary.push_str(&format!("/SSS {sss:.2}"));
                        }
                        out.broadcasts += 1;
                    }
                    let kind = Details {
                        sib1: cell.sib1.get("sib1"),
                        system_information: &cell.system_information,
                        paging: &cell.paging,
                        rar: &cell.rar,
                    }
                    .append(Radio::Lte, has_broadcast, &mut summary)?;
                    let mut record = serde_json::to_value(cell)?;
                    record["channel_frequency_hz"] = serde_json::to_value(channel_frequency_hz)?;
                    record["frequency_contexts"] = serde_json::to_value(&frequency_contexts)?;
                    record["pss_candidates"] = serde_json::to_value(search_counts.0)?;
                    record["omitted_pss_candidates"] = serde_json::to_value(search_counts.1)?;
                    record["sss_matches"] = serde_json::to_value(search_counts.2)?;
                    out.record(
                        kind,
                        &dwell.tune_directory,
                        pci,
                        channel_frequency_hz,
                        summary,
                        record,
                    )?;
                }
            }
        }
        Ok(())
    }
}

fn lte_bandwidth_label(resource_blocks: u64) -> &'static str {
    match resource_blocks {
        6 => " (1.4 MHz)",
        15 => " (3 MHz)",
        25 => " (5 MHz)",
        50 => " (10 MHz)",
        75 => " (15 MHz)",
        100 => " (20 MHz)",
        _ => "",
    }
}
