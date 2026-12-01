//! Project validated LE address roles, broadcast AD data and opaque link payloads.

use super::messages::{append, clipped, field, message, octets, remote_ids};
use crate::evidence::{Frame, TransmissionKind};
use serde_json::Value;

pub(super) fn project(row: &Value) -> Option<Frame> {
    let adv = match row["validation"].as_str()? {
        "advertising_crc_valid" => true,
        "connection_crc_valid" => false,
        _ => return None,
    };
    let kind = row["pdu_type"].as_str().unwrap_or("PDU");
    let details = &row["details"];
    let mut parts = vec![clipped(kind, 48)];
    let sender = match kind {
        "SCAN_REQ" => "scanner",
        "CONNECT_IND" => "initiator",
        _ if adv => "advertiser",
        _ => "",
    };
    let transmitter = field(&details[sender], "address");
    for (key, label) in [("advertiser", "Advertiser"), ("target", "Target")] {
        if key != sender {
            append(&mut parts, label, field(&details[key], "address"));
        }
    }
    append(
        &mut parts,
        "Address type",
        field(&details[sender], "address_type"),
    );
    append(
        &mut parts,
        "Requested link",
        field(details, "connection_access_address"),
    );
    if !adv {
        append(
            &mut parts,
            "Link access address",
            field(row, "access_address"),
        );
        if let Some(hex) = details["payload_hex"].as_str() {
            append(&mut parts, "Opaque link data", octets(hex, false));
        }
    } else if let Some(fields) = details["advertising_data"].as_array() {
        for ad in fields.iter().take(12) {
            advertising_field(&mut parts, ad);
        }
    }
    if adv && let Some(hex) = row["ble_dewhitened_hex"].as_str() {
        append(&mut parts, "Packet", octets(hex, false));
    }
    Some(Frame {
        kind: TransmissionKind::bluetooth(kind, details),
        transmitter,
        detail: None,
        message: message(&parts),
        frequency_hz: row["frequency_mhz"]
            .as_u64()
            .and_then(|mhz| mhz.checked_mul(1_000_000)),
    })
}

fn advertising_field(parts: &mut Vec<String>, ad: &Value) {
    remote_ids(parts, ad);
    if let Some(ruuvi) = ad["ruuvi_raw_v2"].as_object() {
        parts.push("Ruuvi RAWv2".into());
        for (key, value) in ruuvi.iter().take(12) {
            if let Some(value) = scalar(value) {
                parts.push(format!("{} {value}", clipped(key, 48).replace('_', " ")));
            }
        }
    }
    let home = &ad["bthome_v2"];
    if let Some(encoding) = field(home, "encoding") {
        parts.push(format!("BTHome {encoding}"));
        append(parts, "Embedded address", field(home, "embedded_address"));
        if let Some(objects) = home["objects"].as_array() {
            for object in objects.iter().take(12) {
                if let Some(kind) = field(object, "kind") {
                    let value = &object["value"];
                    append(
                        parts,
                        &kind.replace('_', " "),
                        scalar(value).or_else(|| field(value, "event")),
                    );
                }
            }
        }
    }
    if let Some(name) = field(ad, "name_utf8") {
        parts.push(format!("Name “{name}”"));
    } else if let Some(company) = ad["company_id"].as_u64() {
        parts.push(format!("Company 0x{company:04x}"));
        append(
            parts,
            "Manufacturer data",
            ad["manufacturer_data_hex"]
                .as_str()
                .and_then(|h| octets(h, false)),
        );
    } else if let Some(uuid) = field(ad, "service_uuid") {
        parts.push(format!("Service {uuid}"));
        append(
            parts,
            "Service data",
            ad["service_data_hex"]
                .as_str()
                .and_then(|h| octets(h, false)),
        );
    } else if let Some(list) = ad["service_uuids"].as_array() {
        for uuid in list.iter().take(8) {
            append(parts, "Service", uuid.as_str().map(|s| clipped(s, 48)));
        }
    } else if let Some(id) = ad["type_id"].as_u64() {
        let label = if id == 0x31 {
            "Encrypted AD".into()
        } else {
            format!("AD 0x{id:02x}")
        };
        append(
            parts,
            &label,
            ad["data_hex"].as_str().and_then(|h| octets(h, false)),
        );
    }
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::Bool(_) | Value::Number(_) => Some(value.to_string()),
        Value::String(text) => Some(clipped(text, 96)),
        _ => None,
    }
}
