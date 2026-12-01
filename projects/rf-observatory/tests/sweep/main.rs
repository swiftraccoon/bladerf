//! Exercise sweep publication and replay with a device-free receiver fixture.

mod bands;
mod capture;
mod coverage;
mod follow_up;
mod follow_up_analysis;
mod profiles;
mod series_activity;
mod timing;
mod triage;

use std::f64::consts::TAU;
use std::fs::{self, File};
use std::os::unix::fs::{FileExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const BINARY: &str = env!("CARGO_BIN_EXE_rf-observatory");
const SWEEP_ARGS: &[&str] = &[
    "sweep",
    "--lower-hz",
    "902000000",
    "--upper-hz",
    "928000000",
    "--dwell-ms",
    "1",
];
const SERIES_ARGS: &[&str] = &[
    "sweep",
    "--center-hz",
    "910000000",
    "--center-hz",
    "918000000",
    "--dwell-ms",
    "1",
    "--passes",
    "3",
];
const RECEIVER: &str = r#"#!/bin/sh
set -eu
test "$1" = --workspace
workspace="$2"
test "$3" = capture-sweep
shift 3
echo "fixture started"
centers=""
visits=""
dwell_overrides=""
passes=1
check_continuity=0
while [ "$#" -gt 0 ]; do
    case "$1" in
        --check-continuity) check_continuity=1; shift; continue ;;
        --center-hz) centers="$centers $2" ;;
        --visit-hz) visits="$visits $2" ;;
        --dwell-at) dwell_overrides="$dwell_overrides $2" ;;
        --passes) passes="$2" ;;
        --channel) channel="$2" ;;
        --gain) gain="$2" ;;
        --duration) duration="$2" ;;
        --output) output="$2" ;;
        *) exit 8 ;;
    esac
    shift 2
done
test "$output" = "$workspace/scan"
test "$channel" = "$(cat "$workspace/receiver-channel")"
test "$gain" = 31.5
case "$duration" in
    0.001) default_samples=20000 ;;
    0.012) default_samples=240000 ;;
    *) exit 8 ;;
esac
if [ -n "$dwell_overrides" ]; then
    printf 'fixture centers%s\nfixture dwells%s\nfixture default duration %s\n' \
        "$centers" "$dwell_overrides" "$duration"
fi
if [ -n "$visits" ]; then
    printf 'fixture visits%s\n' "$visits"
fi
visit_order="${visits:-$centers}"
mode=$(cat "$workspace/receiver-mode")
if [ "$check_continuity" -eq 1 ]; then
    test "$channel" = 1
    echo "fixture received --check-continuity"
fi
case "$mode" in
    checked|invalid-sample-timing|wrong-fpga-version) test "$check_continuity" -eq 1 ;;
