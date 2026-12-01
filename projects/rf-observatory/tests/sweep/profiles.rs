use super::*;

#[test]
fn signal_profile_binds_capture_and_replay_with_matching_coverage() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let profile = b"{\n  \"schema_version\": 1, \"adsb\": true\n}\n";
    fs::write(workspace.join("signals.json"), profile).unwrap();
    let profile_sha256 = format!("{:x}", Sha256::digest(profile));
    let sweep = [
        "sweep",
        "--signal-profile",
        "signals.json",
        "--dwell-ms",
        "1",
        "--max-iq-bytes",
        "80000",
        "--spectrum-output",
        "skip",
    ];
    let preview = Command::new(BINARY)
        .current_dir(workspace)
        .args(sweep)
        .arg("--plan-only")
        .output()
        .unwrap();
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let plan: Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(plan["signal_profile_sha256"], profile_sha256);
    assert_eq!(plan["planned_iq_bytes"], 80_000);
    assert_eq!(fs::read_dir(workspace).unwrap().count(), 1);

    let capture = run_sweep_on_antenna(workspace, ReceiverMode::Complete, &sweep, 1);
    assert!(
        capture.status.success(),
        "{}",
        String::from_utf8_lossy(&capture.stderr)
    );
    let scan = workspace.join("scan");
    let log = session_log(&scan);
    assert_eq!(read_json(&scan.join("plan.json")), plan);
    let receipt = read_json(&scan.join("sweep.json"));
    assert_eq!(receipt["signal_profile_sha256"], profile_sha256);
    assert_eq!(receipt["iq_bytes"], 80_000);
    let tune = &receipt["tunes"][0];
    let center = plan["centers_hz"][0].as_u64().unwrap();
    assert_eq!(tune["requested_center_hz"], center);
    assert_eq!(tune["observed_center_hz"], center + 7);
    let sidebands = tune["observed_bands"].as_array().unwrap();
    assert!(sidebands.iter().any(|band| {
        band["lower_hz"].as_u64().unwrap() <= 1_088_700_000
            && band["upper_hz"].as_u64().unwrap() >= 1_091_300_000
    }));
    let request = read_json(&scan.join("tune-0001/request.json"));
    assert_eq!(request["antenna_requested"], 1);
    assert_eq!(request["gain_db_requested"], 31.5);
    assert_eq!(request["samples_requested"], 20_000);

    let replay = [
        "identify",
        "sweep",
        "combined",
        "scan",
        "--signal-profile",
        "signals.json",
    ];
    let preview = Command::new(BINARY)
        .current_dir(workspace)
        .args(replay)
        .arg("--plan-only")
        .output()
        .unwrap();
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let preview: Value = serde_json::from_slice(&preview.stdout).unwrap();
    let receipt_sha256 = format!(
        "{:x}",
        Sha256::digest(fs::read(scan.join("sweep.json")).unwrap())
    );
    assert_eq!(preview["signal_profile_sha256"], profile_sha256);
    assert_eq!(preview["source_capture_sha256"], receipt_sha256);
    assert_eq!(preview["total_replayed_iq_samples"], 20_000);
    let analyzers = preview["analyzers"].as_array().unwrap();
    assert_eq!(analyzers.len(), 1);
    assert_eq!(analyzers[0]["analyzer"], "adsb");
    assert_eq!(analyzers[0]["eligible_attempts"], 1);
    assert_eq!(analyzers[0]["short_attempts"], 0);

    let result = Command::new(BINARY)
        .current_dir(workspace)
        .args(replay)
        .args(["--output", "profile-replay.json"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report = read_json(&workspace.join("profile-replay.json"));
    assert_eq!(report["signal_profile_sha256"], profile_sha256);
    assert_eq!(report["source_capture_sha256"], receipt_sha256);
    assert_eq!(report["adsb"]["covered_dwells"], 1);
    assert_eq!(report["adsb"]["replayed_dwells"], 1);
    assert_eq!(report["adsb"]["replayed_iq_samples"], 20_000);
    let explicit = Command::new(BINARY)
        .current_dir(workspace)
        .args([
            "identify",
            "sweep",
            "combined",
            "scan",
            "--adsb",
            "--output",
            "explicit.json",
        ])
        .output()
        .unwrap();
    assert!(
        explicit.status.success(),
        "{}",
        String::from_utf8_lossy(&explicit.stderr)
    );
    assert_eq!(
        report["adsb"],
        read_json(&workspace.join("explicit.json"))["adsb"]
    );
    assert_eq!(session_log(&scan), log);
}

#[test]
fn signal_profile_replay_publishes_shared_series_evidence() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let profile = br#"{"schema_version":1,"adsb":true,"lora_profile":["1090000000:500000:7"]}"#;
    fs::write(workspace.join("signals.json"), profile).unwrap();
    let limits = [
        "--max-samples-per-dwell",
        "35000",
        "--max-total-samples",
        "70000",
        "--max-total-profile-samples",
        "70000",
        "--max-total-channelized-samples",
        "1",
        "--max-total-station-samples",
        "1",
    ];
    let mut sweep = vec![
        "sweep",
        "--signal-profile",
        "signals.json",
        "--replay",
        "--dwell-ms",
        "1",
        "--passes",
        "2",
        "--spectrum-output",
        "skip",
        "--max-iq-bytes",
        "320000",
    ];
    sweep.extend(limits);
    let preview = Command::new(BINARY)
        .current_dir(workspace)
        .args(&sweep)
        .arg("--plan-only")
        .output()
        .unwrap();
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let preview: Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(
        preview["replay_preflight"]["center_readback_tolerance_hz"],
        10
    );
    assert_eq!(preview["planned_iq_bytes"], 320_000);
    assert_eq!(fs::read_dir(workspace).unwrap().count(), 1);

    let captured = run_sweep_on_antenna(workspace, ReceiverMode::Timed, &sweep, 1);
    assert!(
        captured.status.success(),
        "{}",
        String::from_utf8_lossy(&captured.stderr)
    );
    let scan = workspace.join("scan");
    let log = session_log(&scan);
    let source = fs::read(scan.join("sweep-series.json")).unwrap();
    assert_eq!(
        read_json(&scan.join("receiver-released.json")),
        json!({"schema_version": 1, "operation": "rx1_capture_released"})
    );
    let report = read_json(&scan.join("replay.json"));
    assert_eq!(
        report["signal_profile_sha256"],
        format!("{:x}", Sha256::digest(profile))
    );
    assert_eq!(
        report["source_capture_sha256"],
        format!("{:x}", Sha256::digest(source))
    );
    assert_eq!(report["capture_kind"], "series");
    assert_eq!(report["pass_count"], 2);
    assert_eq!(report["dwell_count"], 2);
    assert_eq!(report["shared_iq"]["shared_dwells"], 2);
    assert_eq!(report["shared_iq"]["source_iq_bytes"], 280_000);
    for (index, pass) in ["pass-0001", "pass-0002"].into_iter().enumerate() {
        let bytes = fs::read(scan.join(pass).join("tune-0001/wideband.sc16q11")).unwrap();
        let prefix_digest = format!("{:x}", Sha256::digest(&bytes[..140_000]));
        for analyzer in ["adsb", "lora"] {
            let dwell = &report[analyzer]["dwells"][index];
            assert_eq!(dwell["pass_directory"], pass);
            assert_eq!(dwell["selected_samples"], 35_000);
            assert_eq!(dwell["replay"]["analyzed_iq_sha256"], prefix_digest);
        }
    }

    let replay = Command::new(BINARY)
        .current_dir(workspace)
        .args([
            "identify",
            "series",
            "combined",
            "scan",
            "--signal-profile",
            "signals.json",
            "--share-iq",
            "--output",
            "standalone.json",
        ])
        .args(limits)
        .output()
        .unwrap();
    assert!(
        replay.status.success(),
        "{}",
        String::from_utf8_lossy(&replay.stderr)
    );
    assert_eq!(report, read_json(&workspace.join("standalone.json")));
    assert_eq!(session_log(&scan), log);
}

