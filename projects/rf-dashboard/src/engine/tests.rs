use super::*;
use std::time::{Duration, Instant};

fn fake_receiver(workspace: &Path, name: &str, body: &str) -> io::Result<()> {
    let directory = workspace.join("target/release");
    fs::create_dir_all(&directory)?;
    let program = directory.join(name);
    let planner = if name == "rf-observatory" {
        r#"for arg do
            if [ "$arg" = "--plan-only" ]; then
                if [ -f reject-plan ]; then echo "replay budget exceeded" >&2; exit 2; fi
                exit 0
            fi
        done"#
    } else {
        ""
    };
    fs::write(&program, format!("#!/bin/sh\nset -eu\n{planner}\n{body}\n"))?;
    fs::set_permissions(program, fs::Permissions::from_mode(0o700))
}

fn wait_for(engine: &Engine, predicate: impl Fn(&Session) -> bool) -> Session {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snapshot = engine.snapshot();
        if predicate(&snapshot) {
            return snapshot;
        }
        assert!(
            Instant::now() < deadline,
            "monitor did not reach expected state: {snapshot:?}"
        );
        thread::sleep(Duration::from_millis(25));
    }
}

const BOUNDARY_WORKER: &str = r#"
while [ "$1" != "--output" ]; do shift; done
sleep 0.1
mkdir "$2"
while [ ! -f "$2/finish" ]; do sleep 0.02; done
printf '{"published_segments":0}' > "$2/run.json"
"#;

// One synthetic frame gives a visit a visible report ordinal and a durable artifact.
const APRS_SWEEP: &str = r#"{"schema_version":1,"operation":"replay_saved_sweep","aprs":{"decoded_samples":10,"validated_frames":1,"channels":[{"channel_frequency_hz":144390000,"attempts":[{"replay":{"frames":[{"source":{"callsign":"LAB","ssid":0},"destination":{"callsign":"APRS","ssid":0},"digipeaters":[],"information_hex":"61","information_text":"a"}]}}]}]}}"#;

fn await_unlocked(file: &File) -> io::Result<()> {
    // During parallel fork/exec tests another child can briefly inherit the
    // owner's close-on-exec descriptors before replacing its process image.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(io::Error::other(error)),
        }
    }
}

#[test]
fn native_supervisor_retains_the_recovery_lock_through_exec() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("session.lock");
    let owner = File::create_new(&path)?;
    owner.lock()?;
    let observer = File::open(&path)?;
    let mut native =
        process::MonitorProcess::spawn(std::process::Command::new("sleep").arg("60"), &owner)?;
    drop(owner);
    assert!(matches!(
        observer.try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));
    native.group.terminate()?;
    await_unlocked(&observer)?;
    Ok(())
}

#[test]
fn cleanup_failure_keeps_the_owned_path_for_retry() -> io::Result<()> {
    let workspace = tempfile::tempdir()?;
    let scratch = scratch_directory(workspace.path())?;
    let path = scratch.path().to_owned();
    let moved = workspace.path().join("moved");
    fs::rename(&path, &moved)?;
    fs::write(&path, b"file in the way")?;
    let mut control = Control {
        scratch: Some(scratch.keep()),
        ..Control::default()
    };
    assert!(control.release().is_err());
    assert_eq!(control.scratch.as_ref().unwrap(), &path);
    fs::remove_file(&path)?;
    fs::rename(moved, &path)?;
    control.release()?;
    assert!(!path.exists());
    assert!(control.scratch.is_none());
    Ok(())
}

#[test]
fn panicked_worker_releases_its_lock_and_preserves_unarchived_input_on_drop() -> io::Result<()> {
    let workspace = tempfile::tempdir()?;
    let directory = scratch_directory(workspace.path())?.keep();
    let path = directory.join("session.lock");
    let lease = File::create_new(&path)?;
    lease.lock()?;
    let observer = File::open(&path)?;
    File::create_new(directory.join("archive-pending"))?;
    let source = directory.join("monitor");
    fs::create_dir(&source)?;
    fs::write(source.join("replay.json"), b"published source")?;
    let mut control = Control {
        thread: Some(thread::spawn(|| panic!("simulated worker failure"))),
        scratch: Some(directory),
        session_lock: Some(lease),
        ..Control::default()
    };
    assert!(
        control
            .release()
            .unwrap_err()
            .to_string()
            .contains("panicked")
    );
    await_unlocked(&observer)?;
    drop(control);
    assert_eq!(fs::read(source.join("replay.json"))?, b"published source");
    Ok(())
}

