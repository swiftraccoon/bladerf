use super::*;

#[test]
fn spectrum_output_modes_preserve_capture_evidence_across_passes() {
    for passes in ["1", "2"] {
        let roots = ["full", "summary", "skip"].map(|mode| {
            let workspace = tempfile::tempdir().unwrap();
            let mut args = SWEEP_ARGS.to_vec();
            args.extend(["--passes", passes, "--spectrum-output", mode]);
            let output = run_sweep(workspace.path(), ReceiverMode::Timed, &args);
            assert!(
                output.status.success(),
                "{mode} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            workspace
        });
        let scans = roots.each_ref().map(|root| root.path().join("scan"));
        let plans = scans
            .each_ref()
            .map(|scan| read_json(&scan.join("plan.json")));
        assert_eq!(plans[0], plans[1]);
        assert_eq!(plans[0], plans[2]);

        if passes == "1" {
            compare_spectrum_modes(&scans);
        } else {
            for (scan, mode) in scans
                .iter()
                .zip([Value::Null, "summary".into(), "skip".into()])
            {
                assert_eq!(
                    read_json(&scan.join("sweep-series.json"))["spectrum_output"],
                    mode
                );
            }
            for pass in ["pass-0001", "pass-0002"] {
                let directories = scans.each_ref().map(|scan| scan.join(pass));
                compare_spectrum_modes(&directories);
            }
            let output = triage_series(roots[2].path(), "triage", &[]);
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

fn compare_spectrum_modes(directories: &[PathBuf; 3]) {
    let [mut full, summary, skip] = directories
        .each_ref()
        .map(|dir| read_json(&dir.join("sweep.json")));
    assert!(full.get("spectrum_output").is_none());
    assert_eq!(summary["spectrum_output"], "summary");
    assert_eq!(skip["spectrum_output"], "skip");
    assert_eq!(full["tunes"], summary["tunes"]);

    for tune in full["tunes"].as_array_mut().unwrap() {
        let name = tune["directory"].as_str().unwrap();
        let [full, summary, skip] = directories.each_ref().map(|path| path.join(name));
        assert!(full.join("spectrum.json").is_file());
        assert!(!summary.join("spectrum.json").exists());
        assert!(!skip.join("spectrum.json").exists());
        for file in [
            "wideband.sc16q11",
            "wideband.sc16q11.json",
            "capture.json",
            "request.json",
        ] {
            let expected = fs::read(full.join(file)).unwrap();
            assert_eq!(fs::read(summary.join(file)).unwrap(), expected);
            assert_eq!(fs::read(skip.join(file)).unwrap(), expected);
        }
        let tune = tune.as_object_mut().unwrap();
        assert!(tune.remove("spectrum_windows").is_some());
        assert!(tune.remove("activity_regions").is_some());
    }
    assert_eq!(full["tunes"], skip["tunes"]);
}

#[test]
fn plan_only_succeeds_outside_a_workspace_without_writing_files() {
    let directory = tempfile::tempdir().unwrap();
    for check_continuity in [false, true] {
        let mut command = Command::new(BINARY);
        command
            .current_dir(directory.path())
            .args(SWEEP_ARGS)
            .arg("--plan-only");
        if check_continuity {
            command.arg("--check-continuity");
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(plan["centers_hz"].as_array().unwrap().len() > 1);
        assert_eq!(
            plan.get("check_continuity"),
            check_continuity.then_some(&Value::Bool(true))
        );
    }
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn completed_sweep_publishes_all_tunes_and_the_terminal_report() {
    let directory = tempfile::tempdir().unwrap();
    let output = run_sweep(directory.path(), ReceiverMode::Complete, SWEEP_ARGS);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let destination = directory.path().join("scan");
    assert!(!session_log(&destination).contains("--check-continuity"));
    let plan = read_json(&destination.join("plan.json"));
    let centers = plan["centers_hz"].as_array().unwrap();
    assert!(centers.len() > 1);
    let report = read_json(&destination.join("sweep.json"));
    assert_eq!(report["operation"], "sequential_rf_sweep");
    assert!(report.get("check_continuity").is_none());
    assert!(report["acquisition_elapsed_seconds"].as_f64().unwrap() > 0.0);
    assert!(report["analysis_elapsed_seconds"].as_f64().unwrap() > 0.0);
    assert_eq!(
        report["capture_cadence"]["nominal_iq_seconds"],
        centers.len() as f64 / 1_000.0
    );
    assert!(report["capture_cadence"].get("native").is_none());
    assert!(!destination.join("acquisition-timing.json").exists());
    assert!(!destination.join("sweep-series.json").exists());
    assert!(!destination.join("pass-0001").exists());
    let tunes = report["tunes"].as_array().unwrap();
    assert_eq!(tunes.len(), centers.len());
    for (index, (tune, center)) in tunes.iter().zip(centers).enumerate() {
        let center = center.as_u64().unwrap();
        let name = format!("tune-{:04}", index + 1);
        assert_eq!(tune["directory"], name);
        assert_eq!(tune["observed_center_hz"], center + 7);
        assert_validated_tune(&destination.join(name), center, 2);
    }
    let coverage = sweep_coverage(directory.path(), "scan", "map.json", &["--frequency-map"]);
    assert!(
        coverage.status.success(),
        "{}",
        String::from_utf8_lossy(&coverage.stderr)
    );
    let coverage = read_json(&directory.path().join("map.json"));
    let map = &coverage["frequency_map"];
    assert_eq!(map["lower_hz"], 902_000_000);
    assert_eq!(map["upper_hz"], 928_000_000);
    assert_eq!(map["covered_bandwidth_hz"], 26_000_000);
    assert_eq!(map["qualifying_bandwidth_hz"], 26_000_000);
    assert_eq!(coverage["bands"], json!([]));
}

#[test]
fn repeated_sweep_charges_all_passes_before_acquisition() {
    let directory = tempfile::tempdir().unwrap();
    let mut args = SERIES_ARGS.to_vec();
    args.extend(["--max-iq-bytes", "479999"]);
    let output = run_sweep(directory.path(), ReceiverMode::Timed, &args);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("480000"), "{stderr}");
    assert!(!directory.path().join("scan").exists());
}

#[test]
fn repeated_sweep_publishes_ordered_passes_with_replayable_receipts() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let output = run_sweep(workspace, ReceiverMode::Timed, SERIES_ARGS);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let destination = workspace.join("scan");
    assert!(!session_log(&destination).contains("fixture visits"));
    let plan = read_json(&destination.join("plan.json"));
    assert_eq!(plan["passes"], 3);
    assert_eq!(plan["planned_iq_bytes"], 480_000);
    assert!(plan.get("visit_centers_hz").is_none());
    let centers_hz = [910_000_000u64, 918_000_000];
    assert_eq!(plan["centers_hz"], json!(centers_hz));
    assert!(!destination.join("sweep.json").exists());
    assert!(!destination.join("tune-0001").exists());

    let report = read_json(&destination.join("sweep-series.json"));
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["operation"], "rf_sweep_series");
    assert_eq!(report["iq_bytes"], 480_000);
    assert!(report.get("visit_centers_hz").is_none());
    let native = &report["capture_cadence"]["native"];
    assert_eq!(
        report["same_center_revisit_ns"],
        json!({"min": 5_000_000, "median": 8_000_000, "max": 11_000_000})
    );
    let timing_bytes = fs::read(destination.join("acquisition-timing.json")).unwrap();
    let timing: Value = serde_json::from_slice(&timing_bytes).unwrap();
    assert_eq!(
        native["sha256"],
        format!("{:x}", Sha256::digest(&timing_bytes))
    );
    assert_eq!(timing["passes"], 3);
    let timings = timing["dwells"].as_array().unwrap();
    assert_eq!(timings.len(), 6);

    let passes = report["passes"].as_array().unwrap();
    assert_eq!(passes.len(), 3);
    for (index, pass) in passes.iter().enumerate() {
        let pass_number = index + 1;
        let pass_name = format!("pass-{pass_number:04}");
        assert_eq!(pass["directory"], pass_name);
        let pass_path = destination.join(&pass_name);
        let bytes = fs::read(pass_path.join("sweep.json")).unwrap();
        assert_eq!(
            pass["sweep_sha256"],
            format!("{:x}", Sha256::digest(&bytes))
        );
        let report: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(report["schema_version"], 1);
        assert_eq!(report["operation"], "targeted_rf_sweep");
        assert_eq!(report["iq_bytes"], 160_000);
        assert!(report.get("visit_centers_hz").is_none());
        assert_eq!(
            report["acquisition_elapsed_seconds"].as_f64(),
            Some([0.0037, 0.0057, 0.0077][index])
        );
        let pass_tunes = report["tunes"].as_array().unwrap();
        assert_eq!(pass_tunes.len(), centers_hz.len());
        for (tune_index, (tune, center_hz)) in pass_tunes.iter().zip(centers_hz).enumerate() {
            let tune_number = tune_index + 1;
            let tune_name = format!("tune-{tune_number:04}");
            assert_eq!(tune["directory"], tune_name);
            assert_eq!(tune["requested_center_hz"], center_hz);
            assert_eq!(
                timings[index * 2 + tune_index]["requested_center_hz"],
                center_hz
            );
            let tune_path = pass_path.join(tune_name);
            assert_validated_tune(&tune_path, center_hz, 2);
            let iq = fs::read(tune_path.join("wideband.sc16q11")).unwrap();
            assert_eq!(iq[..4], [pass_number as u8, 0, tune_number as u8, 0]);
        }
    }

    let output = Command::new(BINARY)
        .current_dir(workspace)
        .args([
            "triage-sweep",
            "--sweep-directory",
            "scan/pass-0002",
            "--output-directory",
            "triage",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let replay = read_json(&workspace.join("triage/triage.json"));
    assert_eq!(replay["source_receipt_sha256"], passes[1]["sweep_sha256"]);
    let iq = fs::read(destination.join("pass-0002/tune-0001/wideband.sc16q11")).unwrap();
    assert_eq!(
        replay["tunes"][0]["analyzed_iq_sha256"],
        format!("{:x}", Sha256::digest(&iq[..16_384 * 4]))
    );
}

#[test]
fn repeated_sweep_preserves_complete_pass_on_later_adapter_failure() {
    let directory = tempfile::tempdir().unwrap();
    let output = run_sweep(
        directory.path(),
        ReceiverMode::FailedSecondPass,
        SERIES_ARGS,
    );
    assert!(!output.status.success());
    let destination = directory.path().join("scan");
    assert!(session_log(&destination).contains("fixture failed at second tune"));
    assert!(!destination.join("sweep-series.json").exists());
    assert!(!destination.join("acquisition-timing.json").exists());
    let first = destination.join("pass-0001");
    let report = read_json(&first.join("sweep.json"));
    assert_eq!(report["iq_bytes"], 160_000);
    assert!(report["capture_cadence"].get("native").is_none());
    assert_validated_tune(&first.join("tune-0001"), 910_000_000, 2);
    assert_validated_tune(&first.join("tune-0002"), 918_000_000, 2);
    let second = destination.join("pass-0002");
    assert_validated_tune(&second.join("tune-0001"), 910_000_000, 2);
    assert!(second.join("tune-0002/request.json").is_file());
    assert!(!second.join("tune-0002/spectrum.json").exists());
    assert!(!second.join("sweep.json").exists());
    assert!(!destination.join("pass-0003/sweep.json").exists());
}

#[test]
fn later_adapter_failure_preserves_the_validated_prefix() {
    let directory = tempfile::tempdir().unwrap();
    let output = run_sweep(directory.path(), ReceiverMode::Failed, SWEEP_ARGS);
    assert!(!output.status.success());
    let destination = directory.path().join("scan");
    let plan = read_json(&destination.join("plan.json"));
    let first_center = plan["centers_hz"][0].as_u64().unwrap();
    assert_validated_tune(&destination.join("tune-0001"), first_center, 2);
    let failed_tune = destination.join("tune-0002");
    let log = session_log(&destination);
    assert!(log.contains("fixture failed at second tune"));
    assert!(failed_tune.join("request.json").is_file());
    assert!(!failed_tune.join("spectrum.json").exists());
    assert!(!destination.join("tune-0003").exists());
    assert!(!destination.join("sweep.json").exists());
}

#[test]
fn successful_adapter_exit_requires_every_planned_tune() {
    let directory = tempfile::tempdir().unwrap();
    let output = run_sweep(directory.path(), ReceiverMode::Incomplete, SWEEP_ARGS);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("native sweep exited successfully without completing tune-0002")
    );
    let destination = directory.path().join("scan");
    let plan = read_json(&destination.join("plan.json"));
    let first_center = plan["centers_hz"][0].as_u64().unwrap();
    assert_validated_tune(&destination.join("tune-0001"), first_center, 2);
    session_log(&destination);
    assert!(!destination.join("sweep.json").exists());
}
