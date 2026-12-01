use super::*;

fn includes_burst(clip: &Value, center_hz: u64, burst: (usize, i32, f64)) -> bool {
    let (first_sample, offset_hz, _) = burst;
    let frequency_hz = center_hz.checked_add_signed(i64::from(offset_hz)).unwrap();
    (clip["lower_hz"].as_u64().unwrap()..clip["upper_hz"].as_u64().unwrap()).contains(&frequency_hz)
        && (clip["start_sample"].as_u64().unwrap() as usize
            ..clip["end_sample_exclusive"].as_u64().unwrap() as usize)
            .contains(&(first_sample + BURST_SAMPLES / 2))
}

#[test]
fn overlapping_sweep_triage_finds_a_short_boundary_burst_on_the_same_prefix() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path();
    let window = TRIAGE_FFT_SAMPLES;
    let stride = window / 2;
    let boundary = 2 * window;
    let tone_bin = 900.0;
    let mut iq = triage_fixture(TriageFixture::SeparateBursts);
    for (sample, pair) in iq
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .enumerate()
        .skip(boundary - 63)
        .take(127)
    {
        let phase = TAU * tone_bin * (sample % window) as f64 / window as f64;
        let (sine, cosine) = phase.sin_cos();
        for (component, tone) in pair.as_chunks_mut::<2>().0.iter_mut().zip([cosine, sine]) {
            let background = i16::from_le_bytes(*component);
            *component = (background + (700.0 * tone).round() as i16).to_le_bytes();
        }
    }
    fs::write(workspace.join("waveform.sc16q11"), &iq).unwrap();
    let output = run_sweep(workspace, ReceiverMode::Complete, TRIAGE_TARGETED_ARGS);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let analyzed = 8 * window;
    let cap = (analyzed + 11).to_string();
    let baseline = triage_report(workspace, "baseline", &["--max-samples-per-tune", &cap]);
    let overlapping = triage_report(
        workspace,
        "overlapping",
        &["--max-samples-per-tune", &cap, "--overlap-events"],
    );
    let frequency = 910_000_007.0 + tone_bin * 20_000_000.0 / window as f64;
    let covers_burst = |clip: &Value| {
        clip["event_start_sample"].as_u64().unwrap() <= boundary as u64
            && clip["event_end_sample_exclusive"].as_u64().unwrap() > boundary as u64
            && clip["lower_hz"].as_f64().unwrap() <= frequency
            && clip["upper_hz"].as_f64().unwrap() > frequency
    };
    assert!(
        !baseline["clips"]
            .as_array()
            .unwrap()
            .iter()
            .any(covers_burst)
    );
    let (index, clip) = overlapping["clips"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .find(|(_, clip)| covers_burst(clip))
        .unwrap();
    assert_eq!(clip["peak_window_start_sample"], boundary - stride);
    let start = clip["start_sample"].as_u64().unwrap() as usize;
    let end = clip["end_sample_exclusive"].as_u64().unwrap() as usize;
    assert!(end <= analyzed);
    assert_eq!(
        fs::read(
            workspace
                .join("overlapping")
                .join(clip["file"].as_str().unwrap())
        )
        .unwrap(),
        iq[start * 4..end * 4]
    );
    assert_eq!(baseline["schema_version"], 2);
    assert!(baseline.get("event_window_stride_samples").is_none());
    assert_eq!(overlapping["schema_version"], 4);
    assert_eq!(overlapping["event_window_stride_samples"], stride);
    assert!(overlapping.get("time_slices").is_none());
    let expected_digest = format!("{:x}", Sha256::digest(&iq[..analyzed * 4]));
    for report in [&baseline, &overlapping] {
        assert_eq!(report["tunes"][0]["analyzed_samples"], analyzed);
        assert_eq!(report["tunes"][0]["analyzed_iq_sha256"], expected_digest);
    }

    let report = workspace.join("overlapping/triage.json");
    let output = preview_triage_follow_up(workspace, &report, 1_000_000);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut forged = overlapping;
    forged["clips"][index]["peak_window_start_sample"] = json!(boundary - stride + 1);
    let report = workspace.join("forged-overlap.json");
    fs::write(&report, serde_json::to_vec(&forged).unwrap()).unwrap();
    let output = preview_triage_follow_up(workspace, &report, 1_000_000);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("peak-window sample extent"));
}

