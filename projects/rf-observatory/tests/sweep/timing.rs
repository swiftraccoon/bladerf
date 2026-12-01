use super::*;

#[test]
fn completed_timed_sweep_binds_native_timing_to_its_terminal_report() {
    let directory = tempfile::tempdir().unwrap();
    let output = run_sweep(
        directory.path(),
        ReceiverMode::Timed,
        &[
            "sweep",
            "--center-hz",
            "902000000",
            "--center-hz",
            "919000000",
            "--center-hz",
            "927000000",
            "--dwell-ms",
            "1",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let destination = directory.path().join("scan");
    let timing = fs::read(destination.join("acquisition-timing.json")).unwrap();
    let report = read_json(&destination.join("sweep.json"));
    let cadence = &report["capture_cadence"];
    assert_eq!(cadence["nominal_iq_seconds"], 0.003);
    let native = &cadence["native"];
    assert_eq!(native["sha256"], format!("{:x}", Sha256::digest(timing)));
    assert_eq!(native["native_elapsed_ns"], 7_400_000);
    assert_eq!(native["device_open_setup_ns"], 200_000);
    assert_eq!(native["before_first_dwell_ns"], 300_000);
    assert_eq!(native["after_last_publish_ns"], 200_000);
    assert_eq!(
        native["host_read_start_spacing_ns"],
        json!({"min": 2_000_000, "median": 2_500_000, "max": 3_000_000})
    );
    assert_eq!(
        native["phase_totals_ns"],
        json!({
            "retune_and_gain": 300_000,
            "file_preparation": 300_000,
            "stream_setup_and_pre_activation_readback": 300_000,
            "activation_and_final_readback": 300_000,
            "read_and_write": 3_000_000,
            "stream_shutdown": 450_000,
            "publication": 450_000,
            "between_dwells": 1_600_000,
        })
    );

    let output = sweep_coverage(
        directory.path(),
        "scan",
        "coverage.json",
        &[
            "--band",
            "900000000:900100000",
            "--band",
            "930000000:930100000",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = read_json(&directory.path().join("coverage.json"));
    let bands = report["bands"].as_array().unwrap();
    assert_eq!(
        bands[0]["qualifying_host_read_gaps"],
        json!({"leading_ns": 0, "trailing_ns": 5_000_000, "longest_ns": 5_000_000, "between_count": 0})
    );
    assert_eq!(
        bands[1]["qualifying_host_read_gaps"],
        json!({"leading_ns": 5_000_000, "trailing_ns": 0, "longest_ns": 5_000_000, "between_count": 0})
    );
}

#[test]
fn checked_sweep_rejects_rx2_before_starting_acquisition() {
    let directory = tempfile::tempdir().unwrap();
    let mut arguments = SWEEP_ARGS.to_vec();
    arguments.push("--check-continuity");
    let output = run_sweep(directory.path(), ReceiverMode::Complete, &arguments);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        stderr.contains("--check-continuity") && stderr.contains("RX1"),
        "{stderr}"
    );
    assert!(!directory.path().join("scan").exists());
}

#[test]
#[cfg_attr(
    not(all(target_os = "linux", target_env = "gnu")),
    ignore = "checked capture requires Linux GNU"
)]
fn checked_sweep_requires_valid_proof_from_a_successful_receiver() {
    for (mode, expected_error) in [
        (ReceiverMode::Complete, "continuity request"),
        (ReceiverMode::InvalidSampleTiming, "sample timing extent"),
        (
            ReceiverMode::WrongFpgaVersion,
            "checked FPGA version of 0.16.0",
        ),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let mut arguments = SWEEP_ARGS.to_vec();
        arguments.extend(["--check-continuity", "--spectrum-output", "skip"]);
        let output = run_sweep_on_antenna(directory.path(), mode, &arguments, 1);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(stderr.contains(expected_error), "{stderr}");
        let scan = directory.path().join("scan");
        assert!(session_log(&scan).contains("fixture received --check-continuity"));
        let tune = scan.join("tune-0001");
        assert_eq!(
            fs::metadata(tune.join("wideband.sc16q11")).unwrap().len(),
            80_000
        );
        assert!(tune.join("wideband.sc16q11.json").is_file());
        assert!(!tune.join("capture.json").exists());
        assert!(!scan.join("sweep.json").exists());
    }
}

fn capture_checked_series(workspace: &Path) {
    let mut arguments = SERIES_ARGS.to_vec();
    arguments.extend(["--check-continuity", "--spectrum-output", "skip"]);
    let output = run_sweep_on_antenna(workspace, ReceiverMode::Checked, &arguments, 1);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[cfg_attr(
    not(all(target_os = "linux", target_env = "gnu")),
    ignore = "checked capture requires Linux GNU"
)]
fn checked_series_publishes_and_replays_per_dwell_sample_timing() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    capture_checked_series(workspace);
    let scan = workspace.join("scan");
    assert!(session_log(&scan).contains("fixture received --check-continuity"));
    for name in ["plan.json", "acquisition-request.json", "sweep-series.json"] {
        assert_eq!(read_json(&scan.join(name))["check_continuity"], true);
    }
    let series = read_json(&scan.join("sweep-series.json"));
    for (pass_index, pass) in series["passes"].as_array().unwrap().iter().enumerate() {
        let pass = scan.join(pass["directory"].as_str().unwrap());
        let receipt = read_json(&pass.join("sweep.json"));
        assert_eq!(receipt["check_continuity"], true);
        for (tune_index, tune) in receipt["tunes"].as_array().unwrap().iter().enumerate() {
            let tune_directory = pass.join(tune["directory"].as_str().unwrap());
            let first_ns = 50_000_000 * pass_index + 20_000_000 * tune_index;
            let proof = json!({
                "first_sample_ns": first_ns,
                "end_sample_exclusive_ns": first_ns + 1_000_000,
                "witness_samples": 2048,
            });
            assert_eq!(tune["sample_timing"], proof);
            for name in ["wideband.sc16q11.json", "capture.json"] {
                let metadata = read_json(&tune_directory.join(name));
                assert_eq!(metadata["sample_timing"], proof);
                assert_eq!(metadata["fpga_version"], "0.16.0");
                assert_eq!(metadata["required_fpga_version"], "0.16.0");
            }
        }
    }

    let output = sweep_coverage(
        workspace,
        "scan",
        "coverage.json",
        &["--series", "--band", "911000000:912000000"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = read_json(&workspace.join("coverage.json"));
    assert_eq!(report["sample_continuity_checked"], true);
    assert_eq!(report["dwell_count"], 6);
    assert_eq!(report["bands"][0]["covered_samples"], 120_000);
}

#[test]
#[cfg_attr(
    not(all(target_os = "linux", target_env = "gnu")),
    ignore = "checked capture requires Linux GNU"
)]
fn checked_archive_rejects_missing_inconsistent_or_changed_sample_timing() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    capture_checked_series(workspace);
    let scan = workspace.join("scan");
    let series_path = scan.join("sweep-series.json");
    let mut series = read_json(&series_path);
    series.as_object_mut().unwrap().remove("check_continuity");
    fs::write(series_path, serde_json::to_vec(&series).unwrap()).unwrap();
    let output = sweep_coverage(
        workspace,
        "scan",
        "invalid.json",
        &["--series", "--band", "911000000:912000000"],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("continuity policy"), "{stderr}");
    assert!(!workspace.join("invalid.json").exists());

    let pass = scan.join("pass-0001");
    let path = pass.join("tune-0001/wideband.sc16q11.json");
    let original = fs::read(&path).unwrap();
    let mut metadata: Value = serde_json::from_slice(&original).unwrap();
    metadata.as_object_mut().unwrap().remove("sample_timing");
    let missing = metadata.clone();
    metadata["sample_timing"] = json!({
        "first_sample_ns": 50,
        "end_sample_exclusive_ns": 1_000_050,
        "witness_samples": 2048,
    });
    for changed in [missing, metadata] {
        fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
        let output = sweep_coverage(
            workspace,
            "scan/pass-0001",
            "invalid.json",
            &["--band", "911000000:912000000"],
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(stderr.contains("sample timing"), "{stderr}");
        assert!(!workspace.join("invalid.json").exists());
    }
    fs::write(path, original).unwrap();

    let receipt_path = pass.join("sweep.json");
    let mut receipt = read_json(&receipt_path);
    receipt["tunes"][0]
        .as_object_mut()
        .unwrap()
        .remove("sample_timing");
    fs::write(receipt_path, serde_json::to_vec(&receipt).unwrap()).unwrap();
    let output = sweep_coverage(
        workspace,
        "scan/pass-0001",
        "invalid.json",
        &["--band", "911000000:912000000"],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("sample timing"), "{stderr}");
    assert!(!workspace.join("invalid.json").exists());
}

#[test]
fn sweep_coverage_counts_exact_readback_bounds_without_native_timing() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let capture = run_sweep(
        workspace,
        ReceiverMode::Complete,
        &[
            "sweep",
            "--center-hz",
            "910000000",
            "--dwell-ms",
            "1",
            "--spectrum-output",
            "skip",
        ],
    );
    assert!(
        capture.status.success(),
        "{}",
        String::from_utf8_lossy(&capture.stderr)
    );
    let output = sweep_coverage(
        workspace,
        "scan",
        "coverage.json",
        &[
            "--band",
            "910100007:918000007",
            "--band",
            "909900007:910100007",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = read_json(&workspace.join("coverage.json"));
    let receipt = fs::read(workspace.join("scan/sweep.json")).unwrap();
    assert_eq!(
        report["source_capture_sha256"],
        format!("{:x}", Sha256::digest(receipt))
    );
    assert!(report.get("source_timing_sha256").is_none());
    assert!(report.get("host_read_window").is_none());
    assert!(report.get("sample_continuity_checked").is_none());
    assert_eq!(report["pass_count"], 1);
    assert_eq!(report["dwell_count"], 1);
    assert_eq!(report["sample_rate_hz"], 20_000_000);
    assert_eq!(report["minimum_dwell_ms"], 1);
    assert!(report.get("frequency_map").is_none());
    assert_eq!(
        report["bands"],
        json!([
            {
                "lower_hz": 909_900_007,
                "upper_hz": 910_100_007,
                "covered_dwells": 0,
                "qualifying_dwells": 0,
                "covered_samples": 0,
                "qualifying_samples": 0,
                "covered_time_ns": 0,
                "qualifying_time_ns": 0,
                "longest_dwell_ns": 0,
                "passes_with_coverage": 0
            },
            {
                "lower_hz": 910_100_007,
                "upper_hz": 918_000_007,
                "covered_dwells": 1,
                "qualifying_dwells": 1,
                "covered_samples": 20_000,
                "qualifying_samples": 20_000,
                "covered_time_ns": 1_000_000,
                "qualifying_time_ns": 1_000_000,
                "longest_dwell_ns": 1_000_000,
                "passes_with_coverage": 1
            }
        ])
    );
}

#[test]
fn sweep_coverage_uses_covering_dwells_and_bound_series_timing() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let capture = run_sweep(
        workspace,
        ReceiverMode::Timed,
        &[
            "sweep",
            "--center-hz",
            "910000000",
            "--center-hz",
            "917800000",
            "--dwell-ms",
            "1",
            "--passes",
            "3",
            "--spectrum-output",
            "skip",
        ],
    );
    assert!(
        capture.status.success(),
        "{}",
        String::from_utf8_lossy(&capture.stderr)
    );
    let arguments = [
        "--series",
        "--band",
        "919000007:920000007",
        "--band",
        "912000007:916000007",
        "--band",
        "909850007:918000007",
        "--min-dwell-ms",
        "2",
    ];
    let output = sweep_coverage(workspace, "scan", "coverage.json", &arguments);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = read_json(&workspace.join("coverage.json"));
    let receipt = fs::read(workspace.join("scan/sweep-series.json")).unwrap();
    let timing_path = workspace.join("scan/acquisition-timing.json");
    let mut timing = fs::read(&timing_path).unwrap();
    assert_eq!(
        report["source_capture_sha256"],
        format!("{:x}", Sha256::digest(receipt))
    );
    assert_eq!(
        report["source_timing_sha256"],
        format!("{:x}", Sha256::digest(&timing))
    );
    assert_eq!(
        report["host_read_window"],
        json!({"started_ns": 900_000, "finished_ns": 21_900_000})
    );
    assert_eq!(report["pass_count"], 3);
    assert_eq!(report["dwell_count"], 6);
    assert_eq!(report["minimum_dwell_ms"], 2);
    let bands = report["bands"].as_array().unwrap();
    assert_eq!(bands.len(), 3);
    // The union across both centers spans this band, but no single dwell does.
    assert_eq!(bands[0]["lower_hz"], 909_850_007);
    assert_eq!(bands[0]["covered_dwells"], 0);
    assert!(bands[0].get("longest_host_read_gap_ns").is_none());
    let full_window_gap = json!({"longest_ns": 21_000_000, "between_count": 0});
    assert_eq!(bands[0]["covered_host_read_gaps"], full_window_gap);
    assert_eq!(bands[0]["qualifying_host_read_gaps"], full_window_gap);
    assert_eq!(bands[1]["lower_hz"], 912_000_007);
    assert_eq!(bands[1]["covered_dwells"], 6);
    assert_eq!(bands[1]["covered_samples"], 120_000);
    assert_eq!(bands[1]["covered_time_ns"], 6_000_000);
    assert_eq!(bands[1]["qualifying_dwells"], 0);
    assert_eq!(bands[1]["qualifying_samples"], 0);
    assert_eq!(bands[1]["qualifying_time_ns"], 0);
    assert_eq!(bands[1]["longest_dwell_ns"], 1_000_000);
    assert_eq!(bands[1]["passes_with_coverage"], 3);
    assert_eq!(bands[1]["longest_host_read_gap_ns"], 5_000_000);
    assert_eq!(
        bands[1]["covered_host_read_gaps"],
        json!({"leading_ns": 0, "trailing_ns": 0, "longest_ns": 5_000_000,
            "between_count": 5, "between_p50_ns": 3_000_000, "between_p95_ns": 5_000_000})
    );
    assert_eq!(bands[1]["qualifying_host_read_gaps"], full_window_gap);
    assert_eq!(bands[2]["lower_hz"], 919_000_007);
    assert_eq!(bands[2]["covered_dwells"], 3);
    assert_eq!(bands[2]["passes_with_coverage"], 3);
    assert_eq!(bands[2]["longest_host_read_gap_ns"], 10_000_000);
    assert_eq!(
        bands[2]["covered_host_read_gaps"],
        json!({"leading_ns": 2_000_000, "trailing_ns": 0, "longest_ns": 10_000_000,
            "between_count": 2, "between_p50_ns": 6_000_000, "between_p95_ns": 10_000_000})
    );

    let map_arguments = [
        "--series",
        "--frequency-map",
        "--range-hz",
        "901900007:925900007",
        "--min-dwell-ms",
        "2",
    ];
    for (arguments, diagnostic) in [
        (&["--series", "--frequency-map"][..], "--range-hz"),
        (
            &[
                "--series",
                "--frequency-map",
                "--band",
                "910000000:912000000",
            ][..],
            "--band",
        ),
    ] {
        let rejected = sweep_coverage(workspace, "scan", "map.json", arguments);
        let stderr = String::from_utf8_lossy(&rejected.stderr);
        assert!(!rejected.status.success(), "{arguments:?}");
        assert!(stderr.contains(diagnostic), "{stderr}");
        assert!(!workspace.join("map.json").exists());
    }
    let measured = sweep_coverage(workspace, "scan", "map.json", &map_arguments);
    assert!(
        measured.status.success(),
        "{}",
        String::from_utf8_lossy(&measured.stderr)
    );
    let measured = read_json(&workspace.join("map.json"));
    assert_eq!(
        measured["source_timing_sha256"],
        report["source_timing_sha256"]
    );
    assert_eq!(measured["host_read_window"], report["host_read_window"]);
    let map = &measured["frequency_map"];
    assert_eq!(map["lower_hz"], 901_900_007);
    assert_eq!(map["upper_hz"], 925_900_007);
    assert_eq!(map["covered_bandwidth_hz"], 23_800_000);
    assert_eq!(map["qualifying_bandwidth_hz"], 0);
    let regions = map["regions"].as_array().unwrap();
    let edges = [
        901_900_007,
        902_000_007,
        909_800_007,
        909_900_007,
        910_100_007,
        917_700_007,
        917_900_007,
        918_000_007,
        925_800_007,
        925_900_007,
    ];
    assert_eq!(regions.len(), edges.len() - 1);
    for ((region, bounds), count) in regions
        .iter()
        .zip(edges.windows(2))
        .zip([0, 3, 6, 3, 6, 3, 6, 3, 0])
    {
        assert_eq!(region["lower_hz"], bounds[0]);
        assert_eq!(region["upper_hz"], bounds[1]);
        assert_eq!(region["covered_dwells"], count);
        assert_eq!(region["covered_time_ns"], count * 1_000_000);
        assert_eq!(region["qualifying_dwells"], 0);
        assert_eq!(region["qualifying_host_read_gaps"], full_window_gap);
    }
    assert_eq!(regions[0]["covered_host_read_gaps"], full_window_gap);
    assert_eq!(
        regions[4]["covered_host_read_gaps"],
        bands[1]["covered_host_read_gaps"]
    );
    assert_eq!(
        regions[7]["covered_host_read_gaps"],
        bands[2]["covered_host_read_gaps"]
    );

    // Whitespace preserves the JSON document and still changes the bound digest.
    timing.push(b' ');
    fs::write(timing_path, timing).unwrap();
    for arguments in [&arguments[..], &map_arguments[..]] {
        let output = sweep_coverage(workspace, "scan", "tampered.json", arguments);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(stderr.contains("timing"), "{stderr}");
        assert!(!workspace.join("tampered.json").exists());
    }
}

#[test]
fn invalid_native_timing_retains_iq_without_a_terminal_report() {
    for mode in [
        ReceiverMode::MisorderedTiming,
        ReceiverMode::MalformedTiming,
    ] {
        let directory = tempfile::tempdir().unwrap();
        let output = run_sweep(directory.path(), mode, SWEEP_ARGS);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(stderr.contains("timing"), "{stderr}");
        let destination = directory.path().join("scan");
        let plan = read_json(&destination.join("plan.json"));
        let tune_count = plan["centers_hz"].as_array().unwrap().len();
        for index in 0..tune_count {
            let tune = destination.join(format!("tune-{:04}", index + 1));
            assert_eq!(
                fs::metadata(tune.join("wideband.sc16q11")).unwrap().len(),
                80_000
            );
            assert!(tune.join("wideband.sc16q11.json").is_file());
        }
        assert!(destination.join("acquisition-timing.json").is_file());
        assert!(!destination.join("sweep.json").exists());
    }
}

#[test]
fn repeated_sweep_preserves_complete_passes_without_valid_timing() {
    for mode in [ReceiverMode::Complete, ReceiverMode::MalformedTiming] {
        let directory = tempfile::tempdir().unwrap();
        let output = run_sweep(directory.path(), mode, SERIES_ARGS);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(stderr.contains("timing"), "{stderr}");
        let destination = directory.path().join("scan");
        assert!(!destination.join("sweep-series.json").exists());
        for pass in 1..=3 {
            let path = destination.join(format!("pass-{pass:04}/sweep.json"));
            let receipt = read_json(&path);
            assert_eq!(receipt["iq_bytes"], 160_000);
            assert!(receipt["capture_cadence"].get("native").is_none());
            assert!(receipt.get("acquisition_elapsed_seconds").is_none());
        }
    }
}