#[test]
fn signal_profile_replay_rejects_small_budget_and_preserves_failed_replay_source() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    fs::write(
        workspace.join("signals.json"),
        br#"{"schema_version":1,"adsb":true}"#,
    )
    .unwrap();
    let sweep = [
        "sweep",
        "--signal-profile",
        "signals.json",
        "--replay",
        "--dwell-ms",
        "1",
        "--spectrum-output",
        "skip",
    ];
    let scan = workspace.join("scan");
    let mut over_budget = sweep.to_vec();
    over_budget.extend(["--max-total-samples", "19999"]);
    let rejected = run_sweep(workspace, ReceiverMode::Complete, &over_budget);
    let stderr = String::from_utf8_lossy(&rejected.stderr);
    assert!(!rejected.status.success());
    assert!(
        stderr.contains("adsb") && stderr.contains("19999"),
        "{stderr}"
    );
    assert!(!scan.exists());

    let mut bad_iq = vec![0; 80_000];
    bad_iq[..2].copy_from_slice(&2048_i16.to_le_bytes());
    fs::write(workspace.join("waveform.sc16q11"), &bad_iq).unwrap();
    let failed = run_sweep(workspace, ReceiverMode::Complete, &sweep);
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(!failed.status.success());
    assert!(stderr.contains("outside SC16 Q11"), "{stderr}");
    session_log(&scan);
    let receipt = read_json(&scan.join("sweep.json"));
    assert_eq!(receipt["spectrum_output"], "skip");
    assert_eq!(receipt["iq_bytes"], 80_000);
    assert_eq!(
        fs::read(scan.join("tune-0001/wideband.sc16q11")).unwrap(),
        bad_iq
    );
    assert!(!scan.join("replay.json").exists());
}

