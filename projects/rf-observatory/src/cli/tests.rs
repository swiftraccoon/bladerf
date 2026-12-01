//! Command structure, bounds and dispatch regressions.

use super::*;
use clap::CommandFactory;

#[test]
fn dense_survey_is_opt_in_and_conflicts_with_an_explicit_window_count() {
    let args = |extra: &[&str]| {
        Cli::try_parse_from(
            ["rf-observatory", "survey", "input.sc16q11"]
                .into_iter()
                .chain(extra.iter().copied()),
        )
        .map(|cli| cli.command)
    };
    assert!(matches!(
        args(&[]).unwrap(),
        Action::Survey(Survey {
            dense: false,
            windows: 128,
            ..
        })
    ));
    assert!(matches!(
        args(&["--dense"]).unwrap(),
        Action::Survey(Survey { dense: true, .. })
    ));
    assert!(args(&["--dense", "--windows", "128"]).is_err());
    assert!(args(&["--events"]).is_err());
    assert!(matches!(
        args(&["--dense", "--events"]).unwrap(),
        Action::Survey(Survey {
            events: true,
            include_band_edges: false,
            active_window_ranges: false,
            ..
        })
    ));
    assert!(args(&["--dense", "--include-band-edges"]).is_err());
    assert!(args(&["--dense", "--overlap-events"]).is_err());
    assert!(args(&["--dense", "--active-window-ranges"]).is_err());
    assert!(args(&["--events", "--active-window-ranges"]).is_err());
    assert!(matches!(
        args(&["--dense", "--events", "--include-band-edges"]).unwrap(),
        Action::Survey(Survey {
            events: true,
            include_band_edges: true,
            ..
        })
    ));
    assert!(matches!(
        args(&["--dense", "--events", "--overlap-events"]).unwrap(),
        Action::Survey(Survey {
            overlap_events: true,
            ..
        })
    ));
    assert!(matches!(
        args(&["--dense", "--events", "--active-window-ranges"]).unwrap(),
        Action::Survey(Survey {
            active_window_ranges: true,
            ..
        })
    ));
}

