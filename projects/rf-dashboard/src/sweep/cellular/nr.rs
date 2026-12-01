//! Partition NR channel evidence by physical cell before display or archival.
use super::{Details, Dwell, Findings, Outcome, Radio, ScanPlan, strongest};
use anyhow::{Context, Result, ensure};
use bladerf_sweep::nr_gscn as gscn;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
pub(in crate::sweep) struct Nr {
    schema_version: u32,
    operation: String,
    pub(super) work: Work,
    profiles: Vec<Coverage>,
    pub(super) cell_reports: u64,
    pub(super) pbch_reports: u64,
    dwells: Vec<Dwell<NrDwell>>,
}

#[derive(Deserialize)]
pub(super) struct Work {
    pub(super) replayed_iq_samples: u64,
}

#[derive(Deserialize)]
struct Coverage {
    #[serde(default)]
    gscn: Option<u32>,
    profile: NrProfile,
}

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct NrProfile {
    ss_ref_hz: u64,
    subcarrier_spacing_hz: u32,
}

#[derive(Deserialize)]
struct NrDwell {
    channels: Vec<NrChannel>,
}

#[derive(Deserialize)]
struct NrChannel {
    profile: NrProfile,
    #[serde(default)]
    frequency_contexts: Vec<Value>,
    #[serde(default)]
    pss_candidates: usize,
    #[serde(default)]
    omitted_pss_candidates: usize,
    #[serde(default)]
    sss_matches: usize,
    cells: Vec<NrCell>,
    pbch: NrPbch,
}

