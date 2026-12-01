use super::*;

#[test]
fn follow_up_plan_previews_and_captures_only_the_requested_centers() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let frequencies_hz = [2_412_000_000u64, 2_462_000_000];
    let follow_up = workspace.join("follow-up.json");
    let file = File::create(&follow_up).unwrap();
    let source_digest = "ab".repeat(32);
    serde_json::to_writer(
        file,
        &json!({
            "schema_version": 1,
            "operation": "plan_sweep_follow_up",
            "source_sweep_sha256": source_digest,
            "centers_hz": frequencies_hz,
            "targets": [
                {"protocol": "wifi", "channel_number": 1, "frequency_hz": frequencies_hz[0]},
                {"protocol": "wifi", "channel_number": 11, "frequency_hz": frequencies_hz[1]},
            ],
        }),
    )
    .unwrap();
    let arguments = [
        "sweep",
        "--follow-up-plan",
        "follow-up.json",
        "--dwell-ms",
        "1",
        "--max-iq-bytes",
        "160000",
    ];

    let preview = Command::new(BINARY)
        .current_dir(workspace)
        .args(arguments)
        .arg("--plan-only")
        .output()
        .unwrap();
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let preview: Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(preview["operation"], "targeted_rf_sweep_plan");
    assert_eq!(preview["centers_hz"], json!(frequencies_hz));
    assert_eq!(preview["planned_iq_bytes"], 160_000);
    assert_eq!(preview["source_sweep_sha256"], source_digest);
    let plan_digest = Sha256::digest(fs::read(follow_up).unwrap());
    assert_eq!(preview["follow_up_plan_sha256"], format!("{plan_digest:x}"));

    let manual = Command::new(BINARY)
        .current_dir(workspace)
        .args(["sweep", "--plan-only"])
        .args(["--center-hz", "2462000000", "--center-hz", "2412000000"])
        .output()
        .unwrap();
    assert!(
        manual.status.success(),
        "{}",
        String::from_utf8_lossy(&manual.stderr)
    );
    let manual: Value = serde_json::from_slice(&manual.stdout).unwrap();
    assert_eq!(manual["centers_hz"], preview["centers_hz"]);
    assert_eq!(fs::read_dir(workspace).unwrap().count(), 1);

    let output = run_sweep(workspace, ReceiverMode::Complete, &arguments);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let destination = workspace.join("scan");
    session_log(&destination);
    assert_eq!(read_json(&destination.join("plan.json")), preview);
    let receipt = read_json(&destination.join("sweep.json"));
    assert_eq!(receipt["schema_version"], 1);
    assert_eq!(receipt["operation"], "targeted_rf_sweep");
    assert_eq!(receipt["lower_hz"], frequencies_hz[0]);
    assert_eq!(receipt["upper_hz"], frequencies_hz[1] + 1);
    assert_eq!(receipt["iq_bytes"], 160_000);
    let tunes = receipt["tunes"].as_array().unwrap();
    assert_eq!(tunes.len(), frequencies_hz.len());
    for (index, (tune, center_hz)) in tunes.iter().zip(frequencies_hz).enumerate() {
        let name = format!("tune-{:04}", index + 1);
        assert_eq!(tune["directory"], name);
        assert_eq!(tune["requested_center_hz"], center_hz);
        assert_eq!(tune["observed_center_hz"], center_hz + 7);
        assert_validated_tune(&destination.join(name), center_hz, 2);
    }
}

