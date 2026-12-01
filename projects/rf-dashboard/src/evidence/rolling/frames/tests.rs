//! Synthetic decoder records exercise address roles, payload boundaries and ownership.

use std::fs;

use super::*;
use crate::evidence::FRAME_LIMIT;
use serde_json::json;

#[test]
fn wifi_keeps_mac_roles_and_does_not_decode_protected_payloads() {
    let mut row = json!({
        "validation":"fcs_valid",
        "frame":{"type":2,"subtype":0,"name":"data","protected":false,
            "transmitter":"02:00:00:00:00:01","receiver":"02:00:00:00:00:02",
            "source":"02:00:00:00:00:03","destination":"02:00:00:00:00:04",
            "payload_hex":"6c6162"}
    });
    let frame = wifi::project(&row, 2_437_000_000).unwrap();
    assert_eq!(frame.transmitter.as_deref(), Some("02:00:00:00:00:01"));
    assert!(frame.message.contains("RX 02:00:00:00:00:02"));
    assert!(frame.message.contains("Source 02:00:00:00:00:03"));
    assert!(frame.message.contains("Destination 02:00:00:00:00:04"));
    assert!(frame.message.contains("“lab”"));
    row["frame"]["protected"] = json!(true);
    let protected = wifi::project(&row, 2_437_000_000).unwrap();
    assert!(protected.message.contains("Protected payload"));
    assert!(!protected.message.contains("“lab”"));
    row["frame"]["type"] = json!(1);
    for subtype in [7, 12, 13, 14] {
        row["frame"]["subtype"] = json!(subtype);
        assert!(
            wifi::project(&row, 2_437_000_000)
                .unwrap()
                .transmitter
                .is_none()
        );
    }
    row["validation"] = json!("fcs_invalid");
    assert!(wifi::project(&row, 2_437_000_000).is_none());
}

#[test]
fn bluetooth_uses_sender_for_requests_and_labels_opaque_connections() {
    let mut row = json!({"validation":"advertising_crc_valid","pdu_type":"SCAN_REQ",
        "frequency_mhz":2402,"details":{"scanner":{"address":"02:00:00:00:00:01"},
        "advertiser":{"address":"02:00:00:00:00:02"}}});
    let scan = bluetooth::project(&row).unwrap();
    assert_eq!(scan.transmitter.as_deref(), Some("02:00:00:00:00:01"));
    assert!(scan.message.contains("Advertiser 02:00:00:00:00:02"));
    assert_eq!(scan.frequency_hz, Some(2_402_000_000));
    row["pdu_type"] = json!("ADV_IND");
    row["details"]["advertising_data"] = json!([{"name_utf8":"Lab device"}]);
    let advertisement = bluetooth::project(&row).unwrap();
    assert_eq!(
        advertisement.transmitter.as_deref(),
        Some("02:00:00:00:00:02")
    );
    assert!(advertisement.message.contains("Lab device"));
    row["pdu_type"] = json!("LL_DATA_OPAQUE");
    row["validation"] = json!("connection_crc_valid");
    row["details"] = json!({"payload_hex":"6c6162"});
    row["access_address"] = json!("0x12345678");
    let data = bluetooth::project(&row).unwrap();
    assert!(data.transmitter.is_none());
    assert!(data.message.contains("Link access address 0x12345678"));
    assert!(data.message.contains("Opaque link data 6c6162"));
    row["validation"] = json!("advertising_crc_invalid");
    assert!(bluetooth::project(&row).is_none());
}

#[test]
fn advertised_sensor_values_and_nested_identifiers_stay_with_their_sender() {
    let row = json!({
        "validation": "advertising_crc_valid", "pdu_type": "ADV_IND", "frequency_mhz": 2426,
        "details": {"advertiser":{"address":"02:00:00:00:00:01","address_type":"random_non_resolvable"},
            "advertising_data":[{"service_uuid":"fcd2","bthome_v2":{"encoding":"unencrypted",
                "embedded_address":"02:00:00:00:00:02",
                "objects":[{"kind":"temperature_millicelsius","value":-1234},{"kind":"door_open","value":true}]}},
                {"type_id":49,"data_hex":"deadbeef"}]}
    });
    let frame = bluetooth::project(&row).unwrap();
    assert_eq!(frame.transmitter.as_deref(), Some("02:00:00:00:00:01"));
    assert!(frame.message.contains("Embedded address 02:00:00:00:00:02"));
    assert!(frame.message.contains("temperature millicelsius -1234"));
    assert!(frame.message.contains("door open true"));
    assert!(frame.message.contains("Encrypted AD deadbeef"));
}

#[test]
fn ieee_payload_uses_sized_header_and_excludes_transmitted_fcs() {
    let mut row = json!({"fcs_status":"valid","validated_psdu_hex":"0000006c6162ffff",
        "data_payload_offset":3, "mac":{"frame_type_code":1,"frame_type":"data","security_enabled":false,
        "addressing":{"source_address":{"mode":"short","value":1},"destination_pan_id":65535}}});
    let frame = ieee::project(&row, 17).unwrap();
    assert_eq!(frame.transmitter.as_deref(), Some("0x0001"));
    assert_eq!(frame.frequency_hz, Some(2_435_000_000));
    assert!(frame.message.contains("Data “lab” [6c6162]"));
    assert!(frame.message.contains("Destination PAN 0xffff"));
    row["mac"]["security_enabled"] = json!(true);
    let secured = ieee::project(&row, 17).unwrap();
    assert!(secured.message.contains("MAC security enabled"));
    assert!(secured.message.contains("PSDU 0000006c6162ffff"));
    row["fcs_status"] = json!("invalid");
    assert!(ieee::project(&row, 17).is_none());
}

