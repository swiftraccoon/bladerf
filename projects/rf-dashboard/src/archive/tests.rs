use super::*;
use anyhow::Result;
use flate2::read::GzDecoder;
use serde_json::{Value, json};
use std::io::Read;

fn plan() -> ScanPlan {
    ScanPlan {
        ble: false,
        ieee802154: false,
        ..ScanPlan::default()
    }
}

fn release(root: &Path, ordinal: u64, expected: u64, rows: u64) -> Result<()> {
    let directory = root.join(format!("segments/{ordinal:06}"));
    let packets = directory.join("direct/wifi/decoded");
    fs::create_dir_all(&packets)?;
    fs::write(
        directory.join("release.json"),
        serde_json::to_vec(&json!({
            "schema_version":2,"operation":"rolling_survey_iq_release_intent",
            "index":ordinal-1,"start_sample":(ordinal-1)*100,"num_samples":100,"first_sample_ns":-101,
            "center_frequency_hz":2_437_000_000u64,"survey_candidates":{"components":10,"narrow_candidates":0},
            "validated_wifi_packets":expected
        }))?,
    )?;
    fs::write(directory.join("direct/direct.json"), "{}")?;
    let mut lines = String::new();
    for index in 0..rows {
        lines.push_str(&json!({"validation":"fcs_valid","index":index,"frame":{"type":2,"name":"data","transmitter":"LAB","payload_hex":"616263"}}).to_string());
        lines.push('\n');
    }
    lines.push_str("{\"validation\":\"fcs_invalid\"}\n");
    fs::write(packets.join("packets.jsonl"), lines)?;
    Ok(())
}

#[test]
fn archives_all_owned_rows_reopens_and_discards_empty_input() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let archive = Archive::open(root)?;
    release(root, 1, 50, 50)?;
    assert_eq!(
        archive
            .store_rolling_segment(11, root, 1, &plan())?
            .frames
            .len(),
        32
    );
    let first = archive.entries()?.pop().unwrap();
    assert_eq!(
        archive
            .store_rolling_segment(11, root, 1, &plan())?
            .frames
            .len(),
        32
    );
    release(root, 2, 0, 0)?;
    assert_eq!(
        archive
            .store_rolling_segment(11, root, 2, &plan())?
            .frames
            .len(),
        0
    );
    assert!(archive.file("../../private").is_err());
    let archive = Archive::open(root)?;
    assert_eq!(archive.entries()?.len(), 1);
    let mut text = String::new();
    GzDecoder::new(archive.file(&first.name)?).read_to_string(&mut text)?;
    let rows = text
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(rows.len(), 50);
    assert_eq!(rows[49]["decoder_fields"]["index"], 49);
    assert_eq!(rows[49]["transmitter"], "LAB");
    assert!(rows[0]["report_published_unix_ns"].is_number());
    assert_eq!(rows[0]["capture"]["first_device_sample_ns"], -101);
    assert!(first.bytes < text.len() as u64);
    Ok(())
}

#[test]
fn incomplete_and_conflicting_visits_preserve_committed_data() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let archive = Archive::open(root)?;
    release(root, 1, 2, 1)?;
    assert!(archive.store_rolling_segment(1, root, 1, &plan()).is_err());
    assert!(archive.entries()?.is_empty());
    release(root, 1, 2, 2)?;
    archive.store_rolling_segment(1, root, 1, &plan())?;
    release(root, 1, 3, 3)?;
    assert!(archive.store_rolling_segment(1, root, 1, &plan()).is_err());
    assert_eq!(archive.entries()?.len(), 1);
    assert!(!archive.directory.join(".pending").exists());
    Ok(())
}