#[test]
fn overlapping_starts_share_one_receiver_and_early_stop_drains() -> io::Result<()> {
    let workspace = tempfile::tempdir()?;
    fake_receiver(workspace.path(), "digital-monitor", BOUNDARY_WORKER)?;
    let engine = Engine::new(workspace.path().to_owned())?;
    let (first, second) = thread::scope(|scope| {
        let first = scope.spawn(|| engine.start(ScanPlan::default()));
        let second = engine.start(ScanPlan::default());
        (first.join().unwrap(), second)
    });
    assert!(
        matches!((first, second), (Ok(()), Err(e)) | (Err(e), Ok(())) if e.kind() == io::ErrorKind::AlreadyExists)
    );
    engine.stop()?;
    let first = wait_for(&engine, |session| session.phase == Phase::Stopped);
    let previous = first.output.unwrap();
    assert!(!previous.exists());
    engine.start(ScanPlan::default())?;
    assert!(!previous.exists());
    let current = engine.snapshot().output.unwrap();
    engine.shutdown()?;
    assert!(!current.exists());
    assert!(engine.start(ScanPlan::default()).is_err());
    Ok(())
}

#[test]
fn reconfigure_validates_before_draining_and_reserves_the_new_session() -> io::Result<()> {
    let workspace = tempfile::tempdir()?;
    fake_receiver(workspace.path(), "digital-monitor", BOUNDARY_WORKER)?;
    let engine = Engine::new(workspace.path().into())?;
    let original = ScanPlan::default();
    let ble = serde_json::from_value(serde_json::json!({"ble":true}))?;
    assert_eq!(
        engine.reconfigure(ble).unwrap_err().kind(),
        io::ErrorKind::NotConnected
    );
    engine.start(original)?;
    let initial = engine.snapshot().output.unwrap();
    let empty = serde_json::from_value(serde_json::json!({}))?;
    assert_eq!(
        engine.reconfigure(empty).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    fake_receiver(workspace.path(), "rf-observatory", "exit 99")?;
    fs::write(workspace.path().join("reject-plan"), "")?;
    let sweep = serde_json::from_value(serde_json::json!({"lte":true}))?;
    let error = engine.reconfigure(sweep).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(error.to_string().contains("replay budget exceeded"));
    assert_eq!(engine.snapshot().phase, Phase::Running);
    engine.reconfigure(original)?;
    assert_eq!(engine.snapshot().output.as_ref(), Some(&initial));
    let (edit, start) = thread::scope(|scope| {
        let edit = scope.spawn(|| engine.reconfigure(ble));
        let start = engine.start(original);
        (edit.join().unwrap(), start)
    });
    edit?;
    assert_eq!(start.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    let current = engine.snapshot();
    assert_eq!(current.plan, ble);
    assert_eq!(current.phase, Phase::Running);
    assert_ne!(current.output.as_ref(), Some(&initial));
    assert!(!initial.exists());
    engine.stop()?;
    assert_eq!(
        engine.reconfigure(original).unwrap_err().kind(),
        io::ErrorKind::NotConnected
    );
    Ok(())
}

#[test]
fn failed_launch_and_child_errors_are_visible_and_retryable() -> io::Result<()> {
    let workspace = tempfile::tempdir()?;
    let engine = Engine::new(workspace.path().to_owned())?;
    assert_eq!(
        engine.start(ScanPlan::default()).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(engine.snapshot().phase, Phase::Failed);
    fake_receiver(
        workspace.path(),
        "digital-monitor",
        "printf '%04000d invalid receiver' 0 >&2; exit 7",
    )?;
    engine.start(ScanPlan::default())?;
    let error = wait_for(&engine, |s| s.phase == Phase::Failed)
        .error
        .unwrap();
    assert!(error.ends_with("invalid receiver"));
    assert!(error.len() < 2200);
    assert_eq!(
        engine.stop().unwrap_err().kind(),
        io::ErrorKind::NotConnected
    );
    Ok(())
}

#[test]
fn sweep_counts_survive_pruning_and_stop_after_a_complete_pass() -> io::Result<()> {
    let workspace = tempfile::tempdir()?;
    fs::write(workspace.path().join("sweep.json"), APRS_SWEEP)?;
    fake_receiver(
        workspace.path(),
        "rf-observatory",
        r#"
while [ "$1" != "--output" ]; do shift; done
mkdir "$2"
cp sweep.json "$2/replay.json"
"#,
    )?;
    let engine = Engine::new(workspace.path().to_owned())?;
    engine.start(serde_json::from_value(serde_json::json!({"aprs": true}))?)?;
    wait_for(&engine, |s| s.sweep_evidence.segments >= 3);
    engine.stop()?;
    let stopped = wait_for(&engine, |s| !s.phase.active());
    assert_eq!(stopped.phase, Phase::Stopped, "{:?}", stopped.error);
    assert_eq!(
        stopped.sweep_evidence.counts.validated["APRS"],
        stopped.sweep_evidence.segments
    );
    assert_eq!(fs::read_dir(stopped.output.unwrap())?.count(), 0);
    Ok(())
}

#[test]
fn mixed_session_revisits_both_bands_and_rebases_report_numbers() -> io::Result<()> {
    let workspace = tempfile::tempdir()?;
    fs::write(workspace.path().join("sweep.json"), APRS_SWEEP)?;
    fake_receiver(
        workspace.path(),
        "digital-monitor",
        r#"
case " $* " in *" --decode-wifi-ble=wifi "*) ;; *) exit 5 ;; esac
case " $* " in *" --segments 4 "*) ;; *) exit 6 ;; esac
while [ "$1" != "--output" ]; do shift; done
for n in 1 2 3 4; do
    segment=$(printf '%s/segments/%06d' "$2" "$n")
    mkdir -p "$segment"
    printf '{"schema_version":2,"operation":"rolling_survey_iq_release_intent","index":%d,"start_sample":%d,"num_samples":100,"center_frequency_hz":2437000000,"survey_candidates":{"components":1,"narrow_candidates":0},"validated_wifi_packets":0}' "$((n-1))" "$(((n-1)*100))" > "$segment/release.json"
done
"#,
    )?;
    fake_receiver(
        workspace.path(),
        "rf-observatory",
        r#"
while [ "$1" != "--output" ]; do shift; done
mkdir "$2"
cp sweep.json "$2/replay.json"
"#,
    )?;
    let engine = Engine::new(workspace.path().into())?;
    engine.start(serde_json::from_value(
        serde_json::json!({"wifi":true,"aprs":true}),
    )?)?;
    wait_for(&engine, |s| {
        s.sweep_evidence.segments >= 10 || s.phase == Phase::Failed
    });
    engine.stop()?;
    let stopped = wait_for(&engine, |s| !s.phase.active());
    assert_eq!(stopped.phase, Phase::Stopped, "{:?}", stopped.error);
    let recent = &stopped.sweep_evidence.recent;
    for (i, report) in recent.iter().enumerate() {
        assert_eq!(report.ordinal, 5 * (i as u64 + 1));
        assert!(report.start_sample.is_none());
        assert_eq!(report.counts.validated["APRS"], 1);
    }
    assert!(recent.len() >= 2);
    assert_eq!(stopped.sweep_evidence.counts.validated["Wi-Fi"], 0);
    assert!(stopped.active_visit.is_none());
    Ok(())
}

