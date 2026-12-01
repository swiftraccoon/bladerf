//! Project validated 802.11 MAC roles and readable information elements.

use super::messages::{append, field, message, number, octets, remote_ids};
use crate::evidence::{Frame, TransmissionKind};
use serde_json::Value;

pub(super) fn project(row: &Value, frequency_hz: u64) -> Option<Frame> {
    if row["validation"] != "fcs_valid" {
        return None;
    }
    let mac = &row["frame"];
    let mut parts = vec![
        field(mac, "name")
            .unwrap_or_else(|| "Unparsed MAC frame".into())
            .replace('_', " "),
    ];
    // A long control frame need not carry a TA. In particular address 2
    // in a non-DMG CF-End is the BSSID, even for a non-AP sender.
    let transmitter = match (mac["type"].as_u64(), mac["subtype"].as_u64()) {
        (Some(0 | 2), _) | (Some(1), Some(2..=5 | 8..=11 | 15)) => field(mac, "transmitter"),
        _ => None,
    };
    append(&mut parts, "RX", field(mac, "receiver"));
    for (role, key) in [
        ("Source", "source"),
        ("Destination", "destination"),
        ("BSSID", "bssid"),
    ] {
        if let Some(address) = field(mac, key)
            && (key == "bssid"
                || (Some(&address) != transmitter.as_ref()
                    && mac["receiver"].as_str() != Some(&address)))
        {
            parts.push(format!("{role} {address}"));
        }
    }
    if let Some(elements) = mac["information_elements"].as_array()
        && let Some(ssid) = elements.iter().find(|item| item["id"] == 0)
    {
        let display = if ssid["ssid_hidden_or_empty"] == true {
            Some("(hidden)".to_owned())
        } else {
            field(ssid, "ssid_utf8").or_else(|| octets(ssid["data_hex"].as_str()?, false))
        };
        append(&mut parts, "SSID", display);
    }
    if let Some(elements) = mac["information_elements"].as_array() {
        for element in elements {
            remote_ids(&mut parts, element);
        }
    }
    append(&mut parts, "Seq", number(mac, "sequence_number"));
    append(
        &mut parts,
        "EtherType",
        field(&mac["llc_snap"], "ethertype"),
    );
    append(&mut parts, "Reason", number(mac, "reason_code"));
    append(&mut parts, "Status", number(mac, "status_code"));
    if mac["protected"] == true {
        parts.push("Protected payload".into());
    }
    let hex = mac["payload_hex"].as_str();
    if let Some(hex) = hex {
        let printable = mac["type"] == 2 && mac["protected"] == false;
        append(&mut parts, "Body", octets(hex, printable));
    } else if let Some(bytes) = row["packet_hex"]
        .as_str()
        .and_then(|h| h.strip_prefix("000009000200000010"))
    {
        append(&mut parts, "MPDU", octets(bytes, false));
    }
    Some(Frame {
        kind: TransmissionKind::wifi(mac),
        transmitter,
        detail: None,
        message: message(&parts),
        frequency_hz: Some(frequency_hz),
    })
}
