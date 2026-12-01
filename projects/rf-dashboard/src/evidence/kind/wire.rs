//! Interpret bounded wire fields independently of display summaries and payload text.

use super::{Named, Repr, TransmissionKind};
use serde_json::Value;

impl TransmissionKind {
    pub(crate) fn wifi(mac: &Value) -> Self {
        match (mac["type"].as_u64(), mac["subtype"].as_u64()) {
            (Some(ty @ 0..=3), Some(sub @ 0..=15)) => Self(Repr::Wifi(ty as u8, sub as u8)),
            _ => Named::WifiUnknown.into(),
        }
    }

    pub(crate) fn bluetooth(pdu: &str, details: &Value) -> Self {
        match pdu {
            "ADV_IND" => Named::AdvInd,
            "ADV_DIRECT_IND" => Named::AdvDirect,
            "ADV_NONCONN_IND" => Named::AdvNonconn,
            "SCAN_REQ" => Named::ScanRequest,
            "SCAN_RSP" => Named::ScanResponse,
            "CONNECT_IND" => Named::Connect,
            "ADV_SCAN_IND" => Named::AdvScan,
            "ADV_EXT_IND_OR_AUX_ADVERTISING" => Named::AdvExtended,
            "LL_DATA_OPAQUE" => match details["llid"].as_u64() {
                Some(1) if details["payload_hex"].as_str() == Some("") => Named::LinkEmpty,
                Some(3) => Named::LinkControl,
                Some(1 | 2) => Named::LinkData,
                _ => Named::BleOther,
            },
            _ => Named::BleOther,
        }
        .into()
    }

    pub(crate) fn ieee(mac: &Value) -> Self {
        match mac["frame_type_code"].as_u64() {
            Some(0) => Named::IeeeBeacon,
            Some(1) => Named::IeeeData,
            Some(2) => Named::IeeeAck,
            Some(3) => Named::IeeeCommand,
            _ => Named::IeeeOther,
        }
        .into()
    }

    /// APRS Data Type Identifier, the first octet of the AX.25 information field.
    pub(crate) fn aprs(identifier: u8) -> Self {
        match identifier {
            b'!' | b'=' | b'/' | b'@' => Named::AprsPosition,
            0x27 | 0x60 | 0x1c | 0x1d => Named::AprsMicE,
            b':' => Named::AprsMessage,
            b'>' => Named::AprsStatus,
            b'T' => Named::AprsTelemetry,
            b'_' | b'#' | b'*' => Named::AprsWeather,
            b';' => Named::AprsObject,
            b')' => Named::AprsItem,
            b'?' => Named::AprsQuery,
            b'}' => Named::AprsThirdParty,
            _ => Named::AprsOther,
        }
        .into()
    }

    pub(crate) fn ais(message_type: u8) -> Self {
        if (1..=28).contains(&message_type) {
            Self(Repr::Ais(message_type))
        } else {
            Named::AisOther.into()
        }
    }

    pub(crate) fn adsb(type_code: Option<u8>) -> Self {
        match type_code {
            Some(tc @ 0..=31) => Self(Repr::Adsb(tc)),
            _ => Named::AdsbOther.into(),
        }
    }
}

pub(super) fn wifi_label(ty: u8, sub: u8) -> String {
    let name = match (ty, sub) {
        (0, 0) => "Association request",
        (0, 1) => "Association response",
        (0, 2) => "Reassociation request",
        (0, 3) => "Reassociation response",
        (0, 4) => "Probe request",
        (0, 5) => "Probe response",
        (0, 8) => "Beacon",
        (0, 9) => "ATIM",
        (0, 10) => "Disassociation",
        (0, 11) => "Authentication",
        (0, 12) => "Deauthentication",
        (0, 13) => "Action",
        (0, 14) => "Action No Ack",
        (1, 7) => "Control wrapper",
        (1, 8) => "Block ACK request",
        (1, 9) => "Block ACK",
        (1, 10) => "PS-Poll",
        (1, 11) => "RTS",
        (1, 12) => "CTS",
        (1, 13) => "ACK",
        (1, 14) => "CF-End",
        (1, 15) => "CF-End + CF-Ack",
        (2, 0) => "Data",
        (2, 4) => "Null data",
        (2, 8) => "QoS data",
        (2, 12) => "QoS null",
        _ => {
            let group = match ty {
                0 => "Management",
                1 => "Control",
                2 => "Data",
                _ => "Extension",
            };
            return format!("Wi-Fi · {group} subtype {sub}");
        }
    };
    format!("Wi-Fi · {name}")
}

pub(super) fn ais_name(ty: u8) -> &'static str {
    match ty {
        1..=3 => "Class A position",
        4 => "Base station report",
        5 => "Static and voyage data",
        6 => "Addressed binary message",
        7 => "Binary acknowledgment",
        8 => "Broadcast binary message",
        9 => "SAR aircraft position",
        10 => "UTC and date inquiry",
        11 => "UTC and date response",
        12 => "Addressed safety message",
        13 => "Safety acknowledgment",
        14 => "Safety broadcast",
        15 => "Interrogation",
        16 => "Assigned mode command",
        17 => "GNSS corrections",
        18 => "Class B position",
        19 => "Extended Class B position",
        20 => "Data link management",
        21 => "Aid to navigation",
        22 => "Channel management",
        23 => "Group assignment",
        24 => "Static data",
        25 => "Single-slot binary message",
        26 => "Multi-slot binary message",
        27 => "Long-range position",
        _ => "Message",
    }
}

pub(super) fn adsb_name(tc: u8) -> &'static str {
    match tc {
        1..=4 => "Aircraft identification",
        5..=8 => "Surface position",
        9..=18 => "Airborne position (barometric)",
        19 => "Airborne velocity",
        20..=22 => "Airborne position (GNSS)",
        28 => "Aircraft status",
        29 => "Target state and status",
        31 => "Operational status",
        _ => "Extended squitter",
    }
}