#[test]
fn series_triage_follow_up_previews_and_captures_supported_bands_on_rx1() {
    let source = tempfile::tempdir().unwrap();
    let report = capture_triaged_series(source.path());
    let report_path = source.path().join("triage/series-triage.json");
    let digest = format!("{:x}", Sha256::digest(fs::read(&report_path).unwrap()));
    let arguments = [
        "sweep",
        "--series-triage-report",
        report_path.to_str().unwrap(),
        "--dwell-ms",
        "1",
    ];
    let output = Command::new(BINARY)
        .current_dir(source.path())
        .args(arguments)
        .arg("--plan-only")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["operation"], "targeted_rf_sweep_plan");
    assert_eq!(plan["source_series_triage_sha256"], digest);
    assert_eq!(plan["source_series_sha256"], report["source_series_sha256"]);
    let follow_up = &plan["series_follow_up"];
    assert_eq!(follow_up["narrow_band_count"], report["narrow_band_count"]);
    assert_eq!(follow_up["unplaced_rows"], json!([]));
    let bands = report["narrow_bands"].as_array().unwrap();
    assert_eq!(follow_up["reported_band_count"], bands.len());
    let targets = follow_up["targets"].as_array().unwrap();
    assert_eq!(targets.len(), bands.len());
    assert!(targets.len() >= BURSTS.len());
    let mut centers = Vec::new();
    for (index, (target, band)) in targets.iter().zip(bands).enumerate() {
        assert_eq!(target["source_row"], index + 1);
        assert_eq!(target["requested_center_hz"], band["requested_center_hz"]);
        assert_eq!(target["nominal_lower_hz"], band["lower_hz"]);
        assert_eq!(target["nominal_upper_hz"], band["upper_hz"]);
        assert_eq!(
            target["source_centers_hz"],
            json!([910_000_002, 910_000_007])
        );
        assert_eq!(target["support_count"], 2);
        let lower = target["lower_hz"].as_u64().unwrap();
        let upper = target["upper_hz"].as_u64().unwrap();
        let nominal_lower = band["lower_hz"].as_u64().unwrap();
        let nominal_upper = band["upper_hz"].as_u64().unwrap();
        assert_eq!(lower, nominal_lower);
        assert_eq!(upper, nominal_upper + 7);
        let frequency = target["target_hz"].as_u64().unwrap();
        assert_eq!(frequency, nominal_lower.midpoint(nominal_upper));
        let pair = target["centers_hz"].as_array().unwrap();
        assert_eq!(pair.len(), 2);
        let offsets = [pair[0].as_u64().unwrap(), pair[1].as_u64().unwrap()];
        assert!(offsets[0] + 500_020 <= offsets[1]);
        for center in offsets {
            // Both extremes of the receiver's 10 Hz readback tolerance must fit.
            assert!(center - 7_999_990 <= lower && upper <= center + 7_999_990);
            assert!(upper <= center - 100_010 || center + 100_010 <= lower);
            assert!(frequency.abs_diff(center) >= 500_010);
            assert!(center + 500_010 <= 910_000_002 || center >= 910_500_017);
        }
        centers.extend(offsets);
    }
    centers.sort_unstable();
    centers.dedup();
    assert_eq!(plan["centers_hz"], json!(centers));
    let budget = centers.len() * 80_000;
    assert_eq!(plan["planned_iq_bytes"], budget);

    let destination = tempfile::tempdir().unwrap();
    let smaller_budget = (budget - 1).to_string();
    let mut under_budget = arguments.to_vec();
    under_budget.extend(["--max-iq-bytes", &smaller_budget]);
    let output = run_sweep_on_antenna(destination.path(), ReceiverMode::Complete, &under_budget, 1);
    let scan = destination.path().join("scan");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("byte budget"));
    assert!(!scan.exists());

    let mut forged = report;
    let witness = &mut forged["narrow_bands"][0]["passes"][0]["narrow_window"];
    witness["end_sample_exclusive"] = witness["start_sample"].clone();
    let forged_path = source.path().join("triage/forged.json");
    serde_json::to_writer(File::create(&forged_path).unwrap(), &forged).unwrap();
    let mut forged_args = arguments;
    forged_args[2] = forged_path.to_str().unwrap();
    let output = run_sweep_on_antenna(destination.path(), ReceiverMode::Complete, &forged_args, 1);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("witness"), "{stderr}");
    assert!(!scan.exists());

    let output = run_sweep_on_antenna(destination.path(), ReceiverMode::Complete, &arguments, 1);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    session_log(&scan);
    assert_eq!(read_json(&scan.join("plan.json")), plan);
    let receipt = read_json(&scan.join("sweep.json"));
    assert_eq!(receipt["operation"], "targeted_rf_sweep");
    assert_eq!(receipt["source_series_triage_sha256"], digest);
    assert_eq!(
        receipt["source_series_sha256"],
        plan["source_series_sha256"]
    );
    assert_eq!(receipt["antenna"], 1);
    assert_eq!(receipt["iq_bytes"], budget);
    let tunes = receipt["tunes"].as_array().unwrap();
    assert_eq!(tunes.len(), centers.len());
    for (index, (tune, center)) in tunes.iter().zip(centers).enumerate() {
        assert_eq!(tune["requested_center_hz"], center);
        assert_validated_tune(&scan.join(format!("tune-{:04}", index + 1)), center, 1);
    }
}

