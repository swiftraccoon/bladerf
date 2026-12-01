//! Render the measurement carried by each supported AcuRite message subtype.

use super::battery;
use serde::Deserialize;
use std::fmt;

#[derive(Deserialize)]
pub(super) struct Iris {
    channel: u8,
    battery_ok: bool,
    wind_rotations_per_four_seconds: u8,
    reading: Weather,
}

impl fmt::Display for Iris {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "AcuRite Iris · channel {} · {} · wind {} rotations/4 s · battery {}",
            self.channel,
            self.reading,
            self.wind_rotations_per_four_seconds,
            battery(self.battery_ok)
        )
    }
}

#[derive(Deserialize)]
pub(super) struct Tower {
    channel: u8,
    battery_ok: bool,
    temperature_deci_c: i16,
    humidity_percent: Option<u8>,
}

impl fmt::Display for Tower {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "AcuRite Tower · channel {} · {:.1} °C",
            self.channel,
            f64::from(self.temperature_deci_c) / 10.0
        )?;
        if let Some(humidity) = self.humidity_percent {
            write!(f, " · {humidity}% RH")?;
        }
        write!(f, " · battery {}", battery(self.battery_ok))
    }
}

#[derive(Deserialize)]
pub(super) struct Atlas {
    channel: u8,
    battery_ok: bool,
    wind_mph: u8,
    reading: Weather,
    lightning: Option<Lightning>,
}

#[derive(Deserialize)]
struct Lightning {
    strike_count: u16,
    distance_code: u8,
}

impl fmt::Display for Atlas {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "AcuRite Atlas · channel {} · {} · wind {} mph · battery {}",
            self.channel,
            self.reading,
            self.wind_mph,
            battery(self.battery_ok)
        )?;
        if let Some(lightning) = &self.lightning {
            write!(
                f,
                " · {} strikes · distance code {}",
                lightning.strike_count, lightning.distance_code
            )?;
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Weather {
    Temperature {
        temperature_deci_f: i16,
        humidity_percent: u8,
    },
    Rain {
        direction_code: u8,
        rain_hundredths_inch: u16,
    },
    DirectionAndRain {
        direction_degrees: u16,
        rain_hundredths_inch: u16,
    },
    Light {
        uv_index: u8,
        illuminance_lux: u32,
    },
}

impl fmt::Display for Weather {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Temperature {
                temperature_deci_f,
                humidity_percent,
            } => write!(
                f,
                "{:.1} °F · {humidity_percent}% RH",
                f64::from(temperature_deci_f) / 10.0
            ),
            Self::Rain {
                direction_code,
                rain_hundredths_inch,
            } => write!(
                f,
                "direction code {direction_code} · rain counter {:.2} in",
                f64::from(rain_hundredths_inch) / 100.0
            ),
            Self::DirectionAndRain {
                direction_degrees,
                rain_hundredths_inch,
            } => write!(
                f,
                "direction {direction_degrees}° · rain counter {:.2} in",
                f64::from(rain_hundredths_inch) / 100.0
            ),
            Self::Light {
                uv_index,
                illuminance_lux,
            } => write!(f, "UV index {uv_index} · {illuminance_lux} lx"),
        }
    }
}
