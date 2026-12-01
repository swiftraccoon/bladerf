use super::*;

fn follow_up_iq(center: u64, target: u64) -> Vec<u8> {
    let offset_hz = target as f64 - center as f64;
    let bin = (offset_hz * FOLLOW_UP_FFT_SAMPLES as f64 / 20_000_000.0).round();
    let mut state = 108_564u32;
    let mut noise = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from((state >> 27) as i16 - 16)
    };
    let mut quiet = Vec::with_capacity(4 * FOLLOW_UP_FFT_SAMPLES);
    let mut burst = Vec::with_capacity(4 * FOLLOW_UP_FFT_SAMPLES);
    // Each window has the same positive baseline, including every companion band.
    for sample in 0..FOLLOW_UP_FFT_SAMPLES {
        let phase = TAU * bin * sample as f64 / FOLLOW_UP_FFT_SAMPLES as f64;
        for component in [phase.cos(), phase.sin()] {
            let background = noise();
            quiet.extend((background as i16).to_le_bytes());
            burst.extend(((background + 256.0 * component).round() as i16).to_le_bytes());
        }
    }
    let mut iq = Vec::with_capacity(TRIAGE_FIXTURE_SAMPLES * 4);
    for window in 0..TRIAGE_FIXTURE_SAMPLES / FOLLOW_UP_FFT_SAMPLES {
        let gated = FOLLOW_UP_BURSTS
            .iter()
            .any(|&(start, end)| (start..end).contains(&window));
        iq.extend(if gated { &burst } else { &quiet });
    }
    iq.extend(&quiet[..(TRIAGE_FIXTURE_SAMPLES % FOLLOW_UP_FFT_SAMPLES) * 4]);
    iq
}