#[test]
fn samples_only_owned_valid_packets_and_interleaves_protocols() -> Result<()> {
    let root = tempfile::tempdir()?;
    let root = root.path();
    let wifi = root.join("direct/wifi/decoded");
    let ble = root.join("direct/bluetooth/decoded");
    fs::create_dir_all(&wifi)?;
    fs::create_dir_all(&ble)?;
    let coverage = json!({"decoded_start_sample":100,"owned_start_sample":120,"owned_end_sample_exclusive":140});
    fs::write(
        root.join("direct/direct.json"),
        json!({"coverage":coverage,"wifi_tuning":{"center_frequency_hz":2_437_000_000_u64}})
            .to_string(),
    )?;
    let packet = |fraction, validation| {
        json!({"timestamp_seconds":0,"timestamp_fraction":fraction * 1000,"timestamp_precision":"nanoseconds",
        "validation":validation, "frame":{"type":0,"subtype":8,"name":"beacon",
        "information_elements":[{"id":0,"ssid_utf8":"Lab network"}]}})
    };
    let mut records = Vec::new();
    for (fraction, status) in [(0, "fcs_valid"), (1, "fcs_invalid"), (2, "fcs_valid")] {
        records.push(packet(fraction, status).to_string());
    }
    records.extend(std::iter::repeat_n(
        packet(1, "fcs_valid").to_string(),
        FRAME_LIMIT,
    ));
    let mut data = packet(1, "fcs_valid");
    data["frame"] = json!({"type":2,"subtype":0,"name":"data","sequence_number":73});
    records.push(data.to_string());
    fs::write(wifi.join("packets.jsonl"), records.join("\n") + "\n")?;
    let ble_row = json!({"timestamp_seconds":0,"timestamp_fraction":1,"timestamp_precision":"microseconds","frequency_mhz":2426,"validation":"advertising_crc_valid","pdu_type":"ADV_IND"});
    fs::write(ble.join("packets.jsonl"), ble_row.to_string() + "\n")?;
    let receipt: Release = serde_json::from_value(
        json!({"schema_version":2,"operation":"rolling_survey_iq_release_intent","index":0,"start_sample":0,"num_samples":80,"center_frequency_hz":2_440_000_000_u64,"survey_candidates":{"components":0,"narrow_candidates":0},"validated_wifi_packets":33,"validated_bluetooth_packets":1}),
    )?;
    let mut archived = 0;
    let frames = visit(root, &receipt, &mut |_, _| {
        archived += 1;
        Ok(())
    })?;
    assert_eq!(archived, 34);
    assert_eq!(frames.len(), FRAME_LIMIT);
    assert_eq!(frames[0].frequency_hz, Some(2_437_000_000));
    assert!(frames[0].message.contains("SSID Lab network"));
    let last = frames.last().unwrap();
    assert_eq!(last.kind.protocol(), "Wi-Fi");
    assert_eq!(
        serde_json::from_str::<Value>(last.detail.as_deref().unwrap())?["frame"]["sequence_number"],
        73
    );
    assert_eq!(frames[1].kind.protocol(), "Bluetooth LE");
    for fraction in [0, 2] {
        let row = packet(fraction, "fcs_valid");
        assert_eq!(
            serde_json::from_value::<Ownership>(coverage.clone())?.owns(&row),
            Some(false)
        );
    }
    fs::remove_file(wifi.join("packets.jsonl"))?;
    assert!(visit(root, &receipt, &mut |_, _| Ok(())).is_err());
    std::os::unix::fs::symlink(ble.join("packets.jsonl"), wifi.join("packets.jsonl"))?;
    assert!(visit(root, &receipt, &mut |_, _| Ok(())).is_err());
    Ok(())
}

#[test]
fn crowded_preview_keeps_earliest_examples_of_each_type_in_decoder_order() -> Result<()> {
    let mut preview = Preview::default();
    for (kind, subtype) in [(0, 8), (2, 0)] {
        for sequence in 0..FRAME_LIMIT {
            let fields = json!({"validation":"fcs_valid", "frame":{
                "type":kind, "subtype":subtype, "sequence_number":sequence
            }});
            let frame = wifi::project(&fields, 2_437_000_000).unwrap();
            preview.observe(&frame, &fields);
        }
    }
    let frames = sample_lanes(vec![preview]);
    assert_eq!(frames.len(), FRAME_LIMIT);
    for (index, frame) in frames.iter().enumerate() {
        let fields: Value = serde_json::from_str(frame.detail.as_deref().unwrap())?;
        let half = FRAME_LIMIT / 2;
        assert_eq!(fields["frame"]["type"], if index < half { 0 } else { 2 });
        assert_eq!(fields["frame"]["sequence_number"], index % half);
    }
    Ok(())
}

#[test]
fn rejects_oversized_decoder_rows_before_publication() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut bytes = vec![b'x'; usize::try_from(RECORD_BYTES)? + 7];
    bytes.extend_from_slice(b"\n{\"validation\":\"fcs_valid\",\"frame\":{\"name\":\"ACK\"}}\n");
    fs::write(root.path().join("packets.jsonl"), bytes)?;
    let error = stream(File::open(root.path().join("packets.jsonl"))?, None, |_| {
        Ok(())
    })
    .unwrap_err();
    assert!(error.to_string().contains("per-packet bound"));
    Ok(())
}
