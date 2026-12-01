//! User-selected receive lanes and the tuning passed to the native monitors.

use std::fs::File;
use std::io;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Each mixed visit holds this many rolling segments before RX1 retunes.
pub(crate) const MIXED_SEGMENTS: u16 = 4;

/// First report number of a finite visit, independent of worker completion order.
pub(crate) fn first_report(plan: ScanPlan, visit: u64) -> Result<u64> {
    let previous = visit
        .checked_sub(1)
        .context("visit ordinal must be positive")?;
    if !plan.mixed() {
        return Ok(visit);
    }
    let rolling = u64::from(MIXED_SEGMENTS);
    (previous / 2)
        .checked_mul(rolling + 1)
        .and_then(|first| first.checked_add((previous % 2) * rolling + 1))
        .context("mixed visit report ordinal overflow")
}

/// One RX1 plan. Unchecked browser checkboxes are absent from the form.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(default = "ScanPlan::unchecked", deny_unknown_fields)]
pub(crate) struct ScanPlan {
    pub(crate) wifi: bool,
    pub(crate) ble: bool,
    pub(crate) ieee802154: bool,
    pub(crate) aprs: bool,
    pub(crate) ais: bool,
    pub(crate) tpms: bool,
    pub(crate) ook: bool,
    pub(crate) lora: bool,
    pub(crate) adsb: bool,
    pub(crate) lte: bool,
    pub(crate) nr: bool,
    pub(crate) lte_hz: u64,
    pub(crate) lte_raster: bool,
    pub(crate) lte_lower_hz: u64,
    pub(crate) lte_upper_hz: u64,
    pub(crate) nr_hz: u64,
    pub(crate) nr_scs_khz: u32,
    pub(crate) nr_raster: bool,
    pub(crate) nr_lower_hz: u64,
    pub(crate) nr_upper_hz: u64,
    pub(crate) nr_scs15: bool,
    pub(crate) nr_scs30: bool,
    pub(crate) center_mhz: u32,
    pub(crate) aprs_hz: u64,
    pub(crate) ais_hz: u64,
    pub(crate) tpms_hz: u64,
    pub(crate) ook_hz: u64,
    pub(crate) lora_hz: u64,
    pub(crate) lora_bandwidth_hz: u32,
    pub(crate) lora_sf: u8,
    pub(crate) lora_sync_word: u8,
    pub(crate) lora_dwell_ms: u64,
}

impl Default for ScanPlan {
    fn default() -> Self {
        Self {
            wifi: true,
            ble: true,
            ieee802154: true,
            nr_scs15: true,
            ..Self::unchecked()
        }
    }
}

impl ScanPlan {
    fn unchecked() -> Self {
        Self {
            wifi: false,
            ble: false,
            ieee802154: false,
            aprs: false,
            ais: false,
            tpms: false,
            ook: false,
            lora: false,
            adsb: false,
            lte: false,
            nr: false,
            lte_hz: 751_000_000,
            lte_raster: false,
            lte_lower_hz: 729_000_000,
            lte_upper_hz: 803_000_000,
            nr_hz: 631_350_000,
            nr_scs_khz: 15,
            nr_raster: false,
            nr_lower_hz: 617_000_000,
            nr_upper_hz: 652_000_000,
            nr_scs15: false,
            nr_scs30: false,
            center_mhz: 2437,
            aprs_hz: 144_390_000,
            ais_hz: 161_975_000,
            tpms_hz: 315_000_000,
            ook_hz: 433_920_000,
            lora_hz: 906_875_000,
            lora_bandwidth_hz: 250_000,
            lora_sf: 11,
            lora_sync_word: 43,
            lora_dwell_ms: 750,
        }
    }

    pub(crate) fn rolling(self) -> bool {
        self.wifi || self.ble || self.ieee802154
    }

    pub(crate) fn inline_sweep(self) -> bool {
        self.aprs || self.ais || self.tpms || self.ook || self.adsb || self.lte || self.nr
    }

    pub(crate) fn sweep(self) -> bool {
        self.lora || self.inline_sweep()
    }

    pub(crate) fn mixed(self) -> bool {
        self.rolling() && self.sweep()
    }

    /// Inclusive LTE carrier bounds selected for replay.
    pub(crate) fn lte_range(self) -> (u64, u64) {
        if self.lte_raster {
            (self.lte_lower_hz, self.lte_upper_hz)
        } else {
            (self.lte_hz, self.lte_hz)
        }
    }

