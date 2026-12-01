use super::*;
use serde_json::{Value, json};
use std::os::unix::fs::{DirBuilderExt, symlink};
use std::path::PathBuf;

fn scratch(workspace: &Path, plan: &Value) -> Result<PathBuf> {
    let dir = workspace.join("artifacts/rf-dashboard/session-offline");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    File::create_new(dir.join("session.lock"))?;
    File::create_new(dir.join("archive-pending"))?;
    fs::write(
        dir.join("session.json"),
        serde_json::to_vec(&json!({"schema_version":1,"session_id":123,"plan":plan}))?,
    )?;
    fs::create_dir(dir.join("monitor"))?;
    Ok(dir)
}

fn release(output: &Path, n: u64, with_row: bool) -> Result<()> {
    let dir = output.join(format!("segments/{n:06}"));
    fs::create_dir_all(dir.join("direct/wifi/decoded"))?;
    let capture = output.join(format!("capture/{n:06}"));
    fs::create_dir_all(&capture)?;
    fs::write(capture.join("segment.json"), "{}")?;
    fs::write(capture.join("iq.sc16q11.json"), "{}")?;
    fs::write(
        dir.join("release.json"),
        serde_json::to_vec(&json!({
            "schema_version":2,"operation":"rolling_survey_iq_release_intent",
            "index":n-1,"start_sample":(n-1)*100,"num_samples":100,
            "center_frequency_hz":2_437_000_000u64,
            "survey_candidates":{"components":1,"narrow_candidates":0},
            "validated_wifi_packets":1
        }))?,
    )?;
    fs::write(dir.join("direct/direct.json"), "{}")?;
    if with_row {
        fs::write(
            dir.join("direct/wifi/decoded/packets.jsonl"),
            concat!(
                r#"{"validation":"fcs_valid","frame":{"type":2,"name":"data","transmitter":"LAB"}}"#,
                "\n"
            ),
        )?;
    }
    Ok(())
}

#[test]
fn partial_recovery_publishes_complete_segments_and_retries_idempotently() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let archive = Archive::open(tmp.path())?;
    let root = scratch(tmp.path(), &json!({"wifi":true}))?;
    let output = root.join("monitor");
    release(&output, 1, true)?;
    release(&output, 2, false)?;
    assert!(recover(tmp.path(), "session-offline", &archive).is_err());
    assert_eq!(archive.entries()?.len(), 1);
    assert!(root.join("archive-pending").is_file());
    assert!(output.join("segments/000002/release.json").is_file());
    release(&output, 2, true)?;
    assert!(recover(tmp.path(), "session-offline", &archive).is_err());
    assert_eq!(archive.entries()?.len(), 2);
    fs::write(
        output.join("run.json"),
        serde_json::to_vec(&json!({
            "schema_version":3,"operation":"rolling_rx1_detector","overall_state":"complete",
            "center_frequency_hz":2_437_000_000u64,"await_evidence_ack":true,"finished_on_request":true,
            "published_segments":2,"released_iq_segments":2
        }))?,
    )?;
    recover(tmp.path(), "session-offline", &archive)?;
    assert_eq!(archive.entries()?.len(), 2);
    assert!(!root.exists());
    Ok(())
}

#[test]
fn locks_and_unknown_directories_protect_saved_sessions() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let archive = Archive::open(tmp.path())?;
    let root = scratch(tmp.path(), &json!({"aprs":true}))?;
    let lock = File::open(root.join("session.lock"))?;
    lock.lock()?;
    let error = recover(tmp.path(), "session-offline", &archive).unwrap_err();
    assert!(error.to_string().contains("active"));
    drop(lock);
    assert!(recover(tmp.path(), "../session-offline", &archive).is_err());
    let unknown = root.join("monitor/visit-00000001");
    symlink(tmp.path(), &unknown)?;
    assert!(recover(tmp.path(), "session-offline", &archive).is_err());
    assert!(unknown.is_symlink());
    Ok(())
}

#[test]
fn sweep_retry_checks_source_digest_before_reclaiming_iq() -> Result<()> {
    use sha2::{Digest, Sha256};

    let tmp = tempfile::tempdir()?;
    let archive = Archive::open(tmp.path())?;
    let root = scratch(tmp.path(), &json!({"aprs":true}))?;
    let profile = br#"{"schema_version":1,"aprs_channel_hz":[144390000]}"#;
    fs::write(root.join("profile.json"), profile)?;
    let digest = format!("{:x}", Sha256::digest(profile));
    let terminal = serde_json::to_vec(&json!({"schema_version":1,"operation":"targeted_rf_sweep",
        "antenna":1,"tunes":[{"directory":"tune-0001","dwell_ms":1,"requested_center_hz":144390000,
        "observed_center_hz":144390000,"observed_bands":[]}],"signal_profile_sha256":digest}))?;
    let replay = json!({"schema_version":1,"operation":"replay_saved_sweep","capture_kind":"sweep",
        "signal_profile_sha256":digest,"source_capture_sha256": format!("{:x}",Sha256::digest(&terminal)),
        "aprs":{"decoded_samples":1000,"validated_frames":1,"channels":[{"channel_frequency_hz":144390000,
        "attempts":[{"replay":{"frames":[{"source":{"callsign":"LAB","ssid":1},
        "destination":{"callsign":"APRS","ssid":0},"digipeaters":[],"information_hex":"6869",
        "information_text":"hi"}]}}]}]}});
    let make_visit = |n, source: &[u8]| -> Result<PathBuf> {
        let dir = root.join(format!("monitor/visit-{n:08}"));
        fs::create_dir_all(dir.join("tune-0001"))?;
        fs::write(dir.join("sweep.json"), source)?;
        fs::write(dir.join("replay.json"), serde_json::to_vec(&replay)?)?;
        fs::write(dir.join("tune-0001/wideband.sc16q11"), [0; 4])?;
        Ok(dir)
    };
    let mut changed = terminal.clone();
    changed.push(b'\n');
    let first = make_visit(1, &changed)?;
    let second = make_visit(2, &terminal)?;
    assert!(recover(tmp.path(), "session-offline", &archive).is_err());
    assert!(first.join("tune-0001/wideband.sc16q11").is_file());
    assert!(!second.exists());
    assert_eq!(archive.entries()?.len(), 1);
    fs::write(first.join("sweep.json"), terminal)?;
    recover(tmp.path(), "session-offline", &archive)?;
    assert_eq!(archive.entries()?.len(), 2);
    assert!(!root.exists());
    Ok(())
}
