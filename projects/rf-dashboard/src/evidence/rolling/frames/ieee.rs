//! Project validated IEEE 802.15.4 addressing and PSDUs.

use super::messages::{append, field, message, number, octets};
use crate::evidence::{Frame, TransmissionKind};
use serde_json::Value;

fn ieee_address(value: &Value) -> Option<String> {
    match value["mode"].as_str()? {
        "short" => Some(format!("0x{:04x}", value["value"].as_u64()?)),
        "extended" => field(value, "value"),
        _ => None,
    }
}

pub(super) fn project(row: &Value, channel: u8) -> Option<Frame> {
    if row["fcs_status"] != "valid" {
        return None;
    }
    let mac = &row["mac"];
    let addr = &mac["addressing"];
    let transmitter = ieee_address(&addr["source_address"]);
    let mut parts = vec![field(mac, "frame_type").unwrap_or_else(|| "Unparsed frame".into())];
    append(
        &mut parts,
        "Destination",
        ieee_address(&addr["destination_address"]),
    );
    for (key, label) in [
        ("source_pan_id", "Source PAN"),
        ("destination_pan_id", "Destination PAN"),
    ] {
        if let Some(id) = addr[key].as_u64() {
            parts.push(format!("{label} 0x{id:04x}"));
        }
    }
    append(&mut parts, "Seq", number(mac, "sequence_number"));
    if mac["security_enabled"] == true {
        parts.push("MAC security enabled".into());
    }
    if let Some(hex) = row["validated_psdu_hex"].as_str() {
        let payload = row["data_payload_offset"]
            .as_u64()
            .and_then(|offset| usize::try_from(offset).ok()?.checked_mul(2))
            .and_then(|start| hex.get(start..hex.len().checked_sub(4)?));
        if let Some(payload) = payload
            && mac["security_enabled"] == false
        {
            append(&mut parts, "Data", octets(payload, true));
        } else {
            append(&mut parts, "PSDU", octets(hex, false));
        }
    }
    Some(Frame {
        kind: TransmissionKind::ieee(mac),
        transmitter,
        detail: None,
        message: message(&parts),
        frequency_hz: Some(2_405_000_000 + (u64::from(channel) - 11) * 5_000_000),
    })
}