esac
pass=1
while [ "$pass" -le "$passes" ]; do
    batch="$output"
    if [ "$passes" -gt 1 ]; then
        batch="$output/$(printf 'pass-%04d' "$pass")"
        mkdir -p "$batch"
    fi
    waveform="$workspace/waveform.sc16q11"
    readback_offset=7
    if [ "$mode" = series-activity ]; then
        waveform="$workspace/$(printf 'waveform-pass-%04d.sc16q11' "$pass")"
        readback_offset=$((7 - 5 * (pass - 1)))
    fi
    tune=0
    for center in $visit_order; do
        tune=$((tune + 1))
        samples="$default_samples"
        for dwell in $dwell_overrides; do
            if [ "${dwell%:*}" = "$center" ]; then
                samples=$((20000 * ${dwell#*:}))
                break
            fi
        done
        tune_name=$(printf 'tune-%04d' "$tune")
        directory="$batch/$tune_name"
        if [ "$tune" -eq 2 ]; then
            case "$mode:$pass" in
                failed:1|failed-second-pass:2)
                    mkdir "$directory"
                    echo "fixture failed at second tune" >&2
                    exit 9
                    ;;
                incomplete:1) exit 0 ;;
            esac
        fi
        mkdir "$directory"
        iq="$directory/wideband.sc16q11"
        selected="$workspace/waveform-$tune_name.sc16q11"
        if [ "$tune" -eq 1 ] && [ ! -f "$selected" ]; then
            selected="$waveform"
        fi
        if [ -f "$selected" ]; then
            cp "$selected" "$iq.tmp"
        else
            if [ "$passes" -gt 1 ]; then
                # Put both indices in the first Q11 pair before adding zeros.
                printf '%b' "$(printf '\\0%03o\\000\\0%03o\\000' "$pass" "$tune")" > "$iq.tmp"
            fi
            truncate -s "$((samples * 4))" "$iq.tmp"
        fi
        mv "$iq.tmp" "$iq"
        {
            cat <<EOF
{
  "format": "SC16_Q11",
  "dtype": "<i2",
  "interleave": "I,Q",
  "complex_scale": 2048,
  "frequency_hz": $((center + readback_offset)),
  "sample_rate_hz": 20000000,
  "bandwidth_hz": 20000000,
  "gain_db": 31.5,
  "gain_mode": "manual",
  "bias_tee_enabled": false,
  "channel": "RX$channel",
  "num_samples": $samples,
  "started_utc": "2000-01-01T00:00:00Z"
EOF
            case "$mode" in
                checked|invalid-sample-timing|wrong-fpga-version)
                    first_ns=$((50000000 * (pass - 1) + 20000000 * (tune - 1)))
                    end_ns=$((first_ns + samples * 50))
                    if [ "$mode" = invalid-sample-timing ]; then
                        end_ns=$((end_ns + 50))
                    fi
                    fpga_version=0.16.0
                    if [ "$mode" = wrong-fpga-version ]; then
                        fpga_version=0.15.0
                    fi
                    printf ',"fpga_version":"%s","required_fpga_version":"0.16.0"\n' \
                        "$fpga_version"
                    printf ',"sample_timing":{"first_sample_ns":%s,' "$first_ns"
                    printf '"end_sample_exclusive_ns":%s,"witness_samples":2048}\n' "$end_ns"
                    ;;
            esac
            printf '}\n'
        } > "$iq.json.tmp"
        mv "$iq.json.tmp" "$iq.json"
    done
    pass=$((pass + 1))
done
timing="$output/acquisition-timing.json"
case "$mode" in
    checked|timed|misordered-timing|series-activity)
        {
            printf '%s\n' '{"schema_version":1,"operation":"native_rf_sweep_timing",'
            if [ "$passes" -gt 1 ]; then
                printf '"passes":%s,\n' "$passes"
            fi
            dwells=$((tune * passes))
            last_start=$((500000 + (dwells - 1) * (dwells + 2) * 500000))
            if [ -n "$visits" ]; then
                last_start=$((500000 + (dwells - 1) * 2000000))
            fi
            printf '"device_ready_ns":200000,"device_closed_ns":%s,"dwells":[\n' \
                "$((last_start + 1900000))"
            start=500000
            spacing=2000000
            comma=""
            pass=1
            while [ "$pass" -le "$passes" ]; do
                for center in $visit_order; do
                    read_end=$((start + 1400000))
                    if [ "$mode" = misordered-timing ]; then
                        read_end=$((start + 350000))
                    fi
                    printf '%s{"requested_center_hz":%s,"started_ns":%s,"tuned_ns":%s,' \
                        "$comma" "$center" "$start" "$((start + 100000))"
                    printf '"files_ready_ns":%s,"stream_ready_ns":%s,"read_started_ns":%s,' \
                        "$((start + 200000))" "$((start + 300000))" "$((start + 400000))"
                    printf '"read_finished_ns":%s,"stream_closed_ns":%s,"published_ns":%s}\n' \
                        "$read_end" "$((start + 1550000))" "$((start + 1700000))"
                    start=$((start + spacing))
                    if [ -z "$visits" ]; then
                        spacing=$((spacing + 1000000))
                    fi
                    comma=,
                done
                pass=$((pass + 1))
            done
            printf '%s\n' ']}'
        } > "$timing.tmp"
        mv "$timing.tmp" "$timing"
        if [ "$passes" -gt 1 ]; then
            # Keep the simulated timestamp span inside the measured subprocess time.
            sleep 0.1
        fi
        ;;
    malformed-timing)
        printf '{' > "$timing"
        ;;
esac
"#;

enum ReceiverMode {
    Complete,
    Checked,
    InvalidSampleTiming,
    WrongFpgaVersion,
    Failed,
    Incomplete,
    Timed,
    MisorderedTiming,
    MalformedTiming,
    FailedSecondPass,
    SeriesActivity,
}

fn run_sweep(workspace: &Path, mode: ReceiverMode, arguments: &[&str]) -> Output {
    run_sweep_on_antenna(workspace, mode, arguments, 2)
}