fn profile2_capture_arguments(receiver: &'static str) -> Vec<&'static str> {
    vec![
        "rf-observatory",
        "capture-profile2",
        "--receiver",
        receiver,
        "--center-hz",
        "98100000",
        "--gain-db",
        "40",
        "--phase-0",
        "0x01234567",
        "--phase-1",
        "2309737967",
        "--phase-2",
        "0x80000001",
        "--phase-3",
        "3735928559",
        "--manifest",
        "manifest.json",
        "--manifest-sha256",
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        "--adapter",
        "bladerf-profile2-adapter",
        "--adapter-sha256",
        "123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0",
        "--library",
        "libbladeRF.so.2",
        "--library-sha256",
        "23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01",
        "--stock-image",
        "stock.rbf",
        "--serial",
        "0123456789abcdef0123456789abcdef",
        "--output",
        "private/session",
    ]
}

#[test]
fn channel_selection_bounds_and_quantized_duplicates_are_rejected() {
    assert!(station_words(98_000_000, &[92.0, 96.0, 100.0, 104.0]).is_ok());
    for stations in [
        vec![],
        vec![f64::NAN],
        vec![80.0],
        vec![98.0, 98.0 + 0.00000000001],
        vec![92.0; 5],
    ] {
        assert!(station_words(98_000_000, &stations).is_err());
    }
    assert!(center_hz(f64::INFINITY).is_err());
}
#[test]
fn tiny_capture_fails_before_files_or_native_binary_access() {
    let temp = tempfile::tempdir().unwrap();
    let Action::Capture(args) = Cli::try_parse_from([
        "rf-observatory",
        "capture",
        "--duration",
        "0.000001",
        "--output",
        "new-output",
    ])
    .unwrap()
    .command
    else {
        panic!("capture")
    };
    assert!(capture(temp.path(), args, &AtomicBool::new(false)).is_err());
    assert!(!temp.path().join("new-output").exists());
}
#[test]
fn native_profile2_action_requires_every_identity_argument() {
    assert!(Cli::try_parse_from(["rf-observatory", "verify-profile2-native-adapter"]).is_err());
    let cli = Cli::try_parse_from([
        "rf-observatory",
        "verify-profile2-native-adapter",
        "--adapter",
        "/opt/bladerf-profile2-adapter",
        "--library",
        "/opt/libbladeRF.so.2",
        "--sha256",
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        "--serial",
        "0123456789abcdef0123456789abcdef",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Action::VerifyProfile2NativeAdapter { timeout, .. } if timeout == 2.0
    ));

    assert!(matches!(
        Cli::try_parse_from(["rf-observatory", "verify-profile2-adapter"])
            .unwrap()
            .command,
        Action::VerifyProfile2Adapter { timeout, .. } if timeout == 2.0
    ));
}

#[test]
fn offline_profile2_image_action_requires_manifest_and_external_digest() {
    assert!(Cli::try_parse_from(["rf-observatory", "verify-profile2-image"]).is_err());
    assert!(
        Cli::try_parse_from([
            "rf-observatory",
            "verify-profile2-image",
            "--manifest",
            "manifest.json",
        ])
        .is_err()
    );
    let cli = Cli::try_parse_from([
        "rf-observatory",
        "verify-profile2-image",
        "--manifest",
        "manifest.json",
        "--manifest-sha256",
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    ])
    .unwrap();
    assert!(matches!(cli.command, Action::VerifyProfile2Image { .. }));
}

#[test]
fn profile2_file_validation_has_a_separate_offline_action() {
    assert!(Cli::try_parse_from(["rf-observatory", "validate-profile2"]).is_err());
    assert!(matches!(
        Cli::try_parse_from([
            "rf-observatory",
            "validate-profile2",
            "saved-profile2.frames",
        ])
        .unwrap()
        .command,
        Action::ValidateProfile2 { .. }
    ));
}

#[test]
fn profile2_analysis_is_an_explicit_offline_data_prefix_action() {
    assert!(Cli::try_parse_from(["rf-observatory", "analyze-profile2"]).is_err());
    let default = Cli::try_parse_from([
        "rf-observatory",
        "analyze-profile2",
        "saved-profile2.frames",
    ])
    .unwrap();
    assert!(matches!(
        default.command,
        Action::AnalyzeProfile2(AnalyzeProfile2 {
            max_data_records: None,
            output: None,
            ..
        })
    ));
    assert!(
        Cli::try_parse_from([
            "rf-observatory",
            "analyze-profile2",
            "saved-profile2.frames",
            "--max-data-records",
            "0",
        ])
        .is_err()
    );

    let cli = Cli::try_parse_from([
        "rf-observatory",
        "analyze-profile2",
        "saved-profile2.frames",
        "--max-data-records",
        "100000",
        "--output",
        "private/profile2-analysis",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Action::AnalyzeProfile2(AnalyzeProfile2 {
            max_data_records: Some(100_000),
            ..
        })
    ));

    let mut command = Cli::command();
    let action = command
        .find_subcommand_mut("analyze-profile2")
        .expect("profile-2 analysis action");
    let help = action.render_long_help().to_string().to_lowercase();
    for required in [
        "offline",
        "bounded memory",
        "complete file",
        "prefix",
        "data records",
        "opens no device",
        "--max-data-records",
        "--output",
    ] {
        assert!(help.contains(required), "missing help text: {required}");
    }
}

#[test]
fn profile2_capture_requires_an_explicit_receiver_and_complete_identity() {
    assert!(Cli::try_parse_from(["rf-observatory", "capture-profile2"]).is_err());

    let cli = Cli::try_parse_from(profile2_capture_arguments("rx1")).unwrap();
    assert!(matches!(cli.command, Action::CaptureProfile2(_)));
    let cli = Cli::try_parse_from(profile2_capture_arguments("rx2")).unwrap();
    assert!(matches!(cli.command, Action::CaptureProfile2(_)));

    for required in [
        "--receiver",
        "--center-hz",
        "--gain-db",
        "--phase-0",
        "--phase-1",
        "--phase-2",
        "--phase-3",
        "--manifest",
        "--manifest-sha256",
        "--adapter",
        "--adapter-sha256",
        "--library",
        "--library-sha256",
        "--stock-image",
        "--serial",
        "--output",
    ] {
        let mut incomplete = profile2_capture_arguments("rx1");
        let index = incomplete
            .iter()
            .position(|argument| *argument == required)
            .unwrap();
        incomplete.drain(index..=index + 1);
        assert!(
            Cli::try_parse_from(incomplete).is_err(),
            "accepted command without {required}"
        );
    }

    for receiver in ["both", "rx0", "rx3"] {
        assert!(Cli::try_parse_from(profile2_capture_arguments(receiver)).is_err());
    }
}

#[test]
fn profile2_capture_help_exposes_only_the_receive_only_ram_surface() {
    let mut command = Cli::command();
    let action = command
        .find_subcommand_mut("capture-profile2")
        .expect("profile-2 capture action");
    let help = action.render_long_help().to_string().to_lowercase();
    for required in [
        "ram-load",
        "rx1",
        "rx2",
        "does not identify",
        "receive-only",
        "never flashes",
        "transmit",
        "bias tee",
        "claims the selected bladerf usb interface",
        "changes its rx configuration",
        "restores the frozen stock image",
    ] {
        assert!(help.contains(required), "missing help text: {required}");
    }

    let argument_ids = action
        .get_arguments()
        .map(|argument| argument.get_id().as_str())
        .collect::<Vec<_>>();
    for forbidden in [
        "antenna",
        "device",
        "tx",
        "transmit",
        "flash",
        "bias_tee",
        "loopback",
        "custom_image",
        "image_role",
        "sample_rate",
        "bandwidth",
        "stock_sha256",
    ] {
        assert!(!argument_ids.contains(&forbidden));
    }
    for forbidden_option in [
        "--antenna",
        "--device",
        "--tx",
        "--transmit",
        "--flash",
        "--bias-tee",
        "--loopback",
        "--custom-image",
        "--image-role",
        "--sample-rate",
        "--bandwidth",
        "--stock-sha256",
    ] {
        assert!(!help.contains(forbidden_option));
    }
    let receiver = action
        .get_arguments()
        .find(|argument| argument.get_id() == "receiver")
        .expect("required receiver argument");
    assert!(receiver.is_required_set());
    assert!(receiver.get_default_values().is_empty());

    let root_help = Cli::command().render_long_help().to_string();
    assert!(root_help.contains("Workspace root used to resolve relative command paths"));
}
