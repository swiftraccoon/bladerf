use super::*;
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[test]
fn catalog_keys_are_unique_round_trip_and_fit_one_preference_cookie() {
    let mut keys = BTreeSet::new();
    for kind in TransmissionKind::all() {
        let key = kind.key();
        assert!(key.len() <= 24);
        assert!(
            key.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        );
        assert!(keys.insert(key.clone()), "duplicate key {key}");
        assert_eq!(TransmissionKind::parse(&key), Some(kind));
        assert!(kind.label().starts_with(kind.protocol()));
    }
    assert!(keys.iter().map(|key| key.len() + 1).sum::<usize>() < 3600);
    for bad in [
        "",
        "wifi-1-013",
        "wifi-0-16",
        "ais-29",
        "adsb-32",
        "lte-MIB",
        "arbitrary",
    ] {
        assert!(TransmissionKind::parse(bad).is_none());
    }
}

#[test]
fn wifi_subtypes_use_wire_bits_even_if_the_display_name_disagrees() {
    let mac = json!({"type": 1, "subtype": 13, "name": "beacon"});
    let ack = TransmissionKind::wifi(&mac);
    assert_eq!(ack.key(), "wifi-1-13");
    assert_eq!(ack.label(), "Wi-Fi · ACK");
    let beacon = TransmissionKind::wifi(&json!({"type":0,"subtype":8}));
    assert_ne!(ack, beacon);
    assert_eq!(beacon.label(), "Wi-Fi · Beacon");
    assert_eq!(
        TransmissionKind::wifi(&json!({"name":"ACK"})).key(),
        "wifi-other"
    );
}

#[test]
fn discriminates_routine_traffic_from_other_messages_in_the_same_protocol() {
    let empty = json!({"llid":1,"payload_hex":""});
    let data = json!({"llid":1,"payload_hex":"00"});
    let control = json!({"llid":3,"payload_hex":"00"});
    for (pdu, fields, expected) in [
        ("LL_DATA_OPAQUE", &empty, "ble-link-empty"),
        ("LL_DATA_OPAQUE", &data, "ble-link-data"),
        ("LL_DATA_OPAQUE", &control, "ble-link-control"),
        ("SCAN_REQ", &Value::Null, "ble-scan-req"),
        ("SCAN_RSP", &Value::Null, "ble-scan-rsp"),
        ("unknown", &Value::Null, "ble-other"),
    ] {
        assert_eq!(TransmissionKind::bluetooth(pdu, fields).key(), expected);
    }
    assert_eq!(
        TransmissionKind::ieee(&json!({"frame_type_code":2,"frame_type":"data"})).key(),
        "ieee-ack"
    );
    assert_ne!(TransmissionKind::aprs(b'>'), TransmissionKind::aprs(b':'));
    assert_ne!(TransmissionKind::ais(18), TransmissionKind::ais(24));
    assert_ne!(
        TransmissionKind::adsb(Some(11)),
        TransmissionKind::adsb(Some(19))
    );
}