#[test]
fn packet_signal_profile_checks_limits_and_decodes_the_completed_capture() {
    const WORKER: &str = r#"#!/bin/sh
set -eu
test "$1" = decode
test "$#" -eq 14
size=$(wc -c < "$2")
digest=$(sha256sum < "$2")
digest=${digest%% *}
shift 2
test "$1 $3 $5 $7 $9 ${11}" = '--channel-hz --bandwidth-hz --spreading-factor --sync-word --max-frames --output'
cat > "${12}" <<EOF
{
  "schema_version": 1,
  "operation": "decode_lora_cf32",
  "source_format": "CF32_LE",
  "source_sample_count": $((size / 8)),
  "source_sha256": "$digest",
  "channel_hz": $2,
  "bandwidth_hz": $4,
  "sample_rate_hz": $((4 * $4)),
  "spreading_factor": $6,
  "sync_word": $8,
  "expected_sync_symbols": [$((($8 / 16) * 8)), $((($8 % 16) * 8))],
  "max_frames": ${10},
  "validated_frames": 0,
  "omitted_valid_frames": 0,
  "rejected_crc_absent": 0,
  "rejected_invalid_crc": 0,
  "rejected_wrong_sync": 0,
  "records": []
}
EOF
"#;
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let profile = br#"{
        "schema_version":1,
        "lora_packet_profile":["904600000:500000:8:43","904600000:500000:8:52"],
        "lorawan_join":true
    }"#;
    fs::write(workspace.join("signals.json"), profile).unwrap();
    let profile_sha256 = format!("{:x}", Sha256::digest(profile));
    let sweep = [
        "sweep",
        "--signal-profile",
        "signals.json",
        "--replay",
        "--dwell-ms",
        "12",
        "--spectrum-output",
        "skip",
        "--lora-worker",
        "lora-fixture-worker",
    ];
    let work_limits = [
        "--lora-max-attempts",
        "2",
        "--max-total-profile-samples",
        "1160000",
    ];
    let scan = workspace.join("scan");
    let preview = Command::new(BINARY)
        .current_dir(workspace)
        .args(sweep)
        .args(work_limits)
        .arg("--plan-only")
        .output()
        .unwrap();
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let plan: Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(plan["signal_profile_sha256"], profile_sha256);
    assert_eq!(plan["planned_iq_bytes"], 2_320_000);
    assert!(plan.get("replay_preflight").is_none());
    let work = &plan["packet_decode_preflight"];
    assert_eq!(work["lorawan_join"], true);
    assert!(work.get("meshtastic").is_none());
    assert_eq!(work["maximum_attempts"], 2);
    assert_eq!(work["maximum_profile_samples"], 1_160_000);
    assert_eq!(work["maximum_source_iq_bytes"], 2_320_000);
    assert_eq!(work["peak_temporary_iq_bytes"], 464_000);
    assert_eq!(fs::read_dir(workspace).unwrap().count(), 1);

    for (limits, diagnostic) in [
        (&["--lora-max-attempts", "1"][..], "--lora-max-attempts"),
        (
            &["--max-total-profile-samples", "1159999"],
            "--max-total-profile-samples",
        ),
        (&[], "lora-fixture-worker"),
    ] {
        let mut args = sweep.to_vec();
        args.extend_from_slice(limits);
        let failed = run_sweep_on_antenna(workspace, ReceiverMode::Complete, &args, 1);
        let stderr = String::from_utf8_lossy(&failed.stderr);
        assert!(!failed.status.success());
        assert!(stderr.contains(diagnostic), "{stderr}");
        assert!(!scan.exists());
    }

    let worker = workspace.join("lora-fixture-worker");
    fs::write(&worker, WORKER).unwrap();
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o700)).unwrap();
    let mut args = sweep.to_vec();
    args.extend(work_limits);
    let captured = run_sweep_on_antenna(workspace, ReceiverMode::Complete, &args, 1);
    assert!(
        captured.status.success(),
        "{}",
        String::from_utf8_lossy(&captured.stderr)
    );
    session_log(&scan);
    assert_eq!(read_json(&scan.join("plan.json")), plan);
    let source = fs::read(scan.join("sweep.json")).unwrap();
    let capture: Value = serde_json::from_slice(&source).unwrap();
    assert_eq!(capture["signal_profile_sha256"], profile_sha256);
    let packets = scan.join("lora-packets");
    let report = read_json(&packets.join("decode-sweep.json"));
    assert_eq!(report["signal_profile_sha256"], profile_sha256);
    assert_eq!(
        report["source_capture_sha256"],
        format!("{:x}", Sha256::digest(source))
    );
    assert_eq!(report["attempt_count"], 2);
    assert_eq!(report["profile_samples"], 1_160_000);
    assert_eq!(report["validated_frames"], 0);
    assert_eq!(report["lorawan_join_requests"], 0);
    assert!(!scan.join("replay.json").exists());
    let iq = fs::read(scan.join("tune-0001/wideband.sc16q11")).unwrap();
    let iq_sha256 = format!("{:x}", Sha256::digest(iq));
    let attempts = report["attempts"].as_array().unwrap();
    assert_eq!(attempts.len(), 2);
    for (attempt, sync_word) in attempts.iter().zip([43, 52]) {
        let receipt = read_json(&packets.join(attempt["decode_receipt"].as_str().unwrap()));
        assert_eq!(attempt["sync_word"], sync_word);
        assert_eq!(receipt["sync_word"], sync_word);
        assert_eq!(receipt["analyzed_iq_sha256"], iq_sha256);
        assert_eq!(receipt["channelized_sample_count"], 58_000);
    }
    assert!(attempts[0].get("lorawan_join_requests").is_none());
    assert_eq!(attempts[1]["lorawan_join_requests"], 0);
}

