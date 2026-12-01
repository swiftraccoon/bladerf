use super::*;
use crate::scan::ScanPlan;
use serde_json::{Value, json};
use std::fs;

fn direct_plan() -> ScanPlan {
    ScanPlan {
        ieee802154: false,
        ..ScanPlan::default()
    }
}

fn release(root: &Path, ordinal: u64, wifi: u64) -> Result<()> {
    let directory = root.join(format!("segments/{ordinal:06}"));
    fs::create_dir_all(&directory)?;
    let value = json!({
        "schema_version": 2, "operation": "rolling_survey_iq_release_intent",
        "index": ordinal - 1, "start_sample": (ordinal - 1) * 19_988_480, "num_samples": 19_988_480,
        "center_frequency_hz": 2_437_000_000u64,
        "survey_candidates": {"components": 7, "narrow_candidates": 1},
        "validated_wifi_packets": wifi, "validated_bluetooth_packets": 0
    });
    fs::write(directory.join("release.json"), serde_json::to_vec(&value)?)?;
    Ok(())
}

#[test]
fn release_rejects_wrong_center_and_missing_or_extra_decoder_coverage() -> Result<()> {
    let root = tempfile::tempdir()?;
    release(root.path(), 1, 0)?;
    for (mismatch, reason) in [
        (
            ScanPlan {
                center_mhz: 2412,
                ..direct_plan()
            },
            "capture center",
        ),
        (
            ScanPlan {
                wifi: false,
                ..direct_plan()
            },
            "decoder coverage",
        ),
        (ScanPlan::default(), "decoder coverage"),
    ] {
        assert!(
            read_release(&root.path().join("segments/000001"), 1, &mismatch)
                .unwrap_err()
                .to_string()
                .contains(reason)
        );
    }
    Ok(())
}

#[test]
fn rejects_older_receipts_and_oversized_or_indirect_files() -> Result<()> {
    let root = tempfile::tempdir()?;
    let directory = root.path().join("segments/000001");
    fs::create_dir_all(&directory)?;
    let receipt = directory.join("release.json");
    fs::write(
        &receipt,
        r#"{"schema_version":1,"operation":"rolling_survey_iq_release_intent","index":0,"start_sample":0}"#,
    )?;
    assert!(
        read_release(&directory, 1, &direct_plan())
            .unwrap_err()
            .to_string()
            .contains("rebuild digital-monitor")
    );
    assert!(read_json::<Value>(&receipt, 8).is_err());
    let link = root.path().join("linked.json");
    std::os::unix::fs::symlink(&receipt, &link)?;
    assert!(read_json::<Value>(&link, 4096).is_err());
    Ok(())
}

#[test]
fn count_overflow_preserves_the_previous_view() {
    let mut existing = Counts::default();
    existing.validated.insert("Wi-Fi".into(), u64::MAX);
    let mut incoming = Counts::default();
    incoming.validated.insert("Wi-Fi".into(), 1);
    incoming.validated.insert("Bluetooth LE".into(), 1);
    let original = existing.clone();
    assert!(existing.add(&incoming).is_err());
    assert_eq!(existing, original);
}