    /// Selected NR synchronization spacings in kilohertz.
    pub(crate) fn nr_scs_values_khz(self) -> Vec<u32> {
        if self.nr_raster {
            let mut values = Vec::new();
            if self.nr_scs15 {
                values.push(15);
            }
            if self.nr_scs30 {
                values.push(30);
            }
            values
        } else {
            vec![self.nr_scs_khz]
        }
    }

    pub(crate) fn validate(self) -> Result<()> {
        ensure!(
            self.rolling() || self.sweep(),
            "Select at least one signal to monitor."
        );
        ensure!(
            !self.rolling() || (2400..=2480).contains(&self.center_mhz),
            "Choose a 2.4 GHz center from 2400 through 2480 MHz."
        );
        ensure!(
            !self.ieee802154 || (2433..=2437).contains(&self.center_mhz),
            "IEEE 802.15.4 needs a capture center from 2433 through 2437 MHz."
        );
        for (enabled, name, hz) in [
            (self.aprs, "APRS", self.aprs_hz),
            (self.ais, "AIS", self.ais_hz),
            (self.ook, "OOK sensors", self.ook_hz),
            (self.tpms, "TPMS", self.tpms_hz),
            (self.lora, "LoRa", self.lora_hz),
        ] {
            ensure!(
                !enabled || (70_000_000..=6_000_000_000).contains(&hz),
                "{name} frequency must be between 70 MHz and 6 GHz."
            );
        }
        if self.lte {
            let (lower_hz, upper_hz) = self.lte_range();
            ensure!(
                (70_000_000..=6_000_000_000).contains(&lower_hz)
                    && (70_000_000..=6_000_000_000).contains(&upper_hz)
                    && lower_hz <= upper_hz
                    && upper_hz - lower_hz <= 1_000_000_000
                    && lower_hz.is_multiple_of(100_000)
                    && upper_hz.is_multiple_of(100_000),
                "LTE needs an ascending 100 kHz-grid range within 70 MHz to 6 GHz and at most 1 GHz wide."
            );
        }
        if self.nr && self.nr_raster {
            ensure!(
                (70_000_000..6_000_000_000).contains(&self.nr_lower_hz)
                    && (70_000_001..=6_000_000_000).contains(&self.nr_upper_hz)
                    && self.nr_lower_hz < self.nr_upper_hz
                    && self.nr_upper_hz - self.nr_lower_hz <= 1_000_000_000
                    && (self.nr_scs15 || self.nr_scs30),
                "5G NR raster needs an ascending range within 70 MHz to 6 GHz, at most 1 GHz wide, and at least one spacing."
            );
        } else if self.nr {
            ensure!(
                (70_000_000..=6_000_000_000).contains(&self.nr_hz)
                    && [15, 30].contains(&self.nr_scs_khz),
                "5G NR needs a 70 MHz to 6 GHz SS reference and 15 or 30 kHz subcarrier spacing."
            );
        }
        ensure!(
            !self.lora || u32::try_from(self.lora_hz).is_ok(),
            "LoRa packet frequencies must fit the worker’s 32-bit hertz field."
        );
        ensure!(
            !self.lora
                || ([125_000, 250_000, 500_000].contains(&self.lora_bandwidth_hz)
                    && (7..=12).contains(&self.lora_sf)),
            "LoRa needs 125, 250 or 500 kHz bandwidth and a spreading factor from 7 through 12."
        );
        ensure!(
            !self.lora || (1..=3_000).contains(&self.lora_dwell_ms),
            "Choose a LoRa packet dwell between 1 and 3000 ms."
        );
        Ok(())
    }

