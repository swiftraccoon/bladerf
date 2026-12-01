//! Compare independently labeled synthetic AIS bursts with CLI receipts.

use super::*;

const SCORE: [&str; 6] = [
    "sweep-scorecard",
    ".",
    "--reference",
    "truth.json",
    "--replay",
    "combined.json",
];

fn window(start_ms: usize, stop_ms: usize, expectation: Value) -> Value {
    json!({
        "pass_index": 1, "tune_directory": "tune-0001",
        "span": {"first_input_sample": start_ms * (RATE_HZ / 1000),
                 "end_input_sample_exclusive": stop_ms * (RATE_HZ / 1000)},
        "expectation": expectation
    })
}

fn truth(root: &Path, digest: &str, frequency: u64, windows: Vec<Value>) {
    write_json(
        root,
        "truth.json",
        json!({
            "schema_version": 1, "source_capture_sha256": digest, "protocol": "ais",
            "channel_frequency_hz": frequency, "windows": windows
        }),
    );
}

fn refused(root: &Path, options: &[&str], message: &str) {
    let mut args = SCORE.to_vec();
    args.extend_from_slice(options);
    args.extend(["--output", "refused.json"]);
    let output = run(root, &args);
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains(message), "{error}");
    assert!(!root.join("refused.json").exists());
}

#[test]
fn scorecard_distinguishes_decoding_from_coverage_and_verifies_the_selected_prefix() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let digest = write_sweep(root, &iq_fixture());
    let channel = CHANNELS_HZ[0];
    let decoded = report(
        root,
        &[
            "identify",
            "sweep",
            "combined",
            ".",
            "--ais-channel-hz",
            &channel.to_string(),
        ],
        "combined.json",
    );
    let known = json!({"kind": "transmission", "identifier": "012345678"});
    let quiet = json!({"kind": "negative"});
    // The generator places the valid burst at 4 ms and the deliberately corrupted one at 43 ms.
    truth(
        root,
        &digest,
        channel,
        vec![
            window(0, 2, quiet.clone()),
            window(2, 40, known.clone()),
            window(40, 73, known.clone()),
            window(73, 75, quiet.clone()),
        ],
    );
    let scored = report(root, &SCORE, "measured.json");
    let metrics = &scored["metrics"];
    assert_eq!(scored["verified_iq_samples"], SAMPLES);
    assert_eq!(metrics["coverage_fraction"], 1.0);
    assert_eq!(metrics["conditional_recovery_fraction"], 0.5);
    assert_eq!(metrics["monitored_negative_samples"], RATE_HZ * 4 / 1000);
    assert_eq!(metrics["false_identifications"], 0);
    assert_eq!(scored["windows"][1]["status"], "recovered");
    assert_eq!(scored["windows"][2]["status"], "missed");
    refused(
        root,
        &["--max-verify-samples", "1"],
        "exceed --max-verify-samples",
    );

    // Intentionally mislabel the entire fixture as negative to exercise the false-alarm numerator.
    truth(
        root,
        &digest,
        channel,
        vec![window(0, DWELL_MS, quiet.clone())],
    );
    let negative = report(root, &SCORE, "false.json");
    assert_eq!(negative["metrics"]["false_identifications"], 1);
    assert_eq!(
        negative["metrics"]["false_identifications_per_monitored_negative_receiver_hour"],
        48_000.0
    );
    assert!(negative["metrics"]["conditional_recovery_fraction"].is_null());

    for (hz, expected) in [(433_000_000, "uncovered"), (channel + 10_000, "skipped")] {
        truth(root, &digest, hz, vec![window(0, 10, quiet.clone())]);
        let score = report(root, &SCORE, &format!("{expected}.json"));
        assert_eq!(score["windows"][0]["status"], expected);
        assert!(
            score["metrics"]["false_identifications_per_monitored_negative_receiver_hour"]
                .is_null()
        );
    }
    truth(
        root,
        &digest,
        channel,
        vec![window(0, 10, quiet.clone()), window(9, 11, known.clone())],
    );
    refused(root, &[], "overlap");

    truth(
        root,
        &digest,
        channel,
        vec![window(0, 2, quiet), window(2, 40, known)],
    );
    let mut truncated = decoded.clone();
    let prefix = &mut truncated["ais"]["channels"][0]["attempts"][0]["replay"];
    prefix["frames"] = json!([]);
    prefix["omitted_valid_frames"] = json!(1);
    write_json(root, "combined.json", truncated);
    let unknown = report(root, &SCORE, "unknown.json");
    assert_eq!(unknown["metrics"]["unknown_negative_windows"], 1);
    assert_eq!(unknown["metrics"]["unknown_transmissions"], 1);
    assert!(unknown["metrics"]["conditional_recovery_fraction"].is_null());

    write_json(root, "combined.json", decoded);
    fs::OpenOptions::new()
        .write(true)
        .open(root.join(IQ_FILE))
        .unwrap()
        .write_all(&1_i16.to_le_bytes())
        .unwrap();
    refused(root, &[], "source IQ differs");
}
