//! Integer readings carried by the AcuRite weather message layouts.

use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(in crate::ook) enum Weather {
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

impl Weather {
    pub(super) fn temperature(high: u8, low: u8, humidity: u8) -> Option<Self> {
        let raw = (i16::from(high & 0x0f) << 7) | i16::from(low & 0x7f);
        let humidity_percent = humidity & 0x7f;
        (raw <= 1980 && humidity_percent <= 100).then_some(Self::Temperature {
            temperature_deci_f: raw - 400,
            humidity_percent,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(in crate::ook) struct Lightning {
    pub(super) strike_count: u16,
    pub(super) distance_code: u8,
}