fn run_sweep_on_antenna(
    workspace: &Path,
    mode: ReceiverMode,
    arguments: &[&str],
    antenna: u8,
) -> Output {
    fs::write(workspace.join("Cargo.toml"), "").unwrap();
    fs::create_dir_all(workspace.join("repos/bladeRF")).unwrap();
    let receiver = workspace.join("receiver");
    fs::write(&receiver, RECEIVER).unwrap();
    fs::set_permissions(&receiver, fs::Permissions::from_mode(0o700)).unwrap();
    let mode = match mode {
        ReceiverMode::Complete => "complete",
        ReceiverMode::Checked => "checked",
        ReceiverMode::InvalidSampleTiming => "invalid-sample-timing",
        ReceiverMode::WrongFpgaVersion => "wrong-fpga-version",
        ReceiverMode::Failed => "failed",
        ReceiverMode::Incomplete => "incomplete",
        ReceiverMode::Timed => "timed",
        ReceiverMode::MisorderedTiming => "misordered-timing",
        ReceiverMode::MalformedTiming => "malformed-timing",
        ReceiverMode::FailedSecondPass => "failed-second-pass",
        ReceiverMode::SeriesActivity => "series-activity",
    };
    fs::write(workspace.join("receiver-mode"), mode).unwrap();
    let antenna = antenna.to_string();
    fs::write(workspace.join("receiver-channel"), &antenna).unwrap();
    Command::new(BINARY)
        .current_dir(workspace)
        .arg("--workspace")
        .arg(workspace)
        .args(arguments)
        .args([
            "--antenna",
            &antenna,
            "--gain",
            "31.5",
            "--output",
            "scan",
            "--receiver",
        ])
        .arg(receiver)
        .output()
        .unwrap()
}

fn session_log(directory: &Path) -> String {
    let log = fs::read_to_string(directory.join("acquisition.log")).unwrap();
    assert_eq!(
        log.lines()
            .filter(|line| *line == "fixture started")
            .count(),
        1
    );
    log
}

fn read_json(path: &Path) -> Value {
    let file = File::open(path).unwrap_or_else(|error| panic!("open {}: {error}", path.display()));
    serde_json::from_reader(file)
        .unwrap_or_else(|error| panic!("parse {}: {error}", path.display()))
}

fn assert_validated_tune(directory: &Path, requested_center: u64, antenna: u8) {
    let readback = requested_center + 7;
    assert_eq!(
        fs::metadata(directory.join("wideband.sc16q11"))
            .unwrap()
            .len(),
        80_000
    );
    assert!(directory.join("wideband.sc16q11.json").is_file());
    let request = read_json(&directory.join("request.json"));
    assert_eq!(request["center_frequency_hz"], requested_center);
    assert_eq!(request["antenna_requested"], antenna);
    assert_eq!(request["gain_db_requested"], 31.5);
    let capture = read_json(&directory.join("capture.json"));
    assert_eq!(capture["frequency_hz"].as_f64(), Some(readback as f64));
    assert_eq!(capture["channel"], format!("RX{antenna}"));
    assert_eq!(capture["num_samples"], 20_000);
    let spectrum = read_json(&directory.join("spectrum.json"));
    assert_eq!(spectrum["operation"], "offline_rf_spectrum_survey");
    assert_eq!(spectrum["center_frequency_hz"], readback);
}

fn sweep_coverage(workspace: &Path, capture: &str, output: &str, arguments: &[&str]) -> Output {
    Command::new(BINARY)
        .current_dir(workspace)
        .args(["sweep-coverage", capture, "--output", output])
        .args(arguments)
        .output()
        .unwrap()
}

const PRIORITY_BAND: &str = "1089000000:1091000000";
const PRIORITY_ARGUMENTS: &[&str] = &[
    "--priority-band",
    "1089000000:1091000000:3",
    "--passes",
    "2",
    "--spectrum-output",
    "skip",
];

const TRIAGE_FIXTURE_SAMPLES: usize = 240_000;
const TRIAGE_FFT_SAMPLES: usize = 8_192;
const BURST_SAMPLES: usize = 2 * TRIAGE_FFT_SAMPLES;
const BURSTS: [(usize, i32, f64); 2] = [(32_768, -5_250_000, 42.0), (147_456, 5_250_000, 72.0)];
const MIXED_BURST: (usize, i32, f64) = (BURSTS[0].0, BURSTS[0].1, 56.0);
const STRONG_BROADBAND_START: usize = 16 * TRIAGE_FFT_SAMPLES;
const TRIAGE_TARGETED_ARGS: &[&str] = &[
    "sweep",
    "--center-hz",
    "910000000",
    "--center-hz",
    "918000000",
    "--dwell-ms",
    "12",
];

enum TriageFixture {
    SeparateBursts,
    OverlappingBursts,
    BroadbandOnly,
}

