//! Join verified packet bytes to their native clear-header interpretations.
use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json, value::to_raw_value};

use super::{Attempt, Profile, RecordSink, pinned};
use crate::evidence::kind::Named;
use crate::evidence::{Frame, Preview};

#[derive(Deserialize)]
struct Decode {
    schema_version: u32,
    operation: String,
    #[serde(flatten)]
    profile: Profile,
    center_frequency_hz: u64,
    source_samples: u64,
    analyzed_samples: u64,
    start_sample: u64,
    channelized_iq_sha256: String,
    input_samples_per_channel_sample: u32,
    channel_delay_input_samples: f64,
    channelized_sample_count: u64,
    channelized_sample_rate_hz: u64,
    worker_receipt_sha256: String,
    validated_frames: usize,
    omitted_valid_frames: usize,
    meshtastic: Option<Annotations>,
    lorawan_join: Option<Annotations>,
}

#[derive(Deserialize)]
struct Worker {
    schema_version: u32,
    operation: String,
    #[serde(flatten)]
    profile: Profile,
    source_sha256: String,
    source_sample_count: u64,
    sample_rate_hz: u64,
    validated_frames: usize,
    omitted_valid_frames: usize,
    records: Vec<Value>,
}

#[derive(Deserialize)]
struct Annotations {
    checked_retained_frames: usize,
    incompatible_retained_frames: usize,
    records: Vec<Value>,
}

fn annotations(source: Option<Annotations>, rows: usize) -> Result<BTreeMap<usize, Value>> {
    let mut matched = BTreeMap::new();
    if let Some(source) = source {
        ensure!(
            source.checked_retained_frames == rows
                && source
                    .incompatible_retained_frames
                    .checked_add(source.records.len())
                    == Some(rows),
            "LoRa annotation coverage mismatch"
        );
        for row in source.records {
            let n = usize::try_from(
                row["worker_record_index"]
                    .as_u64()
                    .context("missing LoRa packet index")?,
            )?;
            ensure!(
                n < rows && matched.insert(n, row).is_none(),
                "invalid or duplicate LoRa annotation index"
            );
        }
    }
    Ok(matched)
}

pub(super) fn project(
    directory: &Path,
    attempt: &Attempt,
    preview: &mut Preview,
    emit: &mut RecordSink<'_>,
) -> Result<()> {
    let decoded: Decode = pinned(
        &directory.join("decode.json"),
        &attempt.decode_receipt_sha256,
    )?;
    let worker: Worker = pinned(
        &directory.join("worker.json"),
        &attempt.worker_receipt_sha256,
    )?;
    ensure!(
        decoded.schema_version == 1
            && decoded.operation == "decode_lora_saved_iq"
            && decoded.profile == attempt.profile
            && decoded.center_frequency_hz == attempt.observed_center_hz
            && decoded.start_sample == 0
            && decoded.analyzed_samples == attempt.selected_samples
            && decoded.source_samples == attempt.saved_samples
            && decoded.worker_receipt_sha256 == attempt.worker_receipt_sha256
            && decoded.validated_frames == attempt.validated_frames
            && decoded.omitted_valid_frames == 0,
        "LoRa decode receipt differs from its sweep attempt"
    );
    ensure!(
        worker.schema_version == 1
            && worker.operation == "decode_lora_cf32"
            && worker.profile == attempt.profile
            && worker.source_sha256 == decoded.channelized_iq_sha256
            && worker.source_sample_count == decoded.channelized_sample_count
            && worker.sample_rate_hz == decoded.channelized_sample_rate_hz
            && worker.validated_frames == attempt.validated_frames
            && worker.omitted_valid_frames == 0
            && worker.records.len() == attempt.validated_frames,
        "LoRa worker receipt differs from the verified decode"
    );

    ensure!(
        decoded.meshtastic.is_some() == (attempt.profile.sync_word == 43)
            && decoded.lorawan_join.is_some() == (attempt.profile.sync_word == 52),
        "LoRa interpretation differs from selected sync word"
    );
    let mut mesh = annotations(decoded.meshtastic, worker.records.len())?;
    let mut joins = annotations(decoded.lorawan_join, worker.records.len())?;
    for (n, row) in worker.records.into_iter().enumerate() {
        let sample = row["synchronization_sample"]
            .as_u64()
            .context("missing LoRa synchronization sample")?;
        let hex = row["payload_hex"]
            .as_str()
            .context("missing LoRa payload")?;
        ensure!(
            sample < worker.source_sample_count
                && (4..=510).contains(&hex.len())
                && hex.len().is_multiple_of(2)
                && hex.bytes().all(|b| b.is_ascii_hexdigit())
                && row["payload_crc"]
                    .as_u64()
                    .is_some_and(|crc| u16::try_from(crc).is_ok()),
            "invalid LoRa packet fields"
        );
        let mut fields = json!({"profile":attempt.profile,"phy":row,"channelized_sample_rate_hz":worker.sample_rate_hz,
            "input_samples_per_channel_sample":decoded.input_samples_per_channel_sample,"channel_delay_input_samples":decoded.channel_delay_input_samples});
        let mut frame = Frame {
            kind: Named::LoraPacket.into(),
            frequency_hz: Some(attempt.profile.channel_hz),
            transmitter: None,
            message: format!("PHY CRC valid · payload {hex}"),
            detail: None,
        };
        if let Some(header) = mesh.remove(&n) {
            let origin = header["origin_node_id"]
                .as_u64()
                .context("missing Meshtastic origin")?;
            let destination = header["destination_node_id"]
                .as_u64()
                .context("missing Meshtastic destination")?;
            let packet = header["packet_id"]
                .as_u64()
                .context("missing Meshtastic packet ID")?;
            ensure!(
                header["synchronization_sample"].as_u64() == Some(sample),
                "Meshtastic annotation sample mismatch"
            );
            // An origin persists across relays. The header carries no complete last-hop transmitter ID.
            frame.message = format!(
                "Meshtastic · origin !{origin:08x} → !{destination:08x} · packet {packet:08x}"
            );
            frame.kind = Named::Meshtastic.into();
            fields["meshtastic"] = header;
        } else if let Some(join) = joins.remove(&n) {
            let device = join["dev_eui"].as_str().context("missing LoRaWAN DevEUI")?;
            let network = join["join_eui"]
                .as_str()
                .context("missing LoRaWAN JoinEUI")?;
            let nonce = join["dev_nonce"]
                .as_u64()
                .context("missing LoRaWAN DevNonce")?;
            ensure!(
                join["synchronization_sample"].as_u64() == Some(sample),
                "LoRaWAN annotation sample mismatch"
            );
            frame.transmitter = Some(format!("Claimed DevEUI {device}"));
            frame.message = format!(
                "LoRaWAN Join-request · JoinEUI {network} · DevNonce {nonce} · MIC unverified"
            );
            frame.kind = Named::LorawanJoin.into();
            fields["lorawan_join"] = join;
        }
        emit(
            &frame,
            &to_raw_value(&fields)?,
            Some(&attempt.tune_directory),
        )?;
        preview.observe(&frame, &fields);
    }
    Ok(())
}