fn capture_triage_follow_up_source(workspace: &Path) -> Value {
    capture_triage_fixture(
        workspace,
        TRIAGE_TARGETED_ARGS,
        TriageFixture::OverlappingBursts,
    );
    triage_report(workspace, "triage", &["--max-clips", "2"])
}

#[test]
fn triage_follow_up_previews_and_captures_an_offset_pair_on_rx1() {
    let source = tempfile::tempdir().unwrap();
    let report = capture_triage_follow_up_source(source.path());
    let report_path = source.path().join("triage/triage.json");
    let digest = Sha256::digest(fs::read(&report_path).unwrap());
    let relative_report = Path::new("triage/triage.json");
    let preview = preview_triage_follow_up(source.path(), relative_report, 160_000);
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let preview: Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(preview["operation"], "targeted_rf_sweep_plan");
    assert_eq!(preview["source_triage_sha256"], format!("{digest:x}"));
    assert_eq!(
        preview["source_sweep_sha256"],
        report["source_receipt_sha256"]
    );
    assert_eq!(preview["planned_iq_bytes"], 160_000);
    let follow_up = &preview["triage_follow_up"];
    assert_eq!(follow_up["source_clip_count"], 2);
    assert_eq!(follow_up["eligible_clip_count"], 1);
    let targets = follow_up["targets"].as_array().unwrap();
    assert_eq!(targets.len(), 1);
    let clip = report["clips"]
        .as_array()
        .unwrap()
        .iter()
        .find(|clip| clip["waveform"]["status"] == "measured")
        .unwrap();
    let target = clip["waveform"]["target_hz"].as_u64().unwrap();
    let centers = [target - 2_000_000, target + 2_000_000];
    assert_eq!(preview["centers_hz"], json!(centers));
    assert_eq!(
        targets[0],
        json!({
            "file": clip["file"],
            "sha256": clip["sha256"],
            "source_tune_directory": clip["tune_directory"],
            "source_center_hz": 910_000_007,
            "lower_hz": clip["lower_hz"],
            "upper_hz": clip["upper_hz"],
            "target_hz": target,
            "centers_hz": centers,
        })
    );

    let under_budget = preview_triage_follow_up(source.path(), relative_report, 159_999);
    assert!(!under_budget.status.success());
    assert!(under_budget.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&under_budget.stderr).contains("exceeding the 159999-byte budget")
    );

    let mut legacy = report;
    legacy["schema_version"] = json!(1);
    legacy.as_object_mut().unwrap().remove("max_narrow_clips");
    for tune in legacy["tunes"].as_array_mut().unwrap() {
        tune.as_object_mut().unwrap().remove("narrow_search");
    }
    for clip in legacy["clips"].as_array_mut().unwrap() {
        let fields = clip.as_object_mut().unwrap();
        fields.remove("detector");
        fields.remove("narrow_contrast_db");
    }
    let legacy_path = source.path().join("triage/schema-1.json");
    let legacy_bytes = serde_json::to_vec(&legacy).unwrap();
    fs::write(&legacy_path, &legacy_bytes).unwrap();
    let legacy_preview = preview_triage_follow_up(source.path(), &legacy_path, 160_000);
    assert!(
        legacy_preview.status.success(),
        "{}",
        String::from_utf8_lossy(&legacy_preview.stderr)
    );
    let legacy_preview: Value = serde_json::from_slice(&legacy_preview.stdout).unwrap();
    let mut expected = preview.clone();
    expected["source_triage_sha256"] = json!(format!("{:x}", Sha256::digest(legacy_bytes)));
    assert_eq!(legacy_preview, expected);

    let destination = tempfile::tempdir().unwrap();
    let output = run_sweep_on_antenna(
        destination.path(),
        ReceiverMode::Complete,
        &[
            "sweep",
            "--triage-report",
            report_path.to_str().unwrap(),
            "--dwell-ms",
            "1",
            "--max-iq-bytes",
            "160000",
        ],
        1,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let scan = destination.path().join("scan");
    session_log(&scan);
    assert_eq!(read_json(&scan.join("plan.json")), preview);
    let receipt = read_json(&scan.join("sweep.json"));
    assert_eq!(receipt["operation"], "targeted_rf_sweep");
    assert_eq!(
        receipt["source_triage_sha256"],
        preview["source_triage_sha256"]
    );
    assert_eq!(
        receipt["source_sweep_sha256"],
        preview["source_sweep_sha256"]
    );
    assert_eq!(receipt["antenna"], 1);
    assert_eq!(receipt["iq_bytes"], 160_000);
    let tunes = receipt["tunes"].as_array().unwrap();
    assert_eq!(tunes.len(), centers.len());
    for (index, (tune, center_hz)) in tunes.iter().zip(centers).enumerate() {
        assert_eq!(tune["requested_center_hz"], center_hz);
        assert_validated_tune(&scan.join(format!("tune-{:04}", index + 1)), center_hz, 1);
    }
}

