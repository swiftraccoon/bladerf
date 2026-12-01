//! Interpret the integrity-checked fields emitted by the packet and preamble decoders.

use std::fmt;

use anyhow::{Result, ensure};
use serde::Deserialize;

use super::{Frame, Observation};
use crate::evidence::TransmissionKind;

#[derive(Deserialize)]
struct Address {
    callsign: String,
    ssid: u8,
}

impl Address {
    fn validate(&self) -> Result<()> {
        ensure!(
            (1..=6).contains(&self.callsign.len())
                && self
                    .callsign
                    .bytes()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                && self.ssid <= 15,
            "invalid AX.25 address"
        );
        Ok(())
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.callsign)?;
        if self.ssid > 0 {
            write!(f, "-{}", self.ssid)?;
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Hop {
    #[serde(flatten)]
    address: Address,
    repeated: bool,
}

#[derive(Deserialize)]
pub(super) struct Aprs {
    source: Address,
    destination: Address,
    digipeaters: Vec<Hop>,
    information_hex: String,
    information_text: Option<String>,
}

fn wire_hex(hex: &str, maximum_bytes: usize) -> bool {
    !hex.is_empty()
        && hex.len().is_multiple_of(2)
        && hex.len() <= maximum_bytes * 2
        && hex.bytes().all(|c| c.is_ascii_hexdigit())
}

impl Observation for Aprs {
    fn project(self, frequency_hz: u64) -> Result<Frame> {
        self.source.validate()?;
        self.destination.validate()?;
        ensure!(
            self.digipeaters.len() <= 8 && wire_hex(&self.information_hex, 256),
            "invalid APRS data"
        );
        let mut path = self.destination.to_string();
        for hop in self.digipeaters {
            hop.address.validate()?;
            path.push(',');
            path.push_str(&hop.address.to_string());
            if hop.repeated {
                path.push('*');
            }
        }
        let kind = TransmissionKind::aprs(u8::from_str_radix(&self.information_hex[..2], 16)?);
        let data = if let Some(text) = self.information_text {
            ensure!(
                text.len() * 2 == self.information_hex.len()
                    && text
                        .bytes()
                        .all(|byte| byte.is_ascii_graphic() || byte == b' '),
                "invalid APRS text"
            );
            text
        } else {
            format!("hex {}", self.information_hex)
        };
        Ok(Frame {
            kind,
            frequency_hz: Some(frequency_hz),
            detail: None,
            transmitter: Some(format!("AX.25 {}", self.source)),
            message: format!("To {path} · {data}"),
        })
    }
}

#[derive(Deserialize)]
pub(super) struct Ais {
    mmsi: String,
    message_type: u8,
    repeat_indicator: u8,
    payload_hex: String,
    safety_text: Option<String>,
}

impl Observation for Ais {
    fn project(self, frequency_hz: u64) -> Result<Frame> {
        ensure!(
            self.mmsi.len() == 9
                && self.mmsi.bytes().all(|c| c.is_ascii_digit())
                && wire_hex(&self.payload_hex, 133),
            "invalid AIS identity or payload"
        );
        let mut message = format!(
            "Type {} · repeat {}",
            self.message_type, self.repeat_indicator
        );
        if let Some(text) = self.safety_text {
            ensure!(text.len() <= 161, "AIS safety text exceeds message length");
            message.push_str(" · ");
            message.push_str(&text);
        }
        message.push_str(" · hex ");
        message.push_str(&self.payload_hex);
        Ok(Frame {
            kind: TransmissionKind::ais(self.message_type),
            frequency_hz: Some(frequency_hz),
            detail: None,
            transmitter: Some(format!("MMSI {}", self.mmsi)),
            message,
        })
    }
}

#[derive(Deserialize)]
pub(super) struct Adsb {
    frame_hex: String,
    address_field: String,
    downlink_format: u8,
    control_field: Option<u8>,
    type_code: Option<u8>,
    callsign: Option<String>,
}

impl Observation for Adsb {
    fn project(self, frequency_hz: u64) -> Result<Frame> {
        ensure!(
            self.frame_hex.len() == 28
                && wire_hex(&self.frame_hex, 14)
                && self.address_field.len() == 6
                && self.frame_hex[2..8].eq_ignore_ascii_case(&self.address_field),
            "invalid ADS-B codeword or address"
        );
        let mut message = format!("DF{}", self.downlink_format);
        let transmitter = match (self.downlink_format, self.control_field) {
            (17, None) => Some(format!("ICAO {}", self.address_field)),
            (18, Some(control @ 0..=7)) => {
                message.push_str(&format!(
                    " CF{control} · reported address {}",
                    self.address_field
                ));
                // Rebroadcasts can name a different aircraft in the address field.
                None
            }
            _ => anyhow::bail!("invalid extended squitter format"),
        };
        if let Some(code) = self.type_code {
            message.push_str(&format!(" · type {code}"));
        }
        if let Some(callsign) = self.callsign {
            ensure!(callsign.len() <= 8, "invalid aircraft callsign");
            message.push_str(&format!(" · callsign {callsign}"));
        }
        message.push_str(&format!(" · hex {}", self.frame_hex));
        Ok(Frame {
            kind: TransmissionKind::adsb(self.type_code),
            frequency_hz: Some(frequency_hz),
            detail: None,
            transmitter,
            message,
        })
    }
}
