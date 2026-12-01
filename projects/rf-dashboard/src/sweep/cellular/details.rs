//! Render only decoded broadcast contents, using the same evidence to classify the row.

use std::collections::BTreeSet;

use anyhow::{Context, Result};
use serde_json::Value;

use crate::evidence::kind::Named;

#[derive(Clone, Copy)]
pub(super) enum Radio {
    Lte,
    Nr,
}

pub(super) struct Details<'a> {
    pub(super) sib1: Option<&'a Value>,
    pub(super) system_information: &'a [Value],
    pub(super) paging: &'a [Value],
    pub(super) rar: &'a [Value],
}

impl Details<'_> {
    pub(super) fn append(&self, radio: Radio, mib: bool, summary: &mut String) -> Result<Named> {
        self.append_identity(radio, summary)?;
        let has_si = self.append_system_information(summary);
        self.append_paging(radio, summary)?;
        if !self.rar.is_empty() {
            summary.push_str(&format!(" · RAR {}", self.rar.len()));
        }
        let [sync, broadcast, si, paging, rar, mixed] = match radio {
            Radio::Lte => [
                Named::LteSync,
                Named::LteMib,
                Named::LteSi,
                Named::LtePaging,
                Named::LteRar,
                Named::LteMixed,
            ],
            Radio::Nr => [
                Named::NrSync,
                Named::NrMib,
                Named::NrSi,
                Named::NrPaging,
                Named::NrRar,
                Named::NrMixed,
            ],
        };
        Ok(
            match (has_si, !self.paging.is_empty(), !self.rar.is_empty()) {
                (false, false, false) => {
                    if mib {
                        broadcast
                    } else {
                        sync
                    }
                }
                (true, false, false) => si,
                (false, true, false) => paging,
                (false, false, true) => rar,
                _ => mixed,
            },
        )
    }

    fn append_identity(&self, radio: Radio, summary: &mut String) -> Result<()> {
        if let Some(sib1) = self.sib1 {
            let plmn = sib1
                .pointer("/plmns/0")
                .context("missing decoded SIB1 PLMN")?;
            let mcc = digits(&plmn["mcc"]).context("invalid SIB1 MCC")?;
            let mnc = digits(&plmn["mnc"]).context("invalid SIB1 MNC")?;
            let tac = sib1["tracking_area_code"]
                .as_u64()
                .map_or_else(|| "-".into(), |v| v.to_string());
            let cell = sib1["cell_identity"]
                .as_u64()
                .context("missing SIB1 cell identity")?;
            let identity = match radio {
                Radio::Lte => format!("ECI {cell:07x}"),
                Radio::Nr => format!("cell {cell:09x}"),
            };
            summary.push_str(&format!(" · SIB1 PLMN {mcc}-{mnc} TAC {tac} {identity}"));
        }
        Ok(())
    }

    fn append_system_information(&self, summary: &mut String) -> bool {
        let mut sibs = BTreeSet::new();
        let mut has_message = false;
        let mut cycle = self
            .sib1
            .and_then(|info| {
                info.pointer("/downlink_config_common/pcch_config/default_paging_cycle_frames")
            })
            .and_then(Value::as_u64);
        for message in self
            .system_information
            .iter()
            .filter_map(|entry| entry["occurrences"].as_array())
            .flatten()
            .filter_map(|occurrence| occurrence["system_information"].as_object())
        {
            has_message = true;
            for (name, value) in message {
                if let Some(id) = name
                    .strip_prefix("sib")
                    .and_then(|digits| digits.parse::<u8>().ok())
                {
                    sibs.insert(id);
                    if id == 2
                        && let Some(decoded) = value
                            .pointer("/pcch_config/default_paging_cycle_frames")
                            .and_then(Value::as_u64)
                    {
                        cycle = Some(decoded);
                    }
                }
            }
        }
        if !sibs.is_empty() {
            let names: Vec<_> = sibs.iter().map(|id| format!("SIB{id}")).collect();
            summary.push_str(&format!(" · SI {}", names.join("/")));
        }
        if let Some(cycle) = cycle {
            summary.push_str(&format!(" · PCCH {cycle}"));
        }
        self.sib1.is_some() || has_message
    }

    fn append_paging(&self, radio: Radio, summary: &mut String) -> Result<()> {
        if !self.paging.is_empty() {
            let fields = match radio {
                Radio::Lte => [("S-TMSI", "s_tmsi_records"), ("IMSI", "imsi_records")],
                Radio::Nr => [
                    ("5G-S-TMSI", "ng_5g_s_tmsi_records"),
                    ("I-RNTI", "full_i_rnti_records"),
                ],
            };
            summary.push_str(&format!(" · paging {}", self.paging.len()));
            for (label, field) in fields {
                let count = self
                    .paging
                    .iter()
                    .filter_map(|page| page["summary"][field].as_u64())
                    .try_fold(0u64, u64::checked_add)
                    .context("paging count overflow")?;
                summary.push_str(&format!(" · {label} {count}"));
            }
        }
        Ok(())
    }
}

fn digits(value: &Value) -> Option<String> {
    value
        .as_array()?
        .iter()
        .map(|value| char::from_digit(u32::try_from(value.as_u64()?).ok()?, 10))
        .collect()
}
