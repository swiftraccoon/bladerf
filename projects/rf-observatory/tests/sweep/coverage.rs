use super::*;

#[test]
fn band_sweep_packs_requests_and_preserves_series_coverage() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let mut arguments = vec![
        "sweep",
        "--band",
        "1089000000:1096899980",
        "--band",
        "909880000:909899980",
        "--band",
        "902000000:902012000",
        "--band",
        "902000000:902012000",
        "--dwell-ms",
        "1",
        "--passes",
        "2",
        "--max-iq-bytes",
        "319999",
    ];
    let rejected = run_sweep(workspace, ReceiverMode::Timed, &arguments);
    let stderr = String::from_utf8_lossy(&rejected.stderr);
    assert!(!rejected.status.success());
    assert!(stderr.contains("320000"), "{stderr}");
    let scan = workspace.join("scan");
    assert!(!scan.exists());

    *arguments.last_mut().unwrap() = "320000";
    let capture = run_sweep(workspace, ReceiverMode::Timed, &arguments);
    assert!(
        capture.status.success(),
        "{}",
        String::from_utf8_lossy(&capture.stderr)
    );
    session_log(&scan);
    let plan = read_json(&scan.join("plan.json"));
    let bands = [
        (902_000_000, 902_012_000),
        (909_880_000, 909_899_980),
        (1_089_000_000, 1_096_899_980),
    ];
    let requested_bands = json!(
        bands.map(|(lower_hz, upper_hz)| json!({"lower_hz": lower_hz, "upper_hz": upper_hz}))
    );
    assert_eq!(plan["operation"], "targeted_rf_sweep_plan");
    assert_eq!(plan["requested_bands"], requested_bands);
    assert_eq!(plan["planned_iq_bytes"], 320_000);
    let centers: [u64; 2] = serde_json::from_value(plan["centers_hz"].clone()).unwrap();
    // Check both endpoints of the allowed readback error.
    for ((lower, upper), center) in bands.into_iter().zip([centers[0], centers[0], centers[1]]) {
        for observed in [center - 10, center + 10] {
            let fits_lower = lower >= observed - 8_000_000 && upper <= observed - 100_000;
            let fits_upper = lower >= observed + 100_000 && upper <= observed + 8_000_000;
            assert!(
                fits_lower || fits_upper,
                "{lower}..{upper} Hz misses {observed} Hz tune"
            );
        }
    }
    for pass in ["pass-0001", "pass-0002"] {
        let pass = scan.join(pass);
        let receipt = read_json(&pass.join("sweep.json"));
        assert_eq!(receipt["operation"], "targeted_rf_sweep");
        assert_eq!(receipt["requested_bands"], requested_bands);
        for (index, center) in centers.into_iter().enumerate() {
            let tune_name = format!("tune-{:04}", index + 1);
            assert_eq!(receipt["tunes"][index]["observed_center_hz"], center + 7);
            assert_validated_tune(&pass.join(tune_name), center, 2);
        }
    }

    let output = sweep_coverage(workspace, "scan", "coverage.json", &["--series"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = read_json(&workspace.join("coverage.json"));
    let rows = report["bands"].as_array().unwrap();
    assert_eq!(rows.len(), bands.len());
    for (row, (lower, upper)) in rows.iter().zip(bands) {
        assert_eq!(row["lower_hz"], lower);
        assert_eq!(row["upper_hz"], upper);
        assert_eq!(row["covered_dwells"], 2);
        assert_eq!(row["covered_time_ns"], 2_000_000);
        assert_eq!(row["passes_with_coverage"], 2);
    }

    let output = sweep_coverage(
        workspace,
        "scan",
        "explicit.json",
        &["--series", "--band", "935000000:935025000"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = read_json(&workspace.join("explicit.json"));
    assert_eq!(report["bands"].as_array().unwrap().len(), 1);
    assert_eq!(report["bands"][0]["lower_hz"], 935_000_000);
    assert_eq!(report["bands"][0]["covered_dwells"], 0);

    // Replay the pass alone to test its coverage claim independently of the series hash.
    let path = scan.join("pass-0001/sweep.json");
    let mut receipt = read_json(&path);
    receipt["requested_bands"]
        .as_array_mut()
        .unwrap()
        .insert(2, json!({"lower_hz": 935_000_000, "upper_hz": 935_025_000}));
    fs::write(path, serde_json::to_vec_pretty(&receipt).unwrap()).unwrap();
    let output = sweep_coverage(workspace, "scan/pass-0001", "tampered.json", &[]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("no single dwell covers"), "{stderr}");
    assert!(!workspace.join("tampered.json").exists());
}

#[test]
fn priority_sweep_preserves_background_and_reduces_qualifying_host_gaps() {
    let background = [909_999_990, 917_799_990, 933_799_970];
    let mut longest_gaps = Vec::new();
    for (revisit_every, visits_per_pass, exact_budget) in [(1, 6, "1920000"), (3, 4, "960000")] {
        let directory = tempfile::tempdir().unwrap();
        let workspace = directory.path();
        let scan = workspace.join("scan");
        let interval = revisit_every.to_string();
        let mut arguments = SWEEP_ARGS.to_vec();
        arguments.extend_from_slice(PRIORITY_ARGUMENTS);
        arguments.extend(["--revisit-every", &interval, "--max-iq-bytes", exact_budget]);
        let capture = run_sweep(workspace, ReceiverMode::Timed, &arguments);
        assert!(
            capture.status.success(),
            "{}",
            String::from_utf8_lossy(&capture.stderr)
        );

        let plan = read_json(&scan.join("plan.json"));
        let priority = plan["priority"]["centers_hz"].as_array().unwrap();
        assert_eq!(priority.len(), 1);
        let center = priority[0].as_u64().unwrap();
        assert_eq!(plan["priority"]["revisit_every"], revisit_every);
        assert_eq!(
            plan["centers_hz"],
            json!([background[0], background[1], background[2], center])
        );
        assert_eq!(plan["dwell_ms_by_center"], json!({(center.to_string()): 3}));
        let expected_visits: Vec<_> = background
            .chunks(revisit_every)
            .flat_map(|chunk| std::iter::once(center).chain(chunk.iter().copied()))
            .collect();
        assert_eq!(expected_visits.len(), visits_per_pass);
        let visit_order = json!(expected_visits);
        assert_eq!(plan["visit_centers_hz"], visit_order);
        assert_eq!(
            plan["planned_iq_bytes"],
            exact_budget.parse::<u64>().unwrap()
        );

        let log = session_log(&scan);
        let visits = log
            .lines()
            .find_map(|line| line.strip_prefix("fixture visits "))
            .unwrap()
            .split_whitespace()
            .map(|center| center.parse::<u64>().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(visits, expected_visits);
        let request = read_json(&scan.join("acquisition-request.json"));
        assert_eq!(request["visit_centers_hz"], visit_order);
        assert_eq!(request["tunes"], 2 * visits_per_pass);
        let series = read_json(&scan.join("sweep-series.json"));
        assert_eq!(series["visit_centers_hz"], visit_order);
        assert_eq!(series["dwells"], request["tunes"]);
        assert_eq!(series["iq_bytes"], plan["planned_iq_bytes"]);

        for name in ["pass-0001", "pass-0002"] {
            let pass = scan.join(name);
            let receipt = read_json(&pass.join("sweep.json"));
            assert_eq!(receipt["operation"], "sequential_rf_sweep");
            assert_eq!(receipt["visit_centers_hz"], visit_order);
            let tunes = receipt["tunes"].as_array().unwrap();
            assert_eq!(tunes.len(), visits_per_pass);
            for (tune, &expected_center) in tunes.iter().zip(&expected_visits) {
                assert_eq!(tune["requested_center_hz"], expected_center);
                let directory = tune["directory"].as_str().unwrap();
                let bytes = fs::metadata(pass.join(directory).join("wideband.sc16q11"))
                    .unwrap()
                    .len();
                assert_eq!(
                    bytes,
                    if expected_center == center {
                        240_000
                    } else {
                        80_000
                    }
                );
            }
        }

        let output = sweep_coverage(
            workspace,
            "scan",
            "coverage.json",
            &["--series", "--band", PRIORITY_BAND, "--min-dwell-ms", "3"],
        );
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let coverage = read_json(&workspace.join("coverage.json"));
        let band = &coverage["bands"][0];
        assert_eq!(
            band["qualifying_dwells"],
            2 * (visits_per_pass - background.len())
        );
        assert_eq!(band["covered_dwells"], band["qualifying_dwells"]);
        assert_eq!(band["longest_dwell_ns"], 3_000_000);
        longest_gaps.push(
            band["qualifying_host_read_gaps"]["longest_ns"]
                .as_u64()
                .unwrap(),
        );
    }
    assert_eq!(longest_gaps, [3_000_000, 7_000_000]);
}

#[test]
fn priority_sweep_rejects_excess_iq_and_inconsistent_saved_visits() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let scan = workspace.join("scan");
    let mut arguments = SWEEP_ARGS.to_vec();
    arguments.extend_from_slice(PRIORITY_ARGUMENTS);
    arguments.extend(["--revisit-every", "1", "--max-iq-bytes", "1919999"]);
    let output = run_sweep(workspace, ReceiverMode::Timed, &arguments);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("1920000"), "{stderr}");
    assert!(!scan.exists());

    *arguments.last_mut().unwrap() = "1920000";
    let capture = run_sweep(workspace, ReceiverMode::Timed, &arguments);
    assert!(
        capture.status.success(),
        "{}",
        String::from_utf8_lossy(&capture.stderr)
    );

    let pass_path = scan.join("pass-0001/sweep.json");
    let mut wrong_visit = read_json(&pass_path);
    let mut missing_order = wrong_visit.clone();
    missing_order
        .as_object_mut()
        .unwrap()
        .remove("visit_centers_hz");
    wrong_visit["visit_centers_hz"]
        .as_array_mut()
        .unwrap()
        .swap(0, 1);
    for (receipt, message) in [
        (wrong_visit, "visit order"),
        (missing_order, "strictly increasing"),
    ] {
        fs::write(&pass_path, serde_json::to_vec(&receipt).unwrap()).unwrap();
        let output = sweep_coverage(
            workspace,
            "scan/pass-0001",
            "bad-order.json",
            &["--band", PRIORITY_BAND],
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(stderr.contains(message), "{stderr}");
        assert!(!workspace.join("bad-order.json").exists());
    }
}
