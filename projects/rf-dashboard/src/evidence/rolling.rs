//! Schema projection for the digital monitor's private release receipts.

mod frames;

use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use super::{Counts, Segment, read_json};
use crate::scan::ScanPlan;

const RECEIPT_BYTES: u64 = 4096;

#[derive(Debug, Deserialize)]
struct Totals {
    validated_wifi_packets: Option<u64>,
    validated_bluetooth_packets: Option<u64>,
    validated_ieee802154_frames: Option<u64>,
}

impl Totals {
    fn into_counts(self) -> Counts {
        let mut counts = Counts::default();
        for (name, count) in [
            ("Wi-Fi", self.validated_wifi_packets),
            ("Bluetooth LE", self.validated_bluetooth_packets),
            ("IEEE 802.15.4", self.validated_ieee802154_frames),
        ] {
            if let Some(count) = count {
                counts.validated.insert(name.into(), count);
            }
        }
        counts
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct Release {
    schema_version: u32,
    operation: String,
    index: u64,
    pub(crate) start_sample: u64,
    pub(crate) first_sample_ns: Option<i64>,
    num_samples: u64,
    center_frequency_hz: u64,
    #[serde(flatten)]
    totals: Totals,
}

pub(crate) fn read_release(directory: &Path, ordinal: u64, plan: &ScanPlan) -> Result<Release> {
    let receipt = read_json::<Release>(&directory.join("release.json"), RECEIPT_BYTES)
        .context(
            "read a schema 2 rolling release receipt; rebuild digital-monitor with the dashboard",
        )?
        .context("missing durable rolling release")?;
    ensure!(
        receipt.schema_version == 2 && receipt.operation == "rolling_survey_iq_release_intent",
        "unsupported rolling release receipt"
    );
    ensure!(
        receipt.index.checked_add(1) == Some(ordinal)
            && receipt.num_samples > 0
            && receipt.index.checked_mul(receipt.num_samples) == Some(receipt.start_sample),
        "segment index or sample offset differs from its directory"
    );
    ensure!(
        receipt.center_frequency_hz == u64::from(plan.center_mhz) * 1_000_000,
        "rolling receipt capture center differs from the scan selection"
    );
    ensure!(
        receipt.totals.validated_wifi_packets.is_some() == plan.wifi
            && receipt.totals.validated_bluetooth_packets.is_some() == plan.ble
            && receipt.totals.validated_ieee802154_frames.is_some() == plan.ieee802154,
        "rolling receipt decoder coverage differs from the scan selection"
    );
    Ok(receipt)
}

impl Release {
    pub(crate) fn visit(
        self,
        directory: &Path,
        emit: &mut dyn FnMut(&super::Frame, serde_json::Value) -> Result<()>,
    ) -> Result<Segment> {
        Ok(Segment {
            // read_release verified that this index has a representable one-based ordinal.
            ordinal: self.index + 1,
            start_sample: Some(self.start_sample),
            center_hz: Some(self.center_frequency_hz),
            frames: frames::visit(directory, &self, emit)?,
            counts: self.totals.into_counts(),
        })
    }
}