    /// Publish the private capture profile before starting any sweep worker.
    pub(crate) fn write_profile(self, path: &Path) -> io::Result<()> {
        let mut profile = Map::from_iter([("schema_version".into(), json!(1))]);
        for (enabled, name, value) in [
            (self.aprs, "aprs_channel_hz", json!([self.aprs_hz])),
            (self.ais, "ais_channel_hz", json!([self.ais_hz])),
            (self.tpms, "tpms_channel_hz", json!(self.tpms_hz)),
            (self.ook, "ook_channel_hz", json!(self.ook_hz)),
            // The OOK display includes multi-copy Govee and Oregon bursts.
            (self.ook, "ook_govee_h5054", Value::Bool(true)),
            (self.ook, "ook_oregon_scientific", Value::Bool(true)),
            (self.adsb, "adsb", Value::Bool(true)),
            (self.lora, "lora_packet_dwell_ms", json!(self.lora_dwell_ms)),
            (
                self.lora && self.lora_sync_word == 43,
                "lora_meshtastic",
                Value::Bool(true),
            ),
            (
                self.lora && self.lora_sync_word == 52,
                "lorawan_join",
                Value::Bool(true),
            ),
            (
                self.lora,
                "lora_packet_profile",
                json!([format!(
                    "{}:{}:{}:{}",
                    self.lora_hz, self.lora_bandwidth_hz, self.lora_sf, self.lora_sync_word
                )]),
            ),
        ] {
            if enabled {
                profile.insert(name.to_owned(), value);
            }
        }
        if self.lte {
            let (lower_hz, upper_hz) = self.lte_range();
            profile.insert(
                "lte_range_hz".into(),
                json!(format!("{lower_hz}:{upper_hz}")),
            );
            profile.insert("lte_full_bandwidth".into(), Value::Bool(true));
            profile.insert("lte_pbch".into(), Value::Bool(true));
            profile.insert("lte_sib1".into(), Value::Bool(true));
            profile.insert("lte_paging".into(), Value::Bool(true));
            profile.insert("lte_system_information".into(), Value::Bool(true));
        }
        if self.nr {
            if self.nr_raster {
                profile.insert(
                    "nr_raster_hz".into(),
                    json!(format!("{}:{}", self.nr_lower_hz, self.nr_upper_hz)),
                );
                profile.insert("nr_scs_khz".into(), json!(self.nr_scs_values_khz()));
            } else {
                profile.insert(
                    "nr_profile".into(),
                    json!([format!("{}:{}", self.nr_hz, self.nr_scs_khz)]),
                );
            }
            profile.insert("nr_pbch".into(), Value::Bool(true));
            profile.insert("nr_sib1".into(), Value::Bool(true));
            profile.insert("nr_paging".into(), Value::Bool(true));
            profile.insert("nr_system_information".into(), Value::Bool(true));
        }
        let file = File::create_new(path)?;
        serde_json::to_writer(&file, &profile)?;
        file.sync_all()
    }

    /// Run native admission with the same planner and budgets used after capture.
    /// A rejected replacement can be returned while the current RX1 session runs.
    pub(crate) fn preflight(self, workspace: &Path) -> io::Result<()> {
        if !self.sweep() {
            return Ok(());
        }
        let temporary = tempfile::tempdir()?;
        let profile = temporary.path().join("profile.json");
        self.write_profile(&profile)?;
        let result = sweep_command(workspace, &profile, &temporary.path().join("sweep"))
            .arg("--plan-only")
            .current_dir(workspace)
            .stdout(std::process::Stdio::null())
            .output()?;
        if result.status.success() {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "Sweep plan rejected: {}",
                    String::from_utf8_lossy(&result.stderr).trim()
                ),
            ))
        }
    }

    pub(crate) fn rolling_command(self, workspace: &Path, output: &Path) -> Command {
        let mut command = Command::new(workspace.join("target/release/digital-monitor"));
        command
            .arg("watch-segments")
            .arg("--center-mhz")
            .arg(self.center_mhz.to_string());
        if self.sweep() {
            command.arg("--segments").arg(MIXED_SEGMENTS.to_string());
        } else {
            command.args(["--until-finished", "--await-evidence-ack"]);
        }
        command.args([
            "--spool-segments",
            "8",
            "--decode-limit",
            "0",
            "--survey-workers",
            "4",
            "--writer-queue-depth",
            "2",
        ]);
        command
            .arg("--keep-evidence-segments")
            .arg(MIXED_SEGMENTS.to_string());
        match (self.wifi, self.ble) {
            (true, true) => {
                command.arg("--decode-wifi-ble");
            }
            (true, false) => {
                command.arg("--decode-wifi-ble=wifi");
            }
            (false, true) => {
                command.arg("--decode-wifi-ble=ble");
            }
            (false, false) => {}
        }
        if self.ieee802154 {
            command.args(["--decode-ieee802154", "--ieee-executor-threads", "1"]);
            if self.center_mhz == 2437 {
                command.arg("--decode-ieee802154-edge");
            }
        }
        command.arg("--output").arg(output);
        command
    }
}

