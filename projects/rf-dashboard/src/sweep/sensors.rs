//! Display model-specific reporting fields and their protocol-local sensor IDs.

mod weather;

use anyhow::{Result, ensure};
use serde::Deserialize;

use super::{Frame, Observation};
use crate::evidence::kind::Named;

#[derive(Deserialize)]
#[serde(tag = "model", rename_all = "snake_case")]
pub(super) enum Tpms {
    PmvC210 {
        id: u32,
        status: u8,
        pressure_quarter_psi: i16,
        temperature_c: i16,
    },
    #[serde(rename = "pmv_107j")]
    Pmv107j {
        id: u32,
        status: u8,
        pressure_pa: i32,
        temperature_c: i16,
        battery_ok: bool,
        repeat_counter: u8,
        rapid_change: bool,
        failed: bool,
    },
}

impl Observation for Tpms {
    fn project(self, frequency_hz: u64) -> Result<Frame> {
        let (kind, id, message) = match self {
            Self::PmvC210 {
                id,
                status,
                pressure_quarter_psi,
                temperature_c,
            } => (
                Named::PmvC210,
                id,
                format!(
                    "PMV-C210 · {:.2} psi · {temperature_c} °C · status 0x{status:02x}",
                    f64::from(pressure_quarter_psi) / 4.0
                ),
            ),
            Self::Pmv107j {
                id,
                status,
                pressure_pa,
                temperature_c,
                battery_ok,
                repeat_counter,
                rapid_change,
                failed,
            } => (
                Named::Pmv107j,
                id,
                format!(
                    "PMV-107J · {:.2} kPa · {temperature_c} °C · battery {} · repeat {repeat_counter} · rapid pressure change {rapid_change} · failure {failed} · status 0x{status:02x}",
                    f64::from(pressure_pa) / 1000.0,
                    battery(battery_ok)
                ),
            ),
        };
        Ok(Frame {
            kind: kind.into(),
            frequency_hz: Some(frequency_hz),
            detail: None,
            transmitter: Some(format!("Sensor 0x{id:08x}")),
            message,
        })
    }
}

fn battery(ok: bool) -> &'static str {
    if ok { "OK" } else { "low" }
}

#[derive(Deserialize)]
pub(super) struct Ook {
    id: Option<u32>,
    valid_copies: u64,
    #[serde(flatten)]
    reading: Reading,
}

#[derive(Deserialize)]
#[serde(tag = "model", rename_all = "snake_case")]
enum Reading {
    AcuriteIris(weather::Iris),
    AcuriteTower(weather::Tower),
    AcuriteAtlas(weather::Atlas),
    #[serde(rename = "lacrosse_tx141th_bv2")]
    LaCrosse {
        channel: u8,
        temperature_deci_c: i16,
        humidity_percent: u8,
    },
    GoveeH5054 {
        event: String,
        event_code: u8,
        event_data: u8,
    },
    OregonThgr122n {
        channel: u8,
        battery_ok: bool,
        temperature_deci_c: i16,
        humidity_percent: u8,
    },
    OregonWgr800 {
        channel: u8,
        battery_ok: bool,
        wind_max_deci_m_s: u16,
        wind_avg_deci_m_s: u16,
        wind_direction_deci_degrees: u16,
    },
}

impl Reading {
    fn kind(&self) -> Named {
        match self {
            Self::AcuriteIris(_) => Named::AcuriteIris,
            Self::AcuriteTower(_) => Named::AcuriteTower,
            Self::AcuriteAtlas(_) => Named::AcuriteAtlas,
            Self::LaCrosse { .. } => Named::LaCrosse,
            Self::OregonThgr122n { .. } => Named::OregonThgr,
            Self::OregonWgr800 { .. } => Named::OregonWgr,
            Self::GoveeH5054 { event, .. } => match event.as_str() {
                "button_press" => Named::GoveeButton,
                "battery_report" => Named::GoveeBattery,
                "water_leak" => Named::GoveeLeak,
                "heartbeat" => Named::GoveeHeartbeat,
                _ => Named::GoveeOther,
            },
        }
    }
}

impl Observation for Ook {
    fn project(self, frequency_hz: u64) -> Result<Frame> {
        ensure!(
            self.valid_copies > 0,
            "OOK observation has zero validated copies"
        );
        let kind = self.reading.kind().into();
        let id_scope = match self.reading {
            Reading::LaCrosse { .. }
            | Reading::OregonThgr122n { .. }
            | Reading::OregonWgr800 { .. } => "Power-cycle session",
            _ => "Sensor",
        };
        let fields = match self.reading {
            Reading::AcuriteIris(reading) => reading.to_string(),
            Reading::AcuriteTower(reading) => reading.to_string(),
            Reading::AcuriteAtlas(reading) => reading.to_string(),
            Reading::LaCrosse {
                channel,
                temperature_deci_c,
                humidity_percent,
            } => format!(
                "La Crosse TX141TH-Bv2 · channel {channel} · {:.1} °C · {humidity_percent}% RH",
                f64::from(temperature_deci_c) / 10.0
            ),
            Reading::GoveeH5054 {
                event,
                event_code,
                event_data,
            } => {
                ensure!(event.len() <= 32, "invalid H5054 event name");
                format!(
                    "Govee H5054 · {} · event 0x{event_code:02x} · data 0x{event_data:02x}",
                    event.replace('_', " ")
                )
            }
            Reading::OregonThgr122n {
                channel,
                battery_ok,
                temperature_deci_c,
                humidity_percent,
            } => format!(
                "Oregon THGR122N · channel {channel} · {:.1} °C · {humidity_percent}% RH · battery {}",
                f64::from(temperature_deci_c) / 10.0,
                battery(battery_ok)
            ),
            Reading::OregonWgr800 {
                channel,
                battery_ok,
                wind_max_deci_m_s,
                wind_avg_deci_m_s,
                wind_direction_deci_degrees,
            } => format!(
                "Oregon WGR800 · channel {channel} · wind {:.1} m/s · gust {:.1} m/s · {:.1}° · battery {}",
                f64::from(wind_avg_deci_m_s) / 10.0,
                f64::from(wind_max_deci_m_s) / 10.0,
                f64::from(wind_direction_deci_degrees) / 10.0,
                battery(battery_ok)
            ),
        };
        Ok(Frame {
            kind,
            frequency_hz: Some(frequency_hz),
            detail: None,
            transmitter: self.id.map(|id| format!("{id_scope} 0x{id:x}")),
            message: format!("{fields} · {} checked copies", self.valid_copies),
        })
    }
}