#[test]
fn distributed_triage_finds_late_bursts_with_the_same_sample_budget() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let window = TRIAGE_FFT_SAMPLES;
    let shift = 4 * window;
    let mut iq = triage_fixture(TriageFixture::SeparateBursts);
    iq.rotate_right(shift * 4);
    for pass in 1..=2 {
        fs::write(
            workspace.join(format!("waveform-pass-{pass:04}.sc16q11")),
            &iq,
        )
        .unwrap();
    }
    let mut args = TRIAGE_TARGETED_ARGS.to_vec();
    args.extend(["--passes", "3", "--dwell-at", "918000000:13"]);
    let output = run_sweep(workspace, ReceiverMode::SeriesActivity, &args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let budget = (16 * window).to_string();
    let inspect = |destination, options: &[&str]| {
        let output = Command::new(BINARY)
            .current_dir(workspace)
            .args([
                "triage-sweep",
                "--sweep-directory",
                "scan/pass-0001",
                "--output-directory",
                destination,
                "--max-samples-per-tune",
                &budget,
            ])
            .args(options)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        read_json(&workspace.join(destination).join("triage.json"))
    };
    let prefix = inspect("prefix", &[]);
    let distributed = inspect("distributed", &["--time-slices", "2"]);
    assert_eq!(prefix["schema_version"], 2);
    assert_eq!(distributed["schema_version"], 3);
    assert_eq!(distributed["time_slices"], 2);
    let prefix_tune = &prefix["tunes"][0];
    let distributed_tune = &distributed["tunes"][0];
    assert_eq!(prefix_tune["analyzed_samples"], 16 * window);
    assert_eq!(distributed_tune["analyzed_samples"], 16 * window);
    assert!(distributed_tune.get("analyzed_iq_sha256").is_none());
    let ranges = [0..8 * window, 21 * window..29 * window];
    let evidence = distributed_tune["analyzed_intervals"].as_array().unwrap();
    assert_eq!(evidence.len(), ranges.len());
    for (actual, expected) in evidence.iter().zip(&ranges) {
        assert_eq!(actual["start_sample"], expected.start);
        assert_eq!(actual["end_sample_exclusive"], expected.end);
        assert_eq!(
            actual["analyzed_iq_sha256"],
            format!(
                "{:x}",
                Sha256::digest(&iq[expected.start * 4..expected.end * 4])
            )
        );
    }

    let burst = (BURSTS[1].0 + shift, BURSTS[1].1, BURSTS[1].2);
    let is_late_burst = |clip: &Value| includes_burst(clip, 910_000_007, burst);
    assert!(
        !prefix["clips"]
            .as_array()
            .unwrap()
            .iter()
            .any(is_late_burst)
    );
    let late = distributed["clips"]
        .as_array()
        .unwrap()
        .iter()
        .find(|clip| is_late_burst(clip) && clip["waveform"]["status"] == "measured")
        .unwrap();
    let start = late["start_sample"].as_u64().unwrap() as usize;
    let end = late["end_sample_exclusive"].as_u64().unwrap() as usize;
    assert!(start >= ranges[1].start && end <= ranges[1].end);
    let clip_path = workspace
        .join("distributed")
        .join(late["file"].as_str().unwrap());
    assert_eq!(fs::read(clip_path).unwrap(), iq[start * 4..end * 4]);
    let report_path = workspace.join("distributed/triage.json");
    let output = preview_triage_follow_up(workspace, &report_path, 1_000_000);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let mut bridged = distributed.clone();
    let clip = late["file"].as_str().unwrap();
    let bridged_clip = bridged["clips"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|item| item["file"] == clip)
        .unwrap();
    bridged_clip["start_sample"] = json!(ranges[0].end - 1);
    let forged_clip_path = workspace.join("forged-clip.json");
    fs::write(&forged_clip_path, serde_json::to_vec(&bridged).unwrap()).unwrap();
    let output = preview_triage_follow_up(workspace, &forged_clip_path, 1_000_000);
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("clip") && error.contains("sample extent"),
        "{error}"
    );

    let series_args = [
        "--max-samples-per-tune",
        &budget,
        "--time-slices",
        "2",
        "--max-activity-per-dwell",
        "4",
    ];
    let output = triage_series(workspace, "distributed-series", &series_args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let path = "distributed-series/series-triage.json";
    let report = read_json(&workspace.join(path));
    assert_eq!(report["schema_version"], 2);
    assert!(report.get("visit_centers_hz").is_none());
    assert_eq!(report["passes"][0]["tunes"][1]["saved_samples"], 260_000);
    assert_eq!(
        report["passes"][0]["tunes"][0]["analyzed_intervals"],
        distributed_tune["analyzed_intervals"]
    );
    let bands = report["narrow_bands"].as_array().unwrap();
    let band = bands
        .iter()
        .find(|band| {
            band["requested_center_hz"] == 910_000_000
                && (band["lower_hz"].as_u64().unwrap()..band["upper_hz"].as_u64().unwrap())
                    .contains(&915_250_000)
        })
        .unwrap();
    assert_eq!(
        band["passes"].as_array().unwrap().len(),
        2,
        "support counts distinct passes"
    );
    for pass in band["passes"].as_array().unwrap() {
        assert!(pass["narrow_window"]["start_sample"].as_u64().unwrap() >= ranges[1].start as u64);
    }
    let preview = |report: &str| {
        Command::new(BINARY)
            .current_dir(workspace)
            .args(["sweep", "--series-triage-report", report, "--plan-only"])
            .output()
            .unwrap()
    };

    let mut overlap_args = series_args.to_vec();
    overlap_args.push("--overlap-events");
    let output = triage_series(workspace, "overlap-series", &overlap_args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let overlap_path = "overlap-series/series-triage.json";
    let mut overlap = read_json(&workspace.join(overlap_path));
    assert_eq!(overlap["schema_version"], 3);
    assert_eq!(overlap["time_slices"], 2);
    assert_eq!(overlap["event_window_stride_samples"], window / 2);
    assert_eq!(
        overlap["passes"][0]["tunes"][0]["analyzed_intervals"],
        report["passes"][0]["tunes"][0]["analyzed_intervals"]
    );
    assert!(overlap["narrow_band_count"].as_u64().unwrap() > 0);

    let mut both_args = series_args.to_vec();
    both_args.push("--both-event-strides");
    let output = triage_series(workspace, "both-strides", &both_args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for (standalone, suffix) in [("distributed-series", ""), ("overlap-series", "-overlap")] {
        for stem in ["series-triage", "activity"] {
            let combined = format!("both-strides/{stem}{suffix}.json");
            let reference = format!("{standalone}/{stem}.json");
            assert_eq!(
                fs::read(workspace.join(&combined)).unwrap(),
                fs::read(workspace.join(reference)).unwrap(),
                "{combined} differs from standalone output"
            );
        }
        let output = preview(&format!("both-strides/series-triage{suffix}.json"));
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    both_args.push("--overlap-events");
    let output = triage_series(workspace, "conflicting-strides", &both_args);
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("cannot be used with"), "{error}");
    assert!(!workspace.join("conflicting-strides").exists());

    overlap["event_window_stride_samples"] = json!(window);
    let forged_path = "wrong-stride-series.json";
    fs::write(
        workspace.join(forged_path),
        serde_json::to_vec(&overlap).unwrap(),
    )
    .unwrap();
    let output = preview(forged_path);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("event stride"));

    // A valid-frequency witness cannot claim a window in the skipped gap.
    let mut forged = report;
    forged["narrow_bands"][0]["passes"][0]["narrow_window"]["start_sample"] = json!(12 * window);
    forged["narrow_bands"][0]["passes"][0]["narrow_window"]["end_sample_exclusive"] =
        json!(14 * window);
    fs::write(
        workspace.join("forged-series.json"),
        serde_json::to_vec(&forged).unwrap(),
    )
    .unwrap();
    let output = preview("forged-series.json");
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("narrow") && error.contains("sample"),
        "{error}"
    );
}