#[test]
fn evicts_oldest_under_limits_and_fails_before_retiring_oversize_data() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let mut archive = Archive::with_limits(root, 2, WhenFull::Rotate)?;
    archive.max_chunks = 2;
    for n in 1..=3 {
        release(root, n, 1, 1)?;
        archive.store_rolling_segment(1, root, n, &plan())?;
    }
    let rows = archive.entries()?;
    assert_eq!(
        rows.iter().map(|row| row.ordinal).collect::<Vec<_>>(),
        [3, 2]
    );
    archive.staging_bytes = 1;
    release(root, 4, 20, 20)?;
    assert!(archive.store_rolling_segment(1, root, 4, &plan()).is_err());
    let rows = archive.entries()?;
    assert_eq!(rows.len(), 2);
    Ok(())
}

#[test]
fn default_policy_stops_at_quota_and_accepts_identical_retry() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let mut archive = Archive::open(root)?;
    archive.max_chunks = 1;
    release(root, 1, 1, 1)?;
    release(root, 2, 1, 1)?;
    let first = archive.store_rolling_segment(1, root, 1, &plan())?;
    assert_eq!(first.counts.validated["Wi-Fi"], 1);
    assert!(
        archive
            .store_rolling_segment(1, root, 2, &plan())
            .unwrap_err()
            .to_string()
            .contains("archive is full")
    );
    assert_eq!(archive.entries()?[0].ordinal, 1);
    archive.store_rolling_segment(1, root, 1, &plan())?;
    Ok(())
}

#[test]
fn sweep_archives_every_decoded_packet_and_rejects_incomplete_replay() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let archive = Archive::open(root)?;
    let plan = ScanPlan {
        aprs: true,
        ..ScanPlan::default()
    };
    let visit = ActiveVisit {
        directory: root.into(),
        sweep: true,
        ordinal: 3,
    };
    let rows = vec![
        json!({"source":{"callsign":"LAB","ssid":0},"destination":{"callsign":"APRS","ssid":0},"digipeaters":[],"information_hex":"6869","information_text":"hi"});
        64
    ];
    let mut replay = json!({"schema_version":1,"operation":"replay_saved_sweep","aprs":{
        "decoded_samples":128,"validated_frames":rows.len(),"channels":[{"channel_frequency_hz":plan.aprs_hz,"attempts":[{"tune_directory":"tune-0000","replay":{"frames":rows}}]}]}});
    let report = root.join("replay.json");
    fs::write(&report, serde_json::to_vec_pretty(&replay)?)?;
    let preview = archive.store(1, &visit, &plan, 8)?;
    assert_eq!(preview[0].frames.len(), 32);
    let mut text = String::new();
    GzDecoder::new(archive.file(&archive.entries()?[0].name)?).read_to_string(&mut text)?;
    assert_eq!(text.lines().count(), 64);
    let last: Value = serde_json::from_str(text.lines().last().unwrap())?;
    assert_eq!(last["decoder_fields"], rows[63]);
    assert_eq!(last["report"], 8);
    assert_eq!(last["tune"], "tune-0000");
    replay["aprs"]["validated_frames"] = json!(65);
    fs::write(report, serde_json::to_vec(&replay)?)?;
    assert!(archive.store(2, &visit, &plan, 9).is_err());
    assert_eq!(archive.entries()?.len(), 1);
    Ok(())
}

#[test]
fn preamble_candidates_without_decoded_data_create_no_chunk() -> Result<()> {
    let temporary = tempfile::tempdir()?;
    let root = temporary.path();
    let plan = ScanPlan {
        aprs: true,
        ..ScanPlan::default()
    };
    fs::write(
        root.join("replay.json"),
        serde_json::to_vec(&json!({
            "schema_version":1, "operation":"replay_saved_sweep",
            "aprs":{"decoded_samples":100,"validated_frames":0,"channels":[]},
            "lora":{"replayed_dwells":1,"candidate_count":7,"dwells":[]}
        }))?,
    )?;
    let archive = Archive::open(root)?;
    let visit = ActiveVisit {
        directory: root.into(),
        sweep: true,
        ordinal: 1,
    };
    let reports = archive.store(1, &visit, &plan, 1)?;
    assert!(reports[0].frames.is_empty());
    assert!(archive.entries()?.is_empty());
    Ok(())
}