#[test]
fn capture_advances_on_radio_release_and_pauses_at_two_uncommitted_visits()
-> Result<(), Box<dyn std::error::Error>> {
    let workspace = tempfile::tempdir()?;
    fs::write(workspace.path().join("sweep.json"), APRS_SWEEP)?;
    fake_receiver(
        workspace.path(),
        "rf-observatory",
        r#"
while [ "$1" != "--output" ]; do shift; done
visit=$2
mkdir "$visit"
mkdir receiver || { echo "overlapping radio handles" >&2; exit 2; }
case "$visit" in
    *-00000001)
        while [ ! -f release-first ]; do sleep 0.01; done
        ;;
    *-00000002) touch second-started ;;
    *-00000003)
        touch third-started
        while [ ! -f finish-third ]; do sleep 0.01; done
        ;;
    *) touch overflow; exit 3 ;;
esac
rmdir receiver
echo '{"schema_version":1,"operation":"rx1_capture_released"}' > "$visit/release.tmp"
mv "$visit/release.tmp" "$visit/receiver-released.json"
case "$visit" in
    *-00000001) while [ ! -f finish-decoder ]; do sleep 0.01; done ;;
    *-00000002) while [ ! -f finish-second ]; do sleep 0.01; done ;;
esac
cp sweep.json "$visit/replay.json"
"#,
    )?;
    let engine = Engine::new(workspace.path().into())?;
    engine.start(serde_json::from_value(serde_json::json!({"aprs":true}))?)?;
    wait_for(&engine, |_| workspace.path().join("receiver").exists());
    thread::sleep(Duration::from_millis(150));
    assert!(!workspace.path().join("second-started").exists());
    fs::write(workspace.path().join("release-first"), [])?;
    let pending = wait_for(&engine, |s| {
        workspace.path().join("second-started").exists() && s.queue_full
    });
    assert!(pending.active_visit.is_none());
    assert_eq!(pending.processing_visits, 2);
    assert_eq!(pending.sweep_evidence.segments, 0);
    assert!(!workspace.path().join("third-started").exists());
    fs::write(workspace.path().join("finish-second"), [])?;
    let resuming = wait_for(&engine, |_| workspace.path().join("third-started").exists());
    assert_eq!(resuming.sweep_evidence.recent[0].ordinal, 2);
    assert!(!resuming.output.unwrap().join("visit-00000002").exists());
    engine.stop()?;
    fs::write(workspace.path().join("finish-decoder"), [])?;
    fs::write(workspace.path().join("finish-third"), [])?;
    let saved = wait_for(&engine, |s| !s.phase.active());
    assert_eq!(saved.phase, Phase::Stopped, "{:?}", saved.error);
    assert_eq!(saved.sweep_evidence.segments, 3);
    assert_eq!(
        saved
            .sweep_evidence
            .recent
            .iter()
            .map(|report| report.ordinal)
            .collect::<Vec<_>>(),
        [1, 2, 3]
    );
    assert_eq!(fs::read_dir(saved.output.unwrap())?.count(), 0);
    assert!(!workspace.path().join("overflow").exists());
    Ok(())
}