#[test]
fn sweep_triage_preserves_observed_bursts_and_respects_clip_budget() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let iq = capture_triage_fixture(
        workspace,
        TRIAGE_TARGETED_ARGS,
        TriageFixture::SeparateBursts,
    );
    let report = triage_report(workspace, "triage", &[]);
    let saved_receipt = fs::read(workspace.join("scan/sweep.json")).unwrap();
    let source: Value = serde_json::from_slice(&saved_receipt).unwrap();
    let first_burst_hz = 904_750_007.0;
    assert!(first_burst_hz < source["lower_hz"].as_f64().unwrap());
    assert!(
        source["tunes"][0]["activity_regions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|region| {
                region["lower_frequency_hz"].as_f64().unwrap() <= first_burst_hz
                    && first_burst_hz < region["upper_frequency_hz"].as_f64().unwrap()
            })
    );
    assert_eq!(
        report["source_receipt_sha256"],
        format!("{:x}", Sha256::digest(saved_receipt))
    );
    let tunes = report["tunes"].as_array().unwrap();
    assert_eq!(tunes.len(), 2);
    assert_eq!(tunes[1]["event_count"], 0);
    let analyzed_samples = tunes[0]["analyzed_samples"].as_u64().unwrap() as usize;
    assert_eq!(analyzed_samples, 237_568);
    assert_eq!(
        tunes[0]["analyzed_iq_sha256"],
        format!("{:x}", Sha256::digest(&iq[..analyzed_samples * 4]))
    );

    let clips = report["clips"].as_array().unwrap();
    for burst in BURSTS {
        assert!(
            clips
                .iter()
                .any(|clip| includes_burst(clip, 910_000_007, burst))
        );
    }
    for clip in clips {
        assert_eq!(clip["tune_directory"], "tune-0001");
        let start = clip["start_sample"].as_u64().unwrap() as usize;
        let end = clip["end_sample_exclusive"].as_u64().unwrap() as usize;
        let path = workspace
            .join("triage")
            .join(clip["file"].as_str().unwrap());
        let bytes = fs::read(&path).unwrap();
        assert_eq!(bytes, iq[start * 4..end * 4]);
        assert_eq!(clip["sha256"], format!("{:x}", Sha256::digest(&bytes)));
        let sidecar = read_json(&path.with_extension("sc16q11.json"));
        assert_eq!(
            sidecar,
            json!({
                "format": "SC16_Q11",
                "dtype": "<i2",
                "interleave": "I,Q",
                "complex_scale": 2048,
                "frequency_hz": 910_000_007,
                "sample_rate_hz": 20_000_000,
                "bandwidth_hz": 20_000_000,
                "num_samples": end - start,
                "source_kind": "derived_sweep_triage_clip",
                "source_start_sample": start,
                "continuity_guaranteed": false,
            })
        );
        assert_eq!(clip["waveform"]["status"], "measured");
        assert_eq!(
            clip["waveform"]["evidence"]["frequency_plateaus"]["binary_fsk_hint"],
            true
        );
    }

    let capped = triage_report(workspace, "one-clip", &["--max-clips", "1"]);
    let clips = capped["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 1);
    assert!(includes_burst(&clips[0], 910_000_007, BURSTS[1]));
}

