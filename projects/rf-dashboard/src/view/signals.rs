//! Browser labels and submitted field names for individual receive lanes.

use std::ops::Range;

use super::format_frequency;
use crate::evidence::Counts;
use crate::scan::ScanPlan;

pub(crate) struct Signal {
    pub name: &'static str,
    pub field: &'static str,
    pub frequency: String,
    pub sweep_band: Option<Range<u64>>,
    pub selected: bool,
}

impl Signal {
    pub(super) fn session_count(&self, counts: &Counts) -> u64 {
        counts.validated.get(self.name).copied().unwrap_or(0)
    }
}

pub(crate) fn options(plan: ScanPlan) -> [Signal; 11] {
    let window = u64::from(plan.center_mhz) * 1_000_000;
    // Match rf-observatory's signal-profile channel filters. The dashboard's
    // OOK selection includes the wider Oregon Scientific passband.
    let mut signals = [
        ("Wi-Fi", "wifi", window, plan.wifi, None),
        ("Bluetooth LE", "ble", window, plan.ble, None),
        ("IEEE 802.15.4", "ieee802154", window, plan.ieee802154, None),
        ("APRS", "aprs", plan.aprs_hz, plan.aprs, Some(12_000)),
        ("AIS", "ais", plan.ais_hz, plan.ais, Some(12_000)),
        ("TPMS", "tpms", plan.tpms_hz, plan.tpms, Some(90_000)),
        ("OOK sensors", "ook", plan.ook_hz, plan.ook, Some(220_000)),
        (
            "LoRa packets",
            "lora",
            plan.lora_hz,
            plan.lora,
            Some(u64::from(plan.lora_bandwidth_hz) / 2),
        ),
        ("ADS-B", "adsb", 1_090_000_000, plan.adsb, Some(1_300_000)),
        ("LTE", "lte", plan.lte_hz, plan.lte, Some(1_000_000)),
        ("5G NR", "nr", plan.nr_hz, plan.nr, None),
    ]
    .map(|(name, field, center, selected, half_width)| Signal {
        name,
        field,
        sweep_band: half_width
            .map(|width| center.saturating_sub(width)..center.saturating_add(width)),
        frequency: format_frequency(center),
        selected,
    });
    if plan.lte_raster
        && let Some(lte) = signals.iter_mut().find(|lane| lane.field == "lte")
    {
        lte.frequency = format!(
            "{}–{}",
            format_frequency(plan.lte_lower_hz),
            format_frequency(plan.lte_upper_hz)
        );
        lte.sweep_band = Some(
            plan.lte_lower_hz.saturating_sub(1_000_000)
                ..plan.lte_upper_hz.saturating_add(1_000_000),
        );
    }
    // The NR SS/PBCH block extends one more subcarrier below SS_REF than above.
    if let Some(nr) = signals.iter_mut().find(|lane| lane.field == "nr") {
        if plan.nr_raster {
            nr.frequency = format!(
                "{}–{}",
                format_frequency(plan.nr_lower_hz),
                format_frequency(plan.nr_upper_hz)
            );
            nr.sweep_band = Some(plan.nr_lower_hz..plan.nr_upper_hz);
        } else {
            let spacing = u64::from(plan.nr_scs_khz) * 1000;
            nr.sweep_band = Some(
                plan.nr_hz.saturating_sub(121 * spacing)..plan.nr_hz.saturating_add(120 * spacing),
            );
        }
    }
    signals
}