fn triage_fixture(fixture: TriageFixture) -> Vec<u8> {
    const INITIAL_SEED: u32 = 543_210;
    let mut seed = INITIAL_SEED;
    let noise = |seed: &mut u32| {
        *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from((*seed >> 27) as i16 - 16)
    };
    let bursts = match fixture {
        TriageFixture::SeparateBursts => &BURSTS[..],
        TriageFixture::OverlappingBursts => std::slice::from_ref(&MIXED_BURST),
        TriageFixture::BroadbandOnly => &[],
    };
    let mixed_start = MIXED_BURST.0;
    let mut iq = Vec::with_capacity(TRIAGE_FIXTURE_SAMPLES * 4);
    for index in 0..TRIAGE_FIXTURE_SAMPLES {
        let broadband_gain = if matches!(fixture, TriageFixture::SeparateBursts) {
            1.0
        } else {
            // Repeat the same noise block so whole-window scaling creates flat excess.
            if index.is_multiple_of(TRIAGE_FFT_SAMPLES) {
                seed = INITIAL_SEED;
            }
            if (STRONG_BROADBAND_START..STRONG_BROADBAND_START + BURST_SAMPLES).contains(&index) {
                80.0
            } else if (mixed_start..mixed_start + BURST_SAMPLES).contains(&index) {
                2.0
            } else {
                1.0
            }
        };
        let mut i = broadband_gain * noise(&mut seed);
        let mut q = broadband_gain * noise(&mut seed);
        for &(first_sample, center_offset_hz, amplitude) in bursts {
            if (first_sample..first_sample + BURST_SAMPLES).contains(&index) {
                let position = index - first_sample;
                let edge_distance = position.min(BURST_SAMPLES - position - 1).min(512);
                let gate = 0.5 - 0.5 * (TAU * edge_distance as f64 / 1024.0).cos();
                // Integrate alternating 320-sample frequency levels continuously.
                let cycle_position = position % 640;
                let keyed_phase = 32_000.0 * cycle_position.min(640 - cycle_position) as f64;
                let phase =
                    TAU * (f64::from(center_offset_hz) * index as f64 + keyed_phase) / 20_000_000.0;
                i += amplitude * gate * phase.cos();
                q += amplitude * gate * phase.sin();
            }
        }
        for component in [i, q] {
            iq.extend((component.round() as i16).to_le_bytes());
        }
    }
    iq
}

fn capture_triage_fixture(workspace: &Path, args: &[&str], fixture: TriageFixture) -> Vec<u8> {
    let iq = triage_fixture(fixture);
    fs::write(workspace.join("waveform.sc16q11"), &iq).unwrap();
    let output = run_sweep(workspace, ReceiverMode::Complete, args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    iq
}

fn triage_series(workspace: &Path, output_directory: &str, args: &[&str]) -> Output {
    Command::new(BINARY)
        .current_dir(workspace)
        .args([
            "triage-series",
            "--series-directory",
            "scan",
            "--output-directory",
        ])
        .arg(output_directory)
        .args(args)
        .output()
        .unwrap()
}

fn capture_triaged_series(workspace: &Path) -> Value {
    let iq = triage_fixture(TriageFixture::SeparateBursts);
    fs::write(workspace.join("waveform-pass-0001.sc16q11"), &iq).unwrap();
    let mut shifted = iq;
    shifted.rotate_right(TRIAGE_FFT_SAMPLES * 4);
    fs::write(workspace.join("waveform-pass-0002.sc16q11"), &shifted).unwrap();
    let mut args = TRIAGE_TARGETED_ARGS.to_vec();
    args.extend(["--passes", "3"]);
    let output = run_sweep(workspace, ReceiverMode::SeriesActivity, &args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let output = triage_series(workspace, "triage", &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    read_json(&workspace.join("triage/series-triage.json"))
}

const FOLLOW_UP_FFT_SAMPLES: usize = 1024;
const FOLLOW_UP_BURSTS: [(usize, usize); 2] = [(4, 6), (22, 31)];

fn analyze_follow_up(workspace: &Path, source: &Path, output: &str, extra: &[&str]) -> Output {
    Command::new(BINARY)
        .current_dir(workspace)
        .args([
            "analyze-follow-up",
            "--capture-directory",
            "scan",
            "--series-triage-report",
        ])
        .arg(source)
        .args(["--output-directory", output])
        .args(extra)
        .output()
        .unwrap()
}

fn triage(workspace: &Path, output_directory: &str, args: &[&str]) -> Output {
    Command::new(BINARY)
        .current_dir(workspace)
        .args([
            "triage-sweep",
            "--sweep-directory",
            "scan",
            "--output-directory",
        ])
        .arg(output_directory)
        .args(args)
        .output()
        .unwrap()
}

fn triage_report(workspace: &Path, output_directory: &str, args: &[&str]) -> Value {
    let output = triage(workspace, output_directory, args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    read_json(&workspace.join(output_directory).join("triage.json"))
}

fn preview_triage_follow_up(workspace: &Path, report: &Path, max_iq_bytes: u64) -> Output {
    Command::new(BINARY)
        .current_dir(workspace)
        .args(["sweep", "--triage-report"])
        .arg(report)
        .args(["--dwell-ms", "1", "--plan-only", "--max-iq-bytes"])
        .arg(max_iq_bytes.to_string())
        .output()
        .unwrap()
}