#[test]
fn sweep_triage_retains_local_contrast_under_broadband_clip_pressure() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    capture_triage_fixture(
        workspace,
        TRIAGE_TARGETED_ARGS,
        TriageFixture::OverlappingBursts,
    );

    let peak_only = triage_report(
        workspace,
        "peak-only",
        &["--max-clips", "2", "--narrow-clips", "0"],
    );
    assert_eq!(peak_only["max_narrow_clips"], 0);
    let peaks = peak_only["clips"].as_array().unwrap();
    assert_eq!(peaks.len(), 2);
    assert!(
        peaks[0]["peak_excess_db"].as_f64().unwrap()
            >= peaks[1]["peak_excess_db"].as_f64().unwrap()
    );
    for clip in peaks {
        assert_eq!(clip["detector"], "connected_component");
        assert_eq!(clip["waveform"]["reason"], "event_wider_than_narrow_probe");
        let start = clip["event_start_sample"].as_u64().unwrap() as usize;
        let end = clip["event_end_sample_exclusive"].as_u64().unwrap() as usize;
        assert!((start..end).contains(&(STRONG_BROADBAND_START + TRIAGE_FFT_SAMPLES)));
    }

    let balanced = triage_report(workspace, "balanced", &["--max-clips", "2"]);
    assert_eq!(balanced["schema_version"], 2);
    assert_eq!(balanced["max_narrow_clips"], 1);
    let clips = balanced["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 2);
    let broad = clips
        .iter()
        .find(|clip| clip["detector"] == "connected_component")
        .unwrap();
    assert_eq!(broad["sha256"], peaks[0]["sha256"]);
    assert_eq!(broad["lower_hz"], peaks[0]["lower_hz"]);
    assert_eq!(broad["upper_hz"], peaks[0]["upper_hz"]);
    let narrow = clips
        .iter()
        .find(|clip| clip["detector"] == "adjacent_contrast")
        .unwrap();
    assert!(includes_burst(narrow, 910_000_007, MIXED_BURST));
    assert!(narrow["narrow_contrast_db"].as_f64().unwrap() >= 3.0);
    assert_eq!(narrow["waveform"]["status"], "measured");
    assert_eq!(
        narrow["waveform"]["evidence"]["frequency_plateaus"]["binary_fsk_hint"],
        true
    );

    let spare = triage_report(
        workspace,
        "spare-narrow-slots",
        &["--max-clips", "8", "--narrow-clips", "7"],
    );
    let eligible = spare["tunes"][0]["narrow_search"]["eligible_retained_count"]
        .as_u64()
        .unwrap();
    let retained: Vec<_> = spare["clips"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|clip| clip["detector"] == "adjacent_contrast")
        .collect();
    assert!(eligible > 7);
    assert!((1..7).contains(&retained.len()));
    let width =
        |clip: &Value| clip["upper_hz"].as_u64().unwrap() - clip["lower_hz"].as_u64().unwrap();
    // The shifted versions of the leading band overlap enough to be duplicates.
    let matching_width: Vec<_> = retained
        .into_iter()
        .filter(|clip| width(clip) == width(narrow))
        .collect();
    assert_eq!(matching_width.len(), 1);
    assert_eq!(matching_width[0]["lower_hz"], narrow["lower_hz"]);

    let control = tempfile::tempdir().unwrap();
    capture_triage_fixture(
        control.path(),
        TRIAGE_TARGETED_ARGS,
        TriageFixture::BroadbandOnly,
    );
    let broad_only = triage_report(control.path(), "balanced", &["--max-clips", "2"]);
    assert_eq!(
        broad_only["tunes"][0]["narrow_search"]["candidate_count"],
        0
    );
    let clips = broad_only["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 2);
    for clip in clips {
        assert_eq!(clip["detector"], "connected_component");
        assert_eq!(clip["waveform"]["reason"], "event_wider_than_narrow_probe");
    }
}

#[test]
fn sweep_triage_limits_analysis_to_the_requested_range_and_saved_prefix() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let iq = capture_triage_fixture(
        workspace,
        &[
            "sweep",
            "--lower-hz",
            "902000000",
            "--upper-hz",
            "913000000",
            "--dwell-ms",
            "12",
        ],
        TriageFixture::SeparateBursts,
    );
    let receipt = read_json(&workspace.join("scan/sweep.json"));
    let center_hz = receipt["tunes"][0]["observed_center_hz"].as_u64().unwrap();
    let report = triage_report(workspace, "triage", &[]);
    let clips = report["clips"].as_array().unwrap();
    assert!(
        clips
            .iter()
            .any(|clip| includes_burst(clip, center_hz, BURSTS[0]))
    );
    assert!(
        clips
            .iter()
            .all(|clip| clip["lower_hz"].as_u64().unwrap() < 913_000_000)
    );

    let capped = triage_report(workspace, "prefix", &["--max-samples-per-tune", "81921"]);
    let tune = &capped["tunes"][0];
    assert_eq!(tune["analyzed_samples"], 81_920);
    assert_eq!(
        tune["analyzed_iq_sha256"],
        format!("{:x}", Sha256::digest(&iq[..81_920 * 4]))
    );
    let clips = capped["clips"].as_array().unwrap();
    assert!(
        clips
            .iter()
            .any(|clip| includes_burst(clip, center_hz, BURSTS[0]))
    );
    assert!(
        clips
            .iter()
            .all(|clip| clip["end_sample_exclusive"].as_u64().unwrap() <= 81_920)
    );

    let shared_cap = triage_report(
        workspace,
        "shared-prefix",
        &["--max-total-samples", "163842"],
    );
    assert_eq!(shared_cap["tunes"], capped["tunes"]);
    assert_eq!(shared_cap["clips"], capped["clips"]);
}

#[test]
fn sweep_triage_rejects_inconsistent_receipt_without_publishing() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path();
    let output = run_sweep(workspace, ReceiverMode::Complete, SWEEP_ARGS);
    assert!(output.status.success());
    let receipt = workspace.join("scan/sweep.json");
    let mut record = read_json(&receipt);
    let observed_center = record["tunes"][1]["observed_center_hz"].as_u64().unwrap();
    record["tunes"][1]["observed_center_hz"] = json!(observed_center + 1);
    serde_json::to_writer(File::create(receipt).unwrap(), &record).unwrap();

    let output = triage(workspace, "triage", &[]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("invalid observed band geometry at tune-0002")
    );
    assert!(!workspace.join("triage").exists());
}