#[test]
fn continuous_releases_are_archived_and_acknowledged_without_a_browser()
-> Result<(), Box<dyn std::error::Error>> {
    let workspace = tempfile::tempdir()?;
    fake_receiver(
        workspace.path(),
        "digital-monitor",
        r#"
while [ "$1" != "--output" ]; do shift; done
for n in 2 1; do
    segment=$(printf '%s/segments/%06d' "$2" "$n")
    mkdir -p "$segment"
    printf '{"schema_version":2,"operation":"rolling_survey_iq_release_intent","index":%d,"start_sample":%d,"num_samples":100,"center_frequency_hz":2437000000,"survey_candidates":{"components":1,"narrow_candidates":0},"validated_wifi_packets":0}' "$((n-1))" "$(((n-1)*100))" > "$segment/receipt.tmp"
    mv "$segment/receipt.tmp" "$segment/release.json"
done
while [ ! -f "$2/segments/000001/archive.ack" ] || [ ! -f "$2/segments/000002/archive.ack" ]; do sleep 0.01; done
touch saved
while [ ! -f "$2/finish" ]; do sleep 0.01; done
echo '{"published_segments":2}' > "$2/run.json"
"#,
    )?;
    let engine = Engine::new(workspace.path().into())?;
    engine.start(serde_json::from_value(serde_json::json!({"wifi":true}))?)?;
    wait_for(&engine, |_| workspace.path().join("saved").exists());
    engine.stop()?;
    let saved = wait_for(&engine, |s| !s.phase.active());
    assert_eq!(saved.phase, Phase::Stopped, "{:?}", saved.error);
    assert_eq!(saved.sweep_evidence.segments, 2);
    assert!(!saved.output.unwrap().exists());
    Ok(())
}

#[test]
fn failed_sweep_validation_preserves_the_source_across_shutdown()
-> Result<(), Box<dyn std::error::Error>> {
    let workspace = tempfile::tempdir()?;
    fake_receiver(
        workspace.path(),
        "rf-observatory",
        r#"
while [ "$1" != "--output" ]; do shift; done
mkdir "$2"
echo broken > "$2/replay.json"
"#,
    )?;
    let engine = Engine::new(workspace.path().into())?;
    engine.start(serde_json::from_value(serde_json::json!({"aprs":true}))?)?;
    let failed = wait_for(&engine, |s| !s.phase.active());
    assert_eq!(failed.phase, Phase::Failed);
    let source = failed.output.unwrap();
    assert!(source.join("visit-00000001/replay.json").is_file());
    assert!(source.with_file_name("archive-pending").is_file());
    assert!(engine.shutdown().is_err());
    assert!(source.join("visit-00000001/replay.json").is_file());
    Ok(())
}

#[test]
fn malformed_release_does_not_admit_another_receiver() -> Result<(), Box<dyn std::error::Error>> {
    let workspace = tempfile::tempdir()?;
    fake_receiver(
        workspace.path(),
        "rf-observatory",
        r#"
while [ "$1" != "--output" ]; do shift; done
mkdir "$2"
case "$2" in *-00000001) ;; *) touch unsafe-handoff; exit 5 ;; esac
echo '{"schema_version":1,"operation":"not_a_release"}' > "$2/uncommitted"
mv "$2/uncommitted" "$2/receiver-released.json"
trap 'exit 7' INT
while :; do sleep 0.01; done
"#,
    )?;
    let engine = Engine::new(workspace.path().into())?;
    engine.start(serde_json::from_value(serde_json::json!({"aprs":true}))?)?;
    let failed = wait_for(&engine, |s| !s.phase.active());
    assert_eq!(failed.phase, Phase::Failed);
    assert!(
        failed
            .error
            .as_deref()
            .is_some_and(|error| error.contains("release receipt"))
    );
    assert!(!workspace.path().join("unsafe-handoff").exists());
    Ok(())
}