#[test]
fn follow_up_analysis_binds_isolated_runs_to_exact_source_dwells() {
    let source = tempfile::tempdir().unwrap();
    let reference = capture_triaged_series(source.path());
    let report_path = source.path().join("triage/series-triage.json");
    let destination = tempfile::tempdir().unwrap();
    let workspace = destination.path();
    let args = [
        "sweep",
        "--series-triage-report",
        report_path.to_str().unwrap(),
        "--dwell-ms",
        "12",
        "--passes",
        "2",
    ];
    let preview = Command::new(BINARY)
        .current_dir(workspace)
        .args(args)
        .arg("--plan-only")
        .output()
        .unwrap();
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let plan: Value = serde_json::from_slice(&preview.stdout).unwrap();
    let target = &plan["series_follow_up"]["targets"][0];
    let target_hz = target["target_hz"].as_u64().unwrap();
    let pair = target["centers_hz"].as_array().unwrap();
    for (index, center) in plan["centers_hz"].as_array().unwrap().iter().enumerate() {
        if pair.contains(center) {
            let iq = follow_up_iq(center.as_u64().unwrap() + 7, target_hz);
            fs::write(
                workspace.join(format!("waveform-tune-{:04}.sc16q11", index + 1)),
                iq,
            )
            .unwrap();
        }
    }
    let output = run_sweep_on_antenna(workspace, ReceiverMode::Timed, &args, 1);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let output = analyze_follow_up(workspace, &report_path, "analysis", &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = read_json(&workspace.join("analysis/follow-up-analysis.json"));
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["operation"], "offline_rf_series_follow_up_analysis");
    for (field, file) in [
        (
            "source_capture_sha256",
            workspace.join("scan/sweep-series.json"),
        ),
        ("source_plan_sha256", workspace.join("scan/plan.json")),
        ("source_series_triage_sha256", report_path.clone()),
    ] {
        assert_eq!(
            report[field],
            format!("{:x}", Sha256::digest(fs::read(file).unwrap()))
        );
    }
    assert_eq!(
        report["source_series_sha256"],
        reference["source_series_sha256"]
    );
    let passes = report["passes"].as_array().unwrap();
    assert_eq!(passes.len(), 2);
    let analyzed = TRIAGE_FIXTURE_SAMPLES;
    for (index, pass) in passes.iter().enumerate() {
        let name = format!("pass-{:04}", index + 1);
        let pass_path = workspace.join("scan").join(name);
        let tunes = pass["tunes"].as_array().unwrap();
        assert_eq!(tunes.len(), plan["centers_hz"].as_array().unwrap().len());
        for (tune_index, tune) in tunes.iter().enumerate() {
            let file = pass_path.join(format!("tune-{:04}/wideband.sc16q11", tune_index + 1));
            let iq = fs::read(file).unwrap();
            assert_eq!(tune["analyzed_samples"], analyzed);
            assert_eq!(
                tune["analyzed_iq_sha256"],
                format!("{:x}", Sha256::digest(&iq[..4 * analyzed]))
            );
        }
    }
    let targets = report["targets"].as_array().unwrap();
    assert_eq!(
        targets.len(),
        plan["series_follow_up"]["targets"]
            .as_array()
            .unwrap()
            .len()
    );
    let selected = targets
        .iter()
        .find(|row| row["source_row"] == target["source_row"])
        .unwrap();
    assert_eq!(selected["centers_with_isolated_runs"], target["centers_hz"]);
    let lower = target["lower_hz"].as_u64().unwrap();
    let upper = target["upper_hz"].as_u64().unwrap();
    let width = upper - lower;
    let source_center = target["requested_center_hz"].as_u64().unwrap();
    let observations = selected["observations"].as_array().unwrap();
    assert_eq!(observations.len(), 4);
    for (index, observation) in observations.iter().enumerate() {
        assert_eq!(observation["pass_index"], index / 2 + 1);
        let center = pair[index % 2].as_u64().unwrap();
        let observed = center + 7;
        assert_eq!(observation["requested_center_hz"], center);
        assert_eq!(observation["observed_center_hz"], observed);
        let controls = observation["controls"].as_array().unwrap();
        let shift = observed as i64 - source_center as i64;
        let expected_controls = [
            ("lower_flank", lower - width, lower),
            ("upper_flank", upper, upper + width),
            (
                "source_if",
                lower.checked_add_signed(shift).unwrap(),
                upper.checked_add_signed(shift).unwrap(),
            ),
            ("mirror", 2 * observed - upper, 2 * observed - lower),
        ];
        assert_eq!(controls.len(), expected_controls.len());
        for (control, (kind, a, b)) in controls.iter().zip(expected_controls) {
            assert_eq!(control["kind"], kind);
            assert_eq!(control["lower_hz"], a);
            assert_eq!(control["upper_hz"], b);
            assert_eq!(control["status"], "measured");
            assert!(control["baseline_band_power"].as_f64().unwrap() > 0.0);
            assert!(control["integrated_fft_bins"].as_u64().unwrap() > 0);
        }
        assert_eq!(observation["target_detections"], FOLLOW_UP_BURSTS.len());
        let isolated_runs = observation["isolated_runs"].as_array().unwrap();
        assert_eq!(isolated_runs.len(), FOLLOW_UP_BURSTS.len());
        for (run, (start, end)) in isolated_runs.iter().zip(FOLLOW_UP_BURSTS) {
            assert_eq!(run["start_sample"], start * FOLLOW_UP_FFT_SAMPLES);
            assert_eq!(run["end_sample_exclusive"], end * FOLLOW_UP_FFT_SAMPLES);
            assert!(run["peak_excess_db"].as_f64().unwrap() >= 6.0);
        }
    }
    let blank = targets
        .iter()
        .flat_map(|row| row["observations"].as_array().unwrap())
        .find(|observation| !pair.contains(&observation["requested_center_hz"]))
        .unwrap();
    assert_eq!(blank["target_detections"], 0);
    assert!(blank["isolated_runs"].is_null());
    assert!(
        blank["controls"]
            .as_array()
            .unwrap()
            .iter()
            .any(|control| control["status"] == "zero_baseline")
    );

    verify_follow_up_waveform_probes(workspace, &report_path, &report, selected);

    let mut bytes = fs::read(&report_path).unwrap();
    bytes.push(b'\n');
    let forged = source.path().join("triage/forged-follow-up.json");
    fs::write(&forged, bytes).unwrap();
    let output = analyze_follow_up(workspace, &forged, "tampered", &["--waveform-probes", "3"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("saved follow-up plan differs from the rebuilt plan")
    );
    assert!(!workspace.join("tampered").exists());
}

fn verify_follow_up_waveform_probes(
    workspace: &Path,
    report_path: &Path,
    report: &Value,
    selected: &Value,
) {
    let output = analyze_follow_up(
        workspace,
        report_path,
        "waveforms",
        &["--waveform-probes", "3"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut measured = read_json(&workspace.join("waveforms/follow-up-analysis.json"));
    let waveforms = measured
        .as_object_mut()
        .unwrap()
        .remove("waveform_analysis")
        .unwrap();
    assert_eq!(&measured, report);
    assert_eq!(waveforms["max_probes"], 3);
    assert_eq!(waveforms["eligible_runs"], 4);
    assert_eq!(waveforms["omitted_eligible_runs"], 1);
    assert_eq!(waveforms["too_short_runs"], 4);
    assert_eq!(waveforms["missing_filter_context_runs"], 0);
    let probes = waveforms["probes"].as_array().unwrap();
    assert_eq!(probes.len(), 3);
    let (start, end) = FOLLOW_UP_BURSTS[1];
    let start = start * FOLLOW_UP_FFT_SAMPLES;
    let end = end * FOLLOW_UP_FFT_SAMPLES;
    let observations = selected["observations"].as_array().unwrap();
    let passes = report["passes"].as_array().unwrap();
    for (probe, observation) in probes.iter().zip(observations) {
        let pass_index = probe["pass_index"].as_u64().unwrap() as usize;
        let pass = &passes[pass_index - 1];
        let tune = pass["tunes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tune| tune["requested_center_hz"] == probe["requested_center_hz"])
            .unwrap();
        let iq = fs::read(
            workspace
                .join("scan")
                .join(pass["directory"].as_str().unwrap())
                .join(tune["directory"].as_str().unwrap())
                .join("wideband.sc16q11"),
        )
        .unwrap();
        assert_eq!(probe["source_row"], selected["source_row"]);
        assert_eq!(probe["pass_index"], observation["pass_index"]);
        assert_eq!(
            probe["requested_center_hz"],
            observation["requested_center_hz"]
        );
        assert_eq!(probe["run_start_sample"], start);
        assert_eq!(probe["run_end_sample_exclusive"], end);
        assert_eq!(probe["measured_start_sample"], start);
        assert_eq!(probe["measured_end_sample_exclusive"], end);
        assert_eq!(probe["clip_start_sample"], start - 400);
        assert_eq!(probe["clip_end_sample_exclusive"], end + 400);
        assert_eq!(
            probe["clip_sha256"],
            format!(
                "{:x}",
                Sha256::digest(&iq[4 * (start - 400)..4 * (end + 400)])
            )
        );
        assert!(probe["evidence"]["phase_order_hint"].is_null());
    }

    let output = analyze_follow_up(
        workspace,
        report_path,
        "short-prefix",
        &["--waveform-probes", "3", "--max-samples-per-dwell", "31744"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let capped = read_json(&workspace.join("short-prefix/follow-up-analysis.json"));
    let waveforms = &capped["waveform_analysis"];
    assert_eq!(waveforms["eligible_runs"], 0);
    assert_eq!(waveforms["too_short_runs"], 4);
    assert_eq!(waveforms["missing_filter_context_runs"], 4);
    assert!(waveforms["probes"].as_array().unwrap().is_empty());
}