#[test]
fn rs41_raster_plans_guarded_work_and_rejects_budget_before_reading_iq() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let capture = run_sweep(
        workspace,
        ReceiverMode::Complete,
        &[
            "sweep",
            "--center-hz",
            "402000000",
            "--center-hz",
            "404000000",
            "--center-hz",
            "405000000",
            "--dwell-ms",
            "1",
            "--dwell-at",
            "405000000:535",
            "--spectrum-output",
            "skip",
        ],
    );
    assert!(
        capture.status.success(),
        "{}",
        String::from_utf8_lossy(&capture.stderr)
    );
    // A replay would reject this sample. The plan and budget depend on metadata.
    File::options()
        .write(true)
        .open(workspace.join("scan/tune-0003/wideband.sc16q11"))
        .unwrap()
        .write_all_at(&i16::MAX.to_le_bytes(), 0)
        .unwrap();

    let raster = |options: &[&str]| {
        Command::new(BINARY)
            .arg("--workspace")
            .arg(workspace)
            .args([
                "identify",
                "sweep",
                "rs41-raster",
                "scan",
                "--lower-hz",
                "401987500",
                "--upper-hz",
                "402012500",
            ])
            .args(options)
            .output()
            .unwrap()
    };
    let output = raster(&["--plan-only", "--max-channelized-samples", "80250"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["dwell_count"], 3);
    assert_eq!(plan["covered_dwells"], 2);
    assert_eq!(plan["short_dwells"], 1);
    assert_eq!(plan["replayed_dwells"], 1);
    assert_eq!(plan["requested_channels"], 3);
    assert_eq!(plan["covered_channels"], 3);
    assert_eq!(plan["replayed_channels"], 3);
    assert_eq!(plan["replayed_iq_samples"], 10_700_000);
    assert_eq!(plan["source_iq_bytes"], 42_800_000);
    assert_eq!(plan["channelized_samples"], 80_250);
    assert_eq!(plan["dwells"][0]["tune_directory"], "tune-0002");
    assert_eq!(plan["dwells"][0]["status"], "short_dwell");
    assert_eq!(plan["dwells"][1]["tune_directory"], "tune-0003");
    assert_eq!(plan["dwells"][1]["status"], "scheduled");
    assert_eq!(plan["channels"][1]["channel_frequency_hz"], 402_000_000);
    assert_eq!(plan["channels"][1]["covered_dwells"], 2);
    assert_eq!(plan["channels"][1]["replayed_dwells"], 1);

    let output = raster(&[
        "--output",
        "raster.json",
        "--max-channelized-samples",
        "80249",
    ]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("--max-channelized-samples"), "{stderr}");
    assert!(!workspace.join("raster.json").exists());
}