#[test]
fn archive_cursor_reaches_every_chunk_across_newer_publications() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let archive = Archive::open(tmp.path())?;
    for ordinal in 1..=105 {
        let name = files::Key {
            session_id: 1,
            ordinal,
            segment: true,
        }
        .name();
        fs::write(archive.directory.join(name), [])?;
    }
    let first = archive.page(None)?;
    assert_eq!(first.entries.len(), 100);
    let name = files::Key {
        session_id: 2,
        ordinal: 1,
        segment: true,
    }
    .name();
    fs::write(archive.directory.join(name), [])?;
    let second = archive.page(first.next.as_deref())?;
    assert_eq!(
        second
            .entries
            .iter()
            .map(|entry| entry.ordinal)
            .collect::<Vec<_>>(),
        [5, 4, 3, 2, 1]
    );
    assert!(second.next.is_none());
    assert!(archive.page(Some("../unknown")).is_err());
    Ok(())
}

#[test]
fn quiet_visit_never_creates_a_staging_file() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let archive = Archive::open(tmp.path())?;
    archive.commit(
        files::Key {
            session_id: 1,
            ordinal: 1,
            segment: true,
        },
        |_| {
            assert!(!archive.directory.join(".pending").exists());
            Ok(())
        },
    )?;
    assert_eq!(fs::read_dir(archive.directory)?.count(), 0);
    Ok(())
}

#[test]
fn rotation_retry_finishes_reclamation_and_protects_late_arrivals() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let mut archive = Archive::with_limits(root, 2, WhenFull::Rotate)?;
    release(root, 1, 1, 1)?;
    // This directory is the on-disk state immediately after publication and before reclamation.
    for session in [3, 4, 5] {
        archive.store_rolling_segment(session, root, 1, &plan())?;
    }
    archive.max_chunks = 2;
    archive.store_rolling_segment(5, root, 1, &plan())?;
    assert_eq!(archive.entries()?.len(), 2);
    archive.store_rolling_segment(1, root, 1, &plan())?;
    let sessions: Vec<_> = archive
        .entries()?
        .into_iter()
        .map(|chunk| chunk.session_id)
        .collect();
    assert_eq!(sessions, [5, 1]);
    Ok(())
}

#[test]
fn retries_identical_observations_after_recompression() -> Result<()> {
    use std::io::Write;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let archive = Archive::open(root)?;
    release(root, 1, 8, 8)?;
    archive.store_rolling_segment(1, root, 1, &plan())?;
    let name = archive.entries()?.remove(0).name;
    let mut decoded = Vec::new();
    GzDecoder::new(archive.file(&name)?).read_to_end(&mut decoded)?;
    let mut compressor = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::none());
    compressor.write_all(&decoded)?;
    fs::write(archive.directory.join(name), compressor.finish()?)?;
    archive.store_rolling_segment(1, root, 1, &plan())?;
    assert_eq!(archive.entries()?.len(), 1);
    Ok(())
}

#[test]
fn file_allocation_cost_enforces_the_byte_budget() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let mut archive = Archive::open(root)?;
    release(root, 1, 1, 1)?;
    archive.store_rolling_segment(1, root, 1, &plan())?;
    let entry = archive.entries()?.remove(0);
    assert!(entry.allocated_bytes >= entry.bytes);
    archive.committed_bytes = entry.allocated_bytes;
    assert!(archive.store_rolling_segment(2, root, 1, &plan()).is_err());
    assert_eq!(archive.entries()?[0].session_id, 1);
    archive.when_full = WhenFull::Rotate;
    archive.store_rolling_segment(2, root, 1, &plan())?;
    let entries = archive.entries()?;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].session_id, 2);
    Ok(())
}