#[derive(Deserialize, Serialize)]
struct NrCell {
    physical_cell_id: u16,
    matched_spacing_ms: u32,
    #[serde(default)]
    measurements: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    differential_fingerprint: Option<Value>,
    observations: Vec<Value>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum NrPbch {
    OutsideGuardedSideband,
    Checked {
        examined_observations: usize,
        omitted_observations: usize,
        #[serde(flatten)]
        data: NrBroadcasts,
    },
}

#[derive(Default, Deserialize, Serialize)]
struct NrBroadcasts {
    frames: Vec<Value>,
    #[serde(default)]
    ssb_measurements: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sib1: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    system_information: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    paging: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    rar: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    activity_exposure: Vec<Value>,
}

impl Nr {
    pub(super) fn collect(self, plan: &ScanPlan, out: &mut Findings<'_, '_>) -> Result<()> {
        ensure!(
            self.schema_version == 2 && self.operation == "identify_nr_in_saved_sweeps",
            "unrecognized NR sweep receipt"
        );
        let mut selected = BTreeSet::new();
        let mut reported_gscn = BTreeMap::new();
        if plan.nr_raster {
            let spacings: BTreeSet<_> = plan
                .nr_scs_values_khz()
                .into_iter()
                .map(|spacing| spacing * 1000)
                .collect();
            for coverage in &self.profiles {
                let profile = coverage.profile;
                let computed = gscn(profile.ss_ref_hz);
                ensure!(
                    (plan.nr_lower_hz..plan.nr_upper_hz).contains(&profile.ss_ref_hz)
                        && spacings.contains(&profile.subcarrier_spacing_hz)
                        && computed.is_some()
                        && coverage
                            .gscn
                            .is_none_or(|reported| Some(reported) == computed),
                    "unexpected NR raster profile"
                );
                ensure!(selected.insert(profile), "duplicate NR raster profile");
                reported_gscn.insert(profile, coverage.gscn.or(computed));
            }
        } else {
            let expected = NrProfile {
                ss_ref_hz: plan.nr_hz,
                subcarrier_spacing_hz: plan.nr_scs_khz * 1000,
            };
            ensure!(
                matches!(self.profiles.as_slice(), [coverage] if coverage.profile == expected),
                "unexpected NR synchronization profile"
            );
            if let [coverage] = self.profiles.as_slice() {
                let computed = gscn(expected.ss_ref_hz);
                ensure!(
                    coverage
                        .gscn
                        .is_none_or(|reported| Some(reported) == computed),
                    "NR profile GSCN differs from its SS reference"
                );
                selected.insert(expected);
                reported_gscn.insert(expected, coverage.gscn.or(computed));
            }
        }
        for dwell in self.dwells {
            let Outcome::Replayed { replay } = dwell.outcome else {
                continue;
            };
            for channel in replay.channels {
                ensure!(
                    selected.contains(&channel.profile),
                    "NR channel differs from selection"
                );
                let channel_gscn = reported_gscn.get(&channel.profile).copied().flatten();
                channel.collect(&dwell.tune_directory, channel_gscn, out)?;
            }
        }
        Ok(())
    }
}

type ChannelChecks = Option<(usize, usize)>;

impl NrPbch {
    fn partition(self) -> Result<(ChannelChecks, BTreeMap<u16, NrBroadcasts>)> {
        let Self::Checked {
            examined_observations,
            omitted_observations,
            data,
        } = self
        else {
            return Ok((None, BTreeMap::new()));
        };
        let mut cells = BTreeMap::new();
        for entry in &data.system_information {
            if let Some(occurrences) = entry["occurrences"].as_array() {
                ensure!(
                    occurrences
                        .iter()
                        .all(|row| row["physical_cell_id"] == entry["physical_cell_id"]),
                    "NR system information references a different cell"
                );
            }
        }
        partition_rows(&mut cells, data.frames, |v| &mut v.frames)?;
        partition_rows(&mut cells, data.sib1, |v| &mut v.sib1)?;
        partition_rows(&mut cells, data.system_information, |v| {
            &mut v.system_information
        })?;
        partition_rows(&mut cells, data.ssb_measurements, |v| {
            &mut v.ssb_measurements
        })?;
        partition_rows(&mut cells, data.paging, |v| &mut v.paging)?;
        partition_rows(&mut cells, data.rar, |v| &mut v.rar)?;
        partition_rows(&mut cells, data.activity_exposure, |v| {
            &mut v.activity_exposure
        })?;
        ensure!(
            cells.values().all(|data| data.sib1.len() <= 1),
            "duplicate NR SIB1 for one cell"
        );
        Ok((Some((examined_observations, omitted_observations)), cells))
    }
}

fn partition_rows(
    cells: &mut BTreeMap<u16, NrBroadcasts>,
    rows: Vec<Value>,
    select: fn(&mut NrBroadcasts) -> &mut Vec<Value>,
) -> Result<()> {
    for row in rows {
        let pci = row["physical_cell_id"]
            .as_u64()
            .filter(|&id| id < 1008)
            .context("invalid physical cell ID in NR broadcast")?;
        select(cells.entry(u16::try_from(pci)?).or_default()).push(row);
    }
    Ok(())
}

impl NrChannel {
    fn collect(
        self,
        tune: &str,
        channel_gscn: Option<u32>,
        out: &mut Findings<'_, '_>,
    ) -> Result<()> {
        let (header, mut by_cell) = self.pbch.partition()?;
        for cell in self.cells {
            let pci = cell.physical_cell_id;
            ensure!(
                pci < 1008
                    && matches!(cell.matched_spacing_ms, 5 | 10 | 20 | 40 | 80 | 160)
                    && cell.observations.len() >= 2,
                "invalid NR synchronization finding"
            );
            let data = by_cell.remove(&pci).unwrap_or_default();
            let mut summary = format!(
                "NR downlink · {} kHz spacing · synchronization every {} ms",
                self.profile.subcarrier_spacing_hz / 1000,
                cell.matched_spacing_ms
            );
            if let Some(frame) = data.frames.first() {
                let mib = frame
                    .pointer("/interpretations/0/mib")
                    .context("missing confirmed NR MIB fields")?;
                let sfn = mib["system_frame_number"]
                    .as_u64()
                    .context("missing confirmed NR MIB fields")?;
                summary.push_str(&format!(" · MIB system frame {sfn}"));
                if let Some(ssb_index) = mib["ssb_index"].as_u64() {
                    summary.push_str(&format!(" · SSB {ssb_index}"));
                }
                if let Some(common_hz) = mib["common_subcarrier_spacing_hz"].as_u64()
                    && common_hz.is_multiple_of(1000)
                {
                    summary.push_str(&format!(" · common {} kHz", common_hz / 1000));
                }
                if let Some(k_ssb) = mib["k_ssb"].as_u64() {
                    summary.push_str(&format!(" · kSSB {k_ssb}"));
                }
                if mib["sib1_associated"].as_bool() == Some(false) {
                    summary.push_str(" · no associated SIB1");
                }
                if mib["cell_barred"].as_bool() == Some(true) {
                    summary.push_str(" · cell barred");
                }
                if let Some(pss) = strongest(&cell.observations, "pss_score") {
                    summary.push_str(&format!(" · strongest PSS {pss:.2}"));
                }
                if let Some(sss) = strongest(&cell.observations, "sss_score") {
                    summary.push_str(&format!("/SSS {sss:.2}"));
                }
                if let Some(candidate) =
                    frame.pointer("/interpretations/0/sib1_search_candidates/0")
                {
                    let resource_blocks = candidate["resource_blocks"].as_u64().unwrap_or(0);
                    let symbols = candidate["symbols"].as_u64().unwrap_or(0);
                    let center_hz = candidate["center_hz"].as_f64().unwrap_or(0.0);
                    summary.push_str(&format!(
                        " · CORESET0 {resource_blocks} RB/{symbols} sym @ {:.3} MHz",
                        center_hz / 1_000_000.0
                    ));
                }
            }
            let kind = Details {
                sib1: data.sib1.first().map(|row| &row["sib1"]),
                system_information: &data.system_information,
                paging: &data.paging,
                rar: &data.rar,
            }
            .append(Radio::Nr, !data.frames.is_empty(), &mut summary)?;
            out.broadcasts += data.frames.len() as u64;
            let profile = self.profile;
            let mut record = serde_json::to_value(cell)?;
            record["profile"] = serde_json::to_value(profile)?;
            if let Some(gscn) = channel_gscn {
                record["gscn"] = serde_json::to_value(gscn)?;
            }
            record["frequency_contexts"] = serde_json::to_value(&self.frequency_contexts)?;
            record["pss_candidates"] = serde_json::to_value(self.pss_candidates)?;
            record["omitted_pss_candidates"] = serde_json::to_value(self.omitted_pss_candidates)?;
            record["sss_matches"] = serde_json::to_value(self.sss_matches)?;
            let pbch = match header {
                Some((examined_observations, omitted_observations)) => NrPbch::Checked {
                    examined_observations,
                    omitted_observations,
                    data,
                },
                None => NrPbch::OutsideGuardedSideband,
            };
            record["pbch"] = serde_json::to_value(pbch)?;
            out.record(kind, tune, pci, profile.ss_ref_hz, summary, record)?;
        }
        ensure!(
            by_cell.is_empty(),
            "NR broadcasts reference an unreported synchronized cell"
        );
        Ok(())
    }
}