#[test]
fn signal_profile_plans_per_band_minimum_dwells() {
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("signals.json");
    fs::write(
        &profile,
        br#"{"schema_version":1,"adsb":true,"rds_channel_hz":[93300000],"rs41_channel_hz":404200000}"#,
    )
    .unwrap();
    let output = Command::new(BINARY)
        .current_dir(directory.path())
        .args(["sweep", "--signal-profile"])
        .arg(profile.file_name().unwrap())
        .args(["--dwell-ms", "1", "--plan-only"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    let centers = plan["centers_hz"].as_array().unwrap();
    let dwell_ms = |center: u64| {
        plan["dwell_ms_by_center"][center.to_string()]
            .as_u64()
            .unwrap_or(plan["dwell_ms"].as_u64().unwrap())
    };
    let centers: Vec<_> = centers
        .iter()
        .map(|center| center.as_u64().unwrap())
        .collect();
    assert!(
        centers
            .iter()
            .any(|&center| { center.abs_diff(93_300_000) <= 7_900_000 && dwell_ms(center) >= 88 })
    );
    assert!(
        centers.iter().any(|&center| {
            center.abs_diff(1_090_000_000) <= 6_700_000 && dwell_ms(center) == 1
        })
    );
    assert!(centers.iter().any(|&center| {
        (112_000..=7_988_000).contains(&center.abs_diff(404_200_000)) && dwell_ms(center) == 900
    }));
    let milliseconds: u64 = centers.into_iter().map(dwell_ms).sum();
    assert_eq!(plan["planned_iq_bytes"], milliseconds * 80_000);
}

#[test]
fn signal_profile_rejects_bad_schema_and_mixed_selectors_before_output() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    fs::write(
        workspace.join("signals.json"),
        br#"{"schema_version":1,"adsb":true}"#,
    )
    .unwrap();
    fs::write(
        workspace.join("unsupported.json"),
        br#"{"schema_version":2,"adsb":true}"#,
    )
    .unwrap();
    for arguments in [
        &[
            "sweep",
            "--signal-profile",
            "unsupported.json",
            "--plan-only",
        ][..],
        &[
            "sweep",
            "--signal-profile",
            "signals.json",
            "--center-hz",
            "1090000000",
            "--plan-only",
        ],
        &[
            "identify",
            "sweep",
            "combined",
            "missing-sweep",
            "--signal-profile",
            "signals.json",
            "--adsb",
            "--plan-only",
        ],
        &[
            "sweep",
            "--center-hz",
            "1090000000",
            "--replay",
            "--plan-only",
        ],
    ] {
        let output = Command::new(BINARY)
            .current_dir(workspace)
            .args(arguments)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{arguments:?}");
        assert!(output.stdout.is_empty(), "{arguments:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("profile"), "{arguments:?}: {stderr}");
    }
    assert_eq!(fs::read_dir(workspace).unwrap().count(), 2);
}
