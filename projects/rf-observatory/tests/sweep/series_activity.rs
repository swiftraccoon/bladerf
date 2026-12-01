use super::*;

#[test]
fn triage_series_tracks_narrow_activity_by_pass_and_preserves_provenance() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let report = capture_triaged_series(workspace);
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["operation"], "offline_rf_sweep_series_triage");
    let series_bytes = fs::read(workspace.join("scan/sweep-series.json")).unwrap();
    assert_eq!(
        report["source_series_sha256"],
        format!("{:x}", Sha256::digest(&series_bytes))
    );
    assert_eq!(report["min_passes"], 2);
    let manifest: Value = serde_json::from_slice(&series_bytes).unwrap();
    let passes = report["passes"].as_array().unwrap();
    assert_eq!(passes.len(), 3);
    let analyzed = TRIAGE_FIXTURE_SAMPLES / TRIAGE_FFT_SAMPLES * TRIAGE_FFT_SAMPLES;
    for (index, pass) in passes.iter().enumerate() {
        let pass_directory = format!("pass-{:04}", index + 1);
        assert_eq!(pass["directory"], pass_directory);
        assert_eq!(
            pass["source_sweep_sha256"],
            manifest["passes"][index]["sweep_sha256"]
        );
        let tunes = pass["tunes"].as_array().unwrap();
        assert_eq!(tunes.len(), 2);
        for (tune_index, tune) in tunes.iter().enumerate() {
            let tune_directory = format!("tune-{:04}", tune_index + 1);
            assert_eq!(tune["directory"], tune_directory);
            let requested = [910_000_000u64, 918_000_000][tune_index];
            let observed = requested.checked_add_signed([7, 2, -3][index]).unwrap();
            assert_eq!(tune["requested_center_hz"], requested);
            assert_eq!(tune["observed_center_hz"], observed);
            assert_eq!(tune["analyzed_samples"], analyzed);
            let iq = fs::read(
                workspace
                    .join("scan")
                    .join(&pass_directory)
                    .join(tune_directory)
                    .join("wideband.sc16q11"),
            )
            .unwrap();
            assert_eq!(
                tune["analyzed_iq_sha256"],
                format!("{:x}", Sha256::digest(&iq[..analyzed * 4]))
            );
        }
    }

    let bands = report["narrow_bands"].as_array().unwrap();
    for (start, offset_hz, _) in BURSTS {
        let frequency = 910_000_000u64
            .checked_add_signed(i64::from(offset_hz))
            .unwrap();
        let band = bands
            .iter()
            .find(|band| {
                (band["lower_hz"].as_u64().unwrap()..band["upper_hz"].as_u64().unwrap())
                    .contains(&frequency)
            })
            .unwrap_or_else(|| panic!("missing narrow activity at {frequency} Hz: {bands:?}"));
        assert_eq!(band["requested_center_hz"], 910_000_000);
        let contributions = band["passes"].as_array().unwrap();
        assert_eq!(contributions.len(), 2);
        for (index, pass) in contributions.iter().enumerate() {
            assert_eq!(pass["pass_index"], index + 1);
            assert!(pass["score_db"].as_f64().unwrap() >= 3.0);
            let window = &pass["narrow_window"];
            let midpoint = start + BURST_SAMPLES / 2 + index * TRIAGE_FFT_SAMPLES;
            assert!(
                (window["start_sample"].as_u64().unwrap() as usize
                    ..window["end_sample_exclusive"].as_u64().unwrap() as usize)
                    .contains(&midpoint)
            );
        }
    }
    let mean_power = report["mean_power_bands"].as_array().unwrap();
    assert!(!mean_power.is_empty());
    for band in mean_power {
        let contributors = band["passes"].as_array().unwrap();
        assert_eq!(contributors.len(), 2);
        for (index, contributor) in contributors.iter().enumerate() {
            assert_eq!(contributor["pass_index"], index + 1);
            assert!(contributor["score_db"].as_f64().unwrap() >= 6.0);
            assert!(contributor.get("narrow_window").is_none());
        }
    }

    let output = triage_series(workspace, "all-three", &["--min-passes", "3"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = read_json(&workspace.join("all-three/series-triage.json"));
    assert_eq!(report["min_passes"], 3);
    assert_eq!(report["narrow_bands"], json!([]));
    assert_eq!(report["mean_power_bands"], json!([]));

    let receipt = workspace.join("scan/pass-0002/sweep.json");
    let mut bytes = fs::read(&receipt).unwrap();
    bytes.push(b'\n');
    fs::write(receipt, bytes).unwrap();
    let output = triage_series(workspace, "tampered", &[]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("sweep receipt SHA-256 differs from the series manifest")
    );
    assert!(!workspace.join("tampered").exists());
}

#[test]
fn series_activity_exposes_one_off_bursts_and_interval_power_within_caps() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let window = TRIAGE_FFT_SAMPLES;
    let shift = 6 * window;
    let mut burst = triage_fixture(TriageFixture::BroadbandOnly);

    // Repeat a quiet FFT window with a +5 MHz tone. The fixed noise floor
    // keeps tone leakage from marking an entire usable sideband as active.
    let tone_cycle = [600i16, 0, 0, 600, -600, 0, 0, -600];
    let tone: Vec<_> = burst[..window * 4]
        .as_chunks::<2>()
        .0
        .iter()
        .zip(tone_cycle.into_iter().cycle())
        .flat_map(|(&noise, tone)| (i16::from_le_bytes(noise) + tone).to_le_bytes())
        .cycle()
        .take(TRIAGE_FIXTURE_SAMPLES * 4)
        .collect();
    burst.rotate_right(shift * 4);
    fs::write(workspace.join("waveform-pass-0001.sc16q11"), &burst).unwrap();
    fs::write(workspace.join("waveform-pass-0002.sc16q11"), tone).unwrap();
    let mut args = TRIAGE_TARGETED_ARGS.to_vec();
    args.extend(["--passes", "2"]);
    let output = run_sweep(workspace, ReceiverMode::SeriesActivity, &args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let budget = (16 * window).to_string();
    let common = ["--max-samples-per-tune", &budget, "--time-slices", "2"];
    let inspect = |destination, options: &[&str]| {
        let mut args = common.to_vec();
        args.extend_from_slice(options);
        let output = triage_series(workspace, destination, &args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    inspect("legacy", &[]);
    inspect("activity", &["--max-activity-per-dwell", "1"]);
    let legacy = fs::read(workspace.join("legacy/series-triage.json")).unwrap();
    assert!(!workspace.join("legacy/activity.json").exists());
    assert_eq!(
        fs::read(workspace.join("activity/series-triage.json")).unwrap(),
        legacy
    );
    let activity = read_json(&workspace.join("activity/activity.json"));
    let manifest = fs::read(workspace.join("scan/sweep-series.json")).unwrap();
    assert_eq!(activity["schema_version"], 1);
    assert_eq!(activity["operation"], "offline_rf_sweep_series_activity");
    assert_eq!(
        activity["source_series_sha256"],
        format!("{:x}", Sha256::digest(manifest))
    );
    assert_eq!(
        activity["series_triage_sha256"],
        format!("{:x}", Sha256::digest(&legacy))
    );
    assert_eq!(activity["max_activity_per_dwell"], 1);
    let legacy: Value = serde_json::from_slice(&legacy).unwrap();
    let passes = activity["passes"].as_array().unwrap();
    assert_eq!(passes.len(), 2);
    for (pass_index, pass) in passes.iter().enumerate() {
        let expected = &legacy["passes"][pass_index];
        assert_eq!(pass["directory"], expected["directory"]);
        let tunes = pass["tunes"].as_array().unwrap();
        assert_eq!(tunes.len(), 2);
        for (tune_index, tune) in tunes.iter().enumerate() {
            let expected = &expected["tunes"][tune_index];
            assert_eq!(tune["directory"], expected["directory"]);
            assert_eq!(tune["observed_center_hz"], expected["observed_center_hz"]);
            let intervals = expected["analyzed_intervals"].as_array().unwrap();
            for key in ["transients", "mean_power_regions"] {
                let evidence = tune[key].as_array().unwrap();
                assert!(evidence.len() <= 1);
                for row in evidence {
                    let start = row["start_sample"].as_u64().unwrap();
                    let end = row["end_sample_exclusive"].as_u64().unwrap();
                    assert!(start < end);
                    assert!(intervals.iter().any(|interval| {
                        interval["start_sample"].as_u64().unwrap() <= start
                            && end <= interval["end_sample_exclusive"].as_u64().unwrap()
                    }));
                }
            }
            assert!(tune["transient_detector_omitted_count"].is_u64());
        }
    }

    let burst_tune = &passes[0]["tunes"][0];
    assert!(burst_tune["transient_event_count"].as_u64().unwrap() >= 2);
    assert!(
        burst_tune["transient_eligible_retained_count"]
            .as_u64()
            .unwrap()
            >= 2
    );
    let event = &burst_tune["transients"][0];
    assert_eq!(event["start_sample"], STRONG_BROADBAND_START + shift);
    assert_eq!(
        event["end_sample_exclusive"],
        STRONG_BROADBAND_START + shift + BURST_SAMPLES
    );
    assert!(
        event["upper_frequency_hz_exclusive"].as_u64().unwrap()
            - event["lower_frequency_hz"].as_u64().unwrap()
            > 1_000_000
    );

    let tone_tune = &passes[1]["tunes"][0];
    assert_eq!(tone_tune["transient_event_count"], 0);
    assert!(tone_tune["mean_power_region_count"].as_u64().unwrap() >= 2);
    let region = &tone_tune["mean_power_regions"][0];
    assert!(
        (region["lower_frequency_hz"].as_u64().unwrap()
            ..region["upper_frequency_hz_exclusive"].as_u64().unwrap())
            .contains(&915_000_002)
    );
    assert_eq!(region["start_sample"], 0);
    assert_eq!(region["end_sample_exclusive"], 8 * window);

    verify_series_activity_follow_up(workspace, &activity, &legacy);

    let output = triage_series(workspace, "invalid", &["--max-activity-per-dwell", "17"]);
    assert!(!output.status.success());
    assert!(!workspace.join("invalid").exists());
}

fn verify_series_activity_follow_up(workspace: &Path, activity: &Value, triage: &Value) {
    let capture = workspace.join("scan");
    let activity_path = workspace.join("activity/activity.json");
    let triage_path = workspace.join("activity/series-triage.json");
    let arguments = [
        "sweep",
        "--series-triage-report",
        triage_path.to_str().unwrap(),
        "--series-activity-source",
        capture.to_str().unwrap(),
        "--activity-target",
        "2:1:mean-power:1",
        "--dwell-ms",
        "1",
        "--passes",
        "2",
        "--spectrum-output",
        "skip",
    ];
    let preview = |report: &Path, options: &[&str]| {
        Command::new(BINARY)
            .current_dir(workspace)
            .args(arguments)
            .arg("--series-activity-report")
            .arg(report)
            .args(options)
            .arg("--plan-only")
            .output()
            .unwrap()
    };

    let output = preview(&activity_path, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["planned_iq_bytes"], 320_000);
    let digest = format!("{:x}", Sha256::digest(fs::read(&activity_path).unwrap()));
    assert_eq!(plan["source_series_activity_sha256"], digest);
    assert_eq!(
        plan["source_series_sha256"],
        activity["source_series_sha256"]
    );
    assert_eq!(
        plan["source_series_triage_sha256"],
        activity["series_triage_sha256"]
    );
    let targets = plan["activity_follow_up"]["targets"].as_array().unwrap();
    assert_eq!(targets.len(), 1);
    let target = &targets[0];
    assert_eq!(
        target["selection"],
        json!({"pass": 2, "tune": 1, "kind": "mean-power", "row": 1})
    );
    let tune = &activity["passes"][1]["tunes"][0];
    let region = &tune["mean_power_regions"][0];
    assert_eq!(target["source_center_hz"], tune["observed_center_hz"]);
    assert_eq!(target["start_sample"], region["start_sample"]);
    assert_eq!(
        target["end_sample_exclusive"],
        region["end_sample_exclusive"]
    );
    assert_eq!(target["lower_hz"], region["lower_frequency_hz"]);
    assert_eq!(target["upper_hz"], region["upper_frequency_hz_exclusive"]);
    let lower_hz = target["lower_hz"].as_u64().unwrap();
    let upper_hz = target["upper_hz"].as_u64().unwrap();
    let centers = target["centers_hz"].as_array().unwrap();
    assert_eq!(centers.len(), 2);
    assert_eq!(&plan["centers_hz"], &target["centers_hz"]);
    for center in centers {
        let center = center.as_u64().unwrap();
        for observed in [center - 10, center + 10] {
            assert!(observed.abs_diff(915_000_002) >= 100_000);
            assert!(observed.abs_diff(910_000_002) >= 500_000);
            let fits_above = observed + 100_000 <= lower_hz && upper_hz <= observed + 8_000_000;
            let fits_below = observed - 8_000_000 <= lower_hz && upper_hz <= observed - 100_000;
            assert!(fits_above || fits_below);
        }
    }

    let mut forged = activity.clone();
    let intervals = &triage["passes"][1]["tunes"][0]["analyzed_intervals"];
    let row = &mut forged["passes"][1]["tunes"][0]["mean_power_regions"][0];
    row["end_sample_exclusive"] = intervals[1]["start_sample"].clone();
    let forged_path = workspace.join("bridged-activity.json");
    fs::write(&forged_path, serde_json::to_vec(&forged).unwrap()).unwrap();
    assert!(!preview(&forged_path, &[]).status.success());
    let output = preview(&activity_path, &["--max-iq-bytes", "319999"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("budget"));

    let change_sample = |dwell: &str, sample: u64| {
        let path = capture.join(dwell).join("wideband.sc16q11");
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .write_all_at(&[1, 0, 0, 0], sample * 4)
            .unwrap();
    };
    change_sample("pass-0001/tune-0002", 0);
    let output = preview(&activity_path, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        plan
    );

    let follow_up = tempfile::tempdir().unwrap();
    let mut capture_args = arguments.to_vec();
    capture_args.extend(["--series-activity-report", activity_path.to_str().unwrap()]);
    let output = run_sweep(follow_up.path(), ReceiverMode::Timed, &capture_args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let follow_up = follow_up.path().join("scan");
    assert_eq!(read_json(&follow_up.join("plan.json")), plan);
    for path in [
        "sweep-series.json",
        "pass-0001/sweep.json",
        "pass-0002/sweep.json",
    ] {
        let receipt = read_json(&follow_up.join(path));
        for key in [
            "source_series_activity_sha256",
            "source_series_sha256",
            "source_series_triage_sha256",
        ] {
            assert_eq!(receipt[key], plan[key]);
        }
    }
    change_sample("pass-0002/tune-0001", 0);
    let output = preview(&activity_path, &[]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("SHA-256"), "{stderr}");
}

#[test]
fn paired_series_follow_up_reuses_centers_and_binds_both_reports() {
    let source = tempfile::tempdir().unwrap();
    let primary = capture_triaged_series(source.path());
    let output = triage_series(source.path(), "overlap", &["--overlap-events"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let primary_path = source.path().join("triage/series-triage.json");
    let overlap_path = source.path().join("overlap/series-triage.json");
    let overlap = read_json(&overlap_path);
    let primary_bands = primary["narrow_bands"].as_array().unwrap();
    let overlap_bands = overlap["narrow_bands"].as_array().unwrap();
    let row_key = |band: &Value| {
        (
            band["requested_center_hz"].as_u64().unwrap(),
            band["lower_hz"].as_u64().unwrap(),
            band["upper_hz"].as_u64().unwrap(),
        )
    };
    let unique = primary_bands
        .iter()
        .chain(overlap_bands)
        .map(row_key)
        .collect::<std::collections::BTreeSet<_>>();
    assert!(unique.len() < primary_bands.len() + overlap_bands.len());

    let destination = tempfile::tempdir().unwrap();
    let workspace = destination.path();
    let sweep_args = [
        "sweep",
        "--series-triage-report",
        primary_path.to_str().unwrap(),
        "--overlap-series-triage-report",
        overlap_path.to_str().unwrap(),
        "--dwell-ms",
        "1",
        "--passes",
        "2",
        "--spectrum-output",
        "skip",
    ];
    let preview = |args: &[&str]| {
        Command::new(BINARY)
            .current_dir(workspace)
            .args(args)
            .arg("--plan-only")
            .output()
            .unwrap()
    };
    let output = preview(&sweep_args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    let companion_digest = format!("{:x}", Sha256::digest(fs::read(&overlap_path).unwrap()));
    assert_eq!(
        plan["source_series_triage_overlap_sha256"],
        companion_digest
    );
    let follow_up = &plan["series_follow_up"];
    assert_eq!(follow_up["unplaced_rows"], json!([]));
    let targets = follow_up["targets"].as_array().unwrap();
    assert_eq!(targets.len(), unique.len());
    assert_eq!(
        follow_up["reported_band_count"],
        primary_bands.len() + overlap_bands.len()
    );

    let mut centers = std::collections::BTreeSet::new();
    for target in targets {
        let key = (
            target["requested_center_hz"].as_u64().unwrap(),
            target["nominal_lower_hz"].as_u64().unwrap(),
            target["nominal_upper_hz"].as_u64().unwrap(),
        );
        let primary_index = primary_bands.iter().position(|row| row_key(row) == key);
        let overlap_index = overlap_bands.iter().position(|row| row_key(row) == key);
        let combined_row = primary_index.unwrap_or_else(|| {
            primary_bands.len() + overlap_index.expect("target needs a source row")
        });
        assert_eq!(target["source_row"], combined_row + 1);
        if let Some(index) = overlap_index {
            assert_eq!(target["overlap_source_row"], index + 1);
        } else {
            assert!(target.get("overlap_source_row").is_none());
        }
        let support = primary_index
            .map(|index| &primary_bands[index])
            .into_iter()
            .chain(overlap_index.map(|index| &overlap_bands[index]))
            .flat_map(|band| band["passes"].as_array().unwrap())
            .map(|pass| pass["pass_index"].as_u64().unwrap())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(target["support_count"], support.len());
        centers.extend(
            target["centers_hz"]
                .as_array()
                .unwrap()
                .iter()
                .map(|center| center.as_u64().unwrap()),
        );
    }
    assert_eq!(plan["centers_hz"], json!(centers));
    assert_eq!(plan["planned_iq_bytes"], centers.len() * 2 * 80_000);
    let mut standalone_centers = 0;
    for path in [&primary_path, &overlap_path] {
        let output = preview(&["sweep", "--series-triage-report", path.to_str().unwrap()]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let standalone: Value = serde_json::from_slice(&output.stdout).unwrap();
        standalone_centers += standalone["centers_hz"].as_array().unwrap().len();
    }
    assert!(centers.len() < standalone_centers);

    let mismatched = source.path().join("different-pass.json");
    let mut different = overlap;
    different["passes"][0]["source_sweep_sha256"] = json!("0".repeat(64));
    fs::write(&mismatched, serde_json::to_vec(&different).unwrap()).unwrap();
    let mut mismatched_args = sweep_args;
    mismatched_args[4] = mismatched.to_str().unwrap();
    assert!(!preview(&mismatched_args).status.success());

    let output = run_sweep_on_antenna(workspace, ReceiverMode::Timed, &sweep_args, 1);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(read_json(&workspace.join("scan/plan.json")), plan);
    for receipt in [
        "scan/sweep-series.json",
        "scan/pass-0001/sweep.json",
        "scan/pass-0002/sweep.json",
    ] {
        assert_eq!(
            read_json(&workspace.join(receipt))["source_series_triage_overlap_sha256"],
            companion_digest
        );
    }
    let output = analyze_follow_up(workspace, &primary_path, "missing", &[]);
    assert!(!output.status.success());
    assert!(!workspace.join("missing").exists());
    let output = analyze_follow_up(
        workspace,
        &primary_path,
        "analysis",
        &["--overlap-series-triage-report", sweep_args[4]],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let analysis = read_json(&workspace.join("analysis/follow-up-analysis.json"));
    assert_eq!(
        analysis["source_series_triage_overlap_sha256"],
        companion_digest
    );
    let analyzed = analysis["targets"].as_array().unwrap();
    assert_eq!(analyzed.len(), targets.len());
    for (actual, planned) in analyzed.iter().zip(targets) {
        assert_eq!(actual["source_row"], planned["source_row"]);
        assert_eq!(actual["overlap_source_row"], planned["overlap_source_row"]);
        assert_eq!(actual["observations"].as_array().unwrap().len(), 4);
    }
}
