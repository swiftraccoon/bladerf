use super::*;

#[test]
fn band_dwell_sweep_packs_durations_and_preserves_minimums() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let mut args = vec![
        "sweep",
        "--band",
        "941143000:941301000",
        "--band",
        "1205700000:1206110000:1",
        "--band",
        "936002000:936048000:3",
        "--band",
        "941143000:941301000:2",
        "--band",
        "936002000:936048000:2",
        "--dwell-ms",
        "12",
        "--passes",
        "2",
        "--spectrum-output",
        "skip",
        "--max-iq-bytes",
        "2079999",
    ];
    let scan = workspace.join("scan");
    let output = run_sweep(workspace, ReceiverMode::Timed, &args);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("2080000"), "{stderr}");
    assert!(!scan.exists());

    *args.last_mut().unwrap() = "2080000";
    let output = run_sweep(workspace, ReceiverMode::Timed, &args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let plan = read_json(&scan.join("plan.json"));
    let bands = [
        (936_002_000, 936_048_000),
        (941_143_000, 941_301_000),
        (1_205_700_000, 1_206_110_000),
    ];
    let requested = json!(
        bands.map(|(lower_hz, upper_hz)| json!({"lower_hz": lower_hz, "upper_hz": upper_hz}))
    );
    let minimums = json!([
        {"lower_hz": bands[0].0, "upper_hz": bands[0].1, "minimum_dwell_ms": 3},
        {"lower_hz": bands[2].0, "upper_hz": bands[2].1, "minimum_dwell_ms": 1}
    ]);
    assert_eq!(plan["requested_bands"], requested);
    assert_eq!(plan["requested_band_dwells"], minimums);
    assert_eq!(plan["dwell_ms"], 12);
    assert_eq!(plan["planned_iq_bytes"], 2_080_000);
    let centers: [u64; 2] = serde_json::from_value(plan["centers_hz"].clone()).unwrap();
    let overrides = plan["dwell_ms_by_center"].as_object().unwrap();
    assert_eq!(overrides.len(), 1);
    assert_eq!(overrides[&centers[1].to_string()], 1);
    let log = session_log(&scan);
    let expected_override = format!("fixture dwells {}:1", centers[1]);
    assert!(log.lines().any(|line| line == expected_override));

    let series = read_json(&scan.join("sweep-series.json"));
    assert_eq!(series["iq_bytes"], 2_080_000);
    assert_eq!(series["dwells"], 4);
    for name in ["pass-0001", "pass-0002"] {
        let pass = scan.join(name);
        let receipt = read_json(&pass.join("sweep.json"));
        assert_eq!(receipt["dwell_ms"], 12);
        assert_eq!(receipt["iq_bytes"], 1_040_000);
        assert_eq!(receipt["requested_bands"], requested);
        assert_eq!(receipt["requested_band_dwells"], minimums);
        let tunes = receipt["tunes"].as_array().unwrap();
        assert_eq!(tunes.len(), 2);
        assert!(tunes[0].get("dwell_ms").is_none());
        assert_eq!(tunes[1]["dwell_ms"], 1);
        for (index, (tune, samples)) in tunes.iter().zip([240_000, 20_000]).enumerate() {
            assert_eq!(tune["requested_center_hz"], centers[index]);
            let path = pass.join(format!("tune-{:04}", index + 1));
            assert_eq!(
                read_json(&path.join("capture.json"))["num_samples"],
                samples
            );
            assert_eq!(
                fs::metadata(path.join("wideband.sc16q11")).unwrap().len(),
                4 * samples
            );
        }
    }

    let output = sweep_coverage(workspace, "scan", "band-dwell-coverage.json", &["--series"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let coverage = read_json(&workspace.join("band-dwell-coverage.json"));
    let rows = coverage["bands"].as_array().unwrap();
    assert_eq!(rows.len(), bands.len());
    for (row, ((lower, upper), covered_ms)) in rows.iter().zip(bands.into_iter().zip([24, 24, 2])) {
        assert_eq!(row["lower_hz"], lower);
        assert_eq!(row["upper_hz"], upper);
        assert_eq!(row["covered_dwells"], 2);
        assert_eq!(row["covered_time_ns"], covered_ms * 1_000_000);
    }

    // Leave IQ unchanged and make the remote band's claimed minimum too long.
    let path = scan.join("pass-0001/sweep.json");
    let mut defaulted = read_json(&path);
    let mut raised = defaulted.clone();
    raised["requested_band_dwells"][1]["minimum_dwell_ms"] = json!(2);
    defaulted
        .as_object_mut()
        .unwrap()
        .remove("requested_band_dwells");
    for (receipt, minimum) in [(raised, 2), (defaulted, 12)] {
        fs::write(&path, serde_json::to_vec_pretty(&receipt).unwrap()).unwrap();
        let output = sweep_coverage(workspace, "scan/pass-0001", "bad-minimum.json", &[]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(
            stderr.contains(&format!("1205700000..1206110000 Hz for {minimum} ms")),
            "{stderr}"
        );
        assert!(!workspace.join("bad-minimum.json").exists());
    }
}

#[test]
fn band_dwell_sweep_rejects_malformed_durations_and_excess_inputs_before_output() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    for invalid in [
        "936002000:936048000:",
        "936002000:936048000:0",
        "936002000:936048000:10001",
        "936002000:936048000:1.5",
        "936002000:936048000:2:3",
    ] {
        let output = run_sweep(
            workspace,
            ReceiverMode::Complete,
            &["sweep", "--band", invalid],
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(stderr.contains("--band"), "{stderr}");
        assert!(!workspace.join("scan").exists());
    }

    let mut args = vec!["sweep", "--dwell-ms", "1"];
    args.extend(["--band", "936002000:936048000:2"].repeat(33));
    let output = run_sweep(workspace, ReceiverMode::Complete, &args);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("32"), "{stderr}");
    assert!(!workspace.join("scan").exists());
}

#[test]
fn band_sweep_rejects_impossible_width_and_conflicting_inputs() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let output = run_sweep(
        workspace,
        ReceiverMode::Complete,
        &["sweep", "--band", "902000000:909899981", "--dwell-ms", "1"],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("band"), "{stderr}");
    assert!(!workspace.join("scan").exists());

    let conflicts: &[&[&str]] = &[
        &["--lower-hz", "902000000", "--upper-hz", "903000000"],
        &["--center-hz", "905000000"],
        &["--follow-up-plan", "missing.json"],
        &["--triage-report", "missing.json"],
        &["--series-triage-report", "missing.json"],
    ];
    for &conflict in conflicts {
        let mut arguments = vec!["sweep", "--band", "902000000:902012000", "--dwell-ms", "1"];
        arguments.extend_from_slice(conflict);
        let output = run_sweep(workspace, ReceiverMode::Complete, &arguments);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(stderr.contains("cannot be used with"), "{stderr}");
        assert!(!workspace.join("scan").exists());
    }
}

#[test]
fn mixed_dwell_sweep_records_sorted_schedule_and_replays_exact_extents() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let mut args = vec![
        "sweep",
        "--center-hz",
        "918000000",
        "--center-hz",
        "926000000",
        "--center-hz",
        "910000000",
        "--dwell-ms",
        "1",
        "--dwell-at",
        "918000000:3",
        "--dwell-at",
        "926000000:1",
        "--dwell-at",
        "910000000:2",
        "--passes",
        "2",
        "--spectrum-output",
        "skip",
        "--max-iq-bytes",
        "959999",
    ];
    let scan = workspace.join("scan");
    let over_budget = run_sweep(workspace, ReceiverMode::Timed, &args);
    let stderr = String::from_utf8_lossy(&over_budget.stderr);
    assert!(!over_budget.status.success());
    assert!(stderr.contains("960000"), "{stderr}");
    assert!(!scan.exists());

    *args.last_mut().unwrap() = "960000";
    let output = run_sweep(workspace, ReceiverMode::Timed, &args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = session_log(&scan);
    assert!(
        log.lines()
            .any(|line| line == "fixture centers 910000000 918000000 926000000")
    );
    assert!(
        log.lines()
            .any(|line| line == "fixture dwells 910000000:2 918000000:3")
    );
    assert!(
        log.lines()
            .any(|line| line == "fixture default duration 0.001")
    );

    let overrides = json!({"910000000": 2, "918000000": 3});
    let centers = [910_000_000, 918_000_000, 926_000_000];
    let plan = read_json(&scan.join("plan.json"));
    assert_eq!(plan["operation"], "targeted_rf_sweep_plan");
    assert_eq!(plan["centers_hz"], json!(centers));
    assert_eq!(plan["dwell_ms"], 1);
    assert_eq!(plan["samples_per_tune"], 20_000);
    assert_eq!(plan["dwell_ms_by_center"], overrides);
    assert_eq!(plan["planned_iq_bytes"], 960_000);
    let request = read_json(&scan.join("acquisition-request.json"));
    assert_eq!(request["samples_per_tune"], 20_000);
    assert_eq!(request["dwell_ms_by_center"], overrides);
    assert_eq!(request["tunes"], 6);

    let series = read_json(&scan.join("sweep-series.json"));
    assert_eq!(series["iq_bytes"], 960_000);
    assert_eq!(series["dwells"], 6);
    assert_eq!(series["capture_cadence"]["nominal_iq_seconds"], 0.012);
    for name in ["pass-0001", "pass-0002"] {
        let pass = scan.join(name);
        let receipt = read_json(&pass.join("sweep.json"));
        assert_eq!(receipt["dwell_ms"], 1);
        assert_eq!(receipt["iq_bytes"], 480_000);
        assert_eq!(receipt["capture_cadence"]["nominal_iq_seconds"], 0.006);
        let tunes = receipt["tunes"].as_array().unwrap();
        assert_eq!(tunes.len(), 3);
        for (index, ((tune, center), dwell_ms)) in
            tunes.iter().zip(centers).zip([2, 3, 1]).enumerate()
        {
            assert_eq!(tune["requested_center_hz"], center);
            assert_eq!(tune["observed_center_hz"], center + 7);
            if dwell_ms == 1 {
                assert!(tune.get("dwell_ms").is_none());
            } else {
                assert_eq!(tune["dwell_ms"], dwell_ms);
            }
            let path = pass.join(format!("tune-{:04}", index + 1));
            let samples = 20_000 * dwell_ms;
            assert_eq!(
                read_json(&path.join("request.json"))["samples_requested"],
                samples
            );
            assert_eq!(
                read_json(&path.join("capture.json"))["num_samples"],
                samples
            );
            assert_eq!(
                fs::metadata(path.join("wideband.sc16q11")).unwrap().len(),
                4 * samples
            );
        }
    }

    let coverage = sweep_coverage(
        workspace,
        "scan",
        "mixed-coverage.json",
        &[
            "--series",
            "--band",
            "920000000:920100000",
            "--min-dwell-ms",
            "2",
        ],
    );
    assert!(
        coverage.status.success(),
        "{}",
        String::from_utf8_lossy(&coverage.stderr)
    );
    let report = read_json(&workspace.join("mixed-coverage.json"));
    let band = &report["bands"][0];
    assert_eq!(band["covered_dwells"], 4);
    assert_eq!(band["qualifying_dwells"], 2);
    assert_eq!(band["covered_samples"], 160_000);
    assert_eq!(band["qualifying_samples"], 120_000);
    assert_eq!(band["longest_dwell_ns"], 3_000_000);
    assert_eq!(
        band["covered_host_read_gaps"],
        json!({"leading_ns": 2_000_000, "trailing_ns": 0, "longest_ns": 8_000_000,
            "between_count": 3, "between_p50_ns": 5_000_000, "between_p95_ns": 8_000_000})
    );
    assert_eq!(
        band["qualifying_host_read_gaps"],
        json!({"leading_ns": 2_000_000, "trailing_ns": 6_000_000, "longest_ns": 11_000_000,
            "between_count": 1, "between_p50_ns": 11_000_000, "between_p95_ns": 11_000_000})
    );
}

#[test]
fn mixed_dwell_sweep_rejects_invalid_overrides_before_output() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    for (extra, frequency) in [
        (
            &["--dwell-at", "910000000:1", "--dwell-at", "910000000:2"][..],
            "910000000",
        ),
        (&["--dwell-at", "918000000:2"][..], "918000000"),
    ] {
        let mut args = vec!["sweep", "--center-hz", "910000000", "--dwell-ms", "1"];
        args.extend_from_slice(extra);
        let output = run_sweep(workspace, ReceiverMode::Complete, &args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(stderr.contains(frequency), "{stderr}");
        assert!(!workspace.join("scan").exists());
    }

    let output = run_sweep(
        workspace,
        ReceiverMode::Complete,
        &[
            "sweep",
            "--band",
            "910000000:910100000",
            "--dwell-at",
            "910000000:2",
        ],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("--center-hz"), "{stderr}");
    assert!(!workspace.join("scan").exists());
}