pub(crate) fn sweep_command(workspace: &Path, profile: &Path, output: &Path) -> Command {
    let release = workspace.join("target/release");
    let mut command = Command::new(release.join("rf-observatory"));
    command
        .args(["sweep", "--signal-profile"])
        .arg(profile)
        .args([
            "--replay",
            "--spectrum-output",
            "skip",
            "--antenna",
            "1",
            "--max-iq-bytes",
            "335544320",
            "--receiver",
        ])
        .arg(release.join("bladerf-lab"))
        .arg("--output")
        .arg(output);
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn selection_narrows_both_workers_and_frequency_settings() -> Result<()> {
        let plan: ScanPlan =
            serde_json::from_value(json!({"ble":true, "aprs":true, "aprs_hz":144800000}))?;
        assert!(plan.mixed());
        plan.validate()?;
        let root = tempfile::tempdir()?;
        let path = root.path().join("profile.json");
        plan.write_profile(&path)?;
        let profile: Value = serde_json::from_reader(File::open(path)?)?;
        assert_eq!(
            profile,
            json!({"schema_version":1, "aprs_channel_hz":[144800000]})
        );
        let command = plan.rolling_command(root.path(), root.path());
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect();
        assert!(args.contains(&"--decode-wifi-ble=ble"));
        assert!(!args.contains(&"--decode-ieee802154"));
        assert!(args.windows(2).any(|args| args == ["--segments", "4"]));
        Ok(())
    }

    #[test]
    fn ook_uses_the_dwell_for_all_supported_sensor_bursts() -> Result<()> {
        let plan: ScanPlan = serde_json::from_value(json!({"ook":true}))?;
        let root = tempfile::tempdir()?;
        let path = root.path().join("profile.json");
        plan.write_profile(&path)?;
        let profile: Value = serde_json::from_reader(File::open(path)?)?;
        assert_eq!(
            profile,
            json!({"schema_version":1, "ook_channel_hz":433920000,
            "ook_govee_h5054":true, "ook_oregon_scientific":true})
        );
        Ok(())
    }

    #[test]
    fn cellular_raster_selection_writes_range_profile() -> Result<()> {
        let plan: ScanPlan = serde_json::from_value(json!({
            "lte":true, "lte_raster":true,
            "lte_lower_hz":729_000_000, "lte_upper_hz":746_000_000,
            "nr":true, "nr_raster":true,
            "nr_lower_hz":617_000_000, "nr_upper_hz":652_000_000,
            "nr_scs15":true, "nr_scs30":true
        }))?;
        plan.validate()?;
        let root = tempfile::tempdir()?;
        let path = root.path().join("profile.json");
        plan.write_profile(&path)?;
        let profile: Value = serde_json::from_reader(File::open(path)?)?;
        assert_eq!(
            profile,
            json!({"schema_version":1,
                "lte_range_hz":"729000000:746000000", "lte_full_bandwidth":true, "lte_pbch":true, "lte_sib1":true, "lte_paging":true, "lte_system_information":true,
                "nr_raster_hz":"617000000:652000000", "nr_scs_khz":[15,30],
                "nr_pbch":true, "nr_sib1":true, "nr_paging":true, "nr_system_information":true})
        );
        Ok(())
    }

    #[test]
    fn unchecked_nr_spacing_stays_off_in_browser_forms() -> Result<()> {
        let thirty: ScanPlan =
            serde_json::from_value(json!({"nr":true,"nr_raster":true,"nr_scs30":true}))?;
        thirty.validate()?;
        assert_eq!(thirty.nr_scs_values_khz(), [30]);
        let neither: ScanPlan = serde_json::from_value(json!({"nr":true,"nr_raster":true}))?;
        assert!(neither.validate().is_err());
        Ok(())
    }

    #[test]
    fn invalid_selection_is_rejected_before_receiver_access() -> Result<()> {
        for request in [
            json!({}),
            json!({"lora":true, "lora_sf":15}),
            json!({"ieee802154":true,"center_mhz":2472}),
            json!({"aprs":true, "aprs_hz":20_000_000}),
            json!({"lte":true, "lte_raster":true, "lte_lower_hz":746_000_000, "lte_upper_hz":729_000_000}),
            json!({"nr":true, "nr_raster":true, "nr_scs15":false, "nr_scs30":false}),
        ] {
            assert!(
                serde_json::from_value::<ScanPlan>(request)?
                    .validate()
                    .is_err()
            );
        }
        Ok(())
    }
}
