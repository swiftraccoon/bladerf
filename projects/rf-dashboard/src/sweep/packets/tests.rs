//! Reconstruct the native receipt chain without radio access.

use super::*;
use crate::archive::Archive;
use crate::engine::ActiveVisit;
use flate2::read::GzDecoder;
use serde_json::{Value, json};
use std::io::Read;

fn write(path: &Path, value: &Value) -> Result<String> {
    let bytes = serde_json::to_vec(value)?;
    fs::write(path, &bytes)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn fixture(output: &Path, sync: u8) -> Result<ScanPlan> {
    let plan = ScanPlan {
        lora: true,
        lora_sync_word: sync,
        ..ScanPlan::default()
    };
    let profile = json!({"channel_hz":plan.lora_hz,"bandwidth_hz":plan.lora_bandwidth_hz,"spreading_factor":plan.lora_sf,"sync_word":sync});
    let root = output.join("lora-packets");
    let attempt_dir = root.join("attempt-0001");
    let tune = output.join("tune-0001");
    fs::create_dir_all(&attempt_dir)?;
    fs::create_dir_all(&tune)?;
    let signature = "a".repeat(64);
    let capture = write(
        &output.join("sweep.json"),
        &json!({"schema_version":1,"operation":"targeted_rf_sweep","antenna":1,"signal_profile_sha256":signature,
        "tunes":[{"directory":"tune-0001","observed_center_hz":plan.lora_hz}]}),
    )?;
    let sidecar = write(
        &tune.join("wideband.sc16q11.json"),
        &json!({"num_samples":4_000_000,"frequency_hz":plan.lora_hz,"started_utc":"2020-01-01T00:00:00Z"}),
    )?;
    let (payload, crc) = if sync == 43 {
        ("78563412efcdab89d4c3b2a1ba3700ff0801", 28482)
    } else {
        ("00040302010403020105040302050403022d106a990e12", 2726)
    };
    let mut worker = json!({
        "schema_version":1,"operation":"decode_lora_cf32","source_sha256":signature,
        "source_sample_count":200_000,"sample_rate_hz":1_000_000,"validated_frames":1,"omitted_valid_frames":0,
        "records":[{"synchronization_sample":1747,"code_rate_index":1,"observed_sync_symbols":[u16::from(sync >> 4)*8,u16::from(sync & 15)*8],
        "payload_hex":payload,"payload_crc":crc}]
    });
    worker
        .as_object_mut()
        .unwrap()
        .extend(profile.as_object().unwrap().clone());
    let worker_sha = write(&attempt_dir.join("worker.json"), &worker)?;
    let mut decode = json!({"schema_version":1,"operation":"decode_lora_saved_iq","channel_frequency_hz":plan.lora_hz,
        "center_frequency_hz":plan.lora_hz,"bandwidth_hz":plan.lora_bandwidth_hz,"spreading_factor":plan.lora_sf,
        "sync_word":sync,"source_samples":4_000_000,"analyzed_samples":4_000_000,"start_sample":0,
        "channelized_iq_sha256":signature,"channelized_sample_count":200_000,"channelized_sample_rate_hz":1_000_000,
        "input_samples_per_channel_sample":20,"channel_delay_input_samples":12.5,"worker_receipt_sha256":worker_sha,"validated_frames":1,"omitted_valid_frames":0});
    let (name, record) = if sync == 43 {
        (
            "meshtastic",
            json!({"worker_record_index":0,"synchronization_sample":1747,"origin_node_id":0x89abcdefu32,"destination_node_id":0x12345678,"packet_id":0xa1b2c3d4u32}),
        )
    } else {
        (
            "lorawan_join",
            json!({"worker_record_index":0,"synchronization_sample":1747,"dev_eui":"0203040502030405","join_eui":"0102030401020304","dev_nonce":4141,"mic_hex":"6a990e12"}),
        )
    };
    decode[name] =
        json!({"checked_retained_frames":1,"incompatible_retained_frames":0,"records":[record]});
    let decode_sha = write(&attempt_dir.join("decode.json"), &decode)?;
    let mut attempt = json!({"directory":"attempt-0001","tune_directory":"tune-0001","source_sweep_sha256":capture,"source_sidecar_sha256":sidecar,
        "decode_receipt_sha256":decode_sha,"worker_receipt_sha256":worker_sha,"pass_index":1,"observed_center_hz":plan.lora_hz,
        "saved_samples":4_000_000,"selected_samples":4_000_000,"validated_frames":1,"omitted_valid_frames":0});
    attempt
        .as_object_mut()
        .unwrap()
        .extend(profile.as_object().unwrap().clone());
    let mut coverage = profile;
    coverage["replayed_dwells"] = json!(1);
    coverage["replayed_samples"] = json!(4_000_000);
    write(
        &root.join("decode-sweep.json"),
        &json!({"schema_version":1,"operation":"decode_lora_in_saved_sweeps",
        "capture_kind":"sweep","source_capture_sha256":capture,"signal_profile_sha256":signature,"sample_rate_hz":20_000_000,
        "pass_count":1,"dwell_count":1,"attempt_count":1,"validated_frames":1,"omitted_valid_frames":0,"profiles":[coverage],"attempts":[attempt]}),
    )?;
    Ok(plan)
}

#[test]
fn packet_only_visits_keep_verified_payload_and_clear_routing_fields() -> Result<()> {
    for (sync, annotation, key) in [
        (43, "meshtastic", "lora-meshtastic"),
        (52, "lorawan_join", "lora-join"),
    ] {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let plan = fixture(root, sync)?;
        let archive = Archive::open(root)?;
        let visit = ActiveVisit {
            directory: root.into(),
            sweep: true,
            ordinal: 1,
        };
        let reports = archive.store(2, &visit, &plan, 1)?;
        assert_eq!(reports[0].counts.validated[PROTOCOL], 1);
        let frame = &reports[0].frames[0];
        assert_eq!(frame.kind.key(), key);
        assert_eq!(frame.transmitter.is_some(), sync == 52);
        let mut bytes = Vec::new();
        GzDecoder::new(archive.file(&archive.entries()?[0].name)?).read_to_end(&mut bytes)?;
        let row: Value = serde_json::from_slice(&bytes)?;
        assert!(row["decoder_fields"][annotation].is_object());
        assert!(row["decoder_fields"]["phy"]["payload_hex"].is_string());
        assert_eq!(row["capture"]["host_setup_utc"], "2020-01-01T00:00:00Z");
        fs::write(root.join("lora-packets/attempt-0001/worker.json"), "{}")?;
        assert!(archive.store(3, &visit, &plan, 1).is_err());
        assert_eq!(archive.entries()?.len(), 1);
    }
    Ok(())
}