#[test]
fn triage_follow_up_rejects_unusable_reports_before_capture() {
    let source = tempfile::tempdir().unwrap();
    let report = capture_triage_follow_up_source(source.path());
    let clips = report["clips"].as_array().unwrap();
    let index = clips
        .iter()
        .position(|clip| clip["waveform"]["status"] == "measured")
        .unwrap();
    let target = clips[index]["waveform"]["target_hz"].as_u64().unwrap();
    let mut inconsistent = report;
    inconsistent["clips"][index]["waveform"]["target_hz"] = json!(target + 1);
    let inconsistent_path = source.path().join("triage/inconsistent.json");
    serde_json::to_writer(File::create(&inconsistent_path).unwrap(), &inconsistent).unwrap();

    let skipped = triage_report(
        source.path(),
        "peak-only",
        &["--max-clips", "2", "--narrow-clips", "0"],
    );
    let clips = skipped["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 2);
    assert!(
        clips
            .iter()
            .all(|clip| clip["waveform"]["status"] == "skipped")
    );
    let destination = tempfile::tempdir().unwrap();
    for (path, diagnostic) in [
        (
            inconsistent_path,
            "measured waveform target is outside the usable probe geometry",
        ),
        (
            source.path().join("peak-only/triage.json"),
            "triage report has no measured narrow clips",
        ),
    ] {
        let rejected = run_sweep_on_antenna(
            destination.path(),
            ReceiverMode::Complete,
            &[
                "sweep",
                "--triage-report",
                path.to_str().unwrap(),
                "--dwell-ms",
                "1",
            ],
            1,
        );
        assert!(!rejected.status.success());
        let stderr = String::from_utf8_lossy(&rejected.stderr);
        assert!(stderr.contains(diagnostic), "{stderr}");
        assert!(!destination.path().join("scan").exists());
    }
}
