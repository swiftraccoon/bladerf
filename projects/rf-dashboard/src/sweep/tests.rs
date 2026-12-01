use super::*;
use crate::evidence::FRAME_LIMIT;
use serde_json::{Value, json};

fn all() -> ScanPlan {
    ScanPlan {
        aprs: true,
        ais: true,
        adsb: true,
        tpms: true,
        ook: true,
        ..ScanPlan::default()
    }
}

fn channel(frequency: u64, frames: Vec<Value>) -> Value {
    json!({"decoded_samples":1000,"validated_frames":frames.len(),"channels":[{"channel_frequency_hz":frequency,"attempts":[{"replay":{"frames":frames}}]}]})
}

fn dwell(frequency: u64, frames: Vec<Value>) -> Value {
    json!({"channel_frequency_hz":frequency, "replayed_dwells":1, "validated_frames":frames.len(),"dwells":[{"status":"short_dwell"},{"status":"replayed","replay":{"frames":frames}}]})
}

fn read(report: &Value, ordinal: u64, plan: &ScanPlan) -> Result<Segment> {
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("replay.json"), serde_json::to_vec(report)?)?;
    read_pass(dir.path(), ordinal, plan)
}

fn aprs() -> Value {
    json!({"source":{"callsign":"LAB","ssid":2},"destination":{"callsign":"APRS","ssid":0},
        "digipeaters":[{"callsign":"WIDE1","ssid":1,"repeated":true}],"information_hex":"6869","information_text":"hi"})
}

fn replay(plan: &ScanPlan) -> Value {
    json!({"schema_version":1, "operation":"replay_saved_sweep",
        "aprs":channel(plan.aprs_hz,vec![aprs();FRAME_LIMIT+2]),
        "ais":channel(plan.ais_hz,vec![json!({"mmsi":"012345678","message_type":14,"repeat_indicator":1,"payload_hex":"3902f18538042831","safety_text":"AB 1"})]),
        "adsb":dwell(1_090_000_000,vec![
            json!({"frame_hex":"8d4840d6202cc371c32ce0576098","downlink_format":17,"address_field":"4840d6","type_code":4,"callsign":"KLM1023"}),
            json!({"frame_hex":"9600abcd20501020304050262c5f","downlink_format":18,"control_field":6,"address_field":"00abcd","type_code":4})]),
        "tpms":dwell(plan.tpms_hz,vec![json!({"model":"pmv_c210","id":246,"temperature_c":15,"pressure_quarter_psi":121,"status":0})]),
        "ook":{"channel_frequency_hz":plan.ook_hz,"replayed_dwells":1,"validated_frame_copies":3,"dwells":[{"status":"replayed","replay":{"transmissions":[{"id":null,"valid_copies":3,"model":"govee_h5054","event":"water_leak","event_code":2,"event_data":0}]}}]},
        "lora":{"replayed_dwells":1,"candidate_count":1,"dwells":[{"replay":{"profiles":[{"channel_hz":plan.lora_hz,"bandwidth_hz":plan.lora_bandwidth_hz,"spreading_factor":plan.lora_sf,"candidates":[{"first_up_window":1,"up_windows":7,"delimiter_window":9,"down_peak_fraction":0.84}]}]}}]}})
}

#[test]
fn mixed_pass_preserves_source_roles_payload_and_fair_detail() -> Result<()> {
    let plan = all();
    let pass = read(&replay(&plan), 1, &plan)?;
    assert_eq!(pass.frames.len(), FRAME_LIMIT);
    let first = &pass.frames[..6];
    assert!(first[..5].iter().map(|frame| frame.kind.key()).eq([
        "aprs-other",
        "ais-14",
        "adsb-4",
        "tpms-c210",
        "ook-govee-leak",
    ]));
    assert_eq!(first[0].transmitter.as_deref(), Some("AX.25 LAB-2"));
    assert!(first[0].message.contains("APRS,WIDE1-1* · hi"));
    let record: Value = serde_json::from_str(first[0].detail.as_deref().unwrap())?;
    assert_eq!(record, aprs());
    assert_eq!(first[1].transmitter.as_deref(), Some("MMSI 012345678"));
    assert!(first[1].message.contains("AB 1"));
    assert_eq!(first[2].transmitter.as_deref(), Some("ICAO 4840d6"));
    assert!(first[2].message.contains("KLM1023"));
    assert!(first[3].message.contains("30.25 psi"));
    assert!(first[4].transmitter.is_none());
    assert!(first[4].message.contains("water leak"));
    assert!(
        !pass
            .frames
            .iter()
            .any(|f| f.kind.protocol().contains("preamble"))
    );
    let rebroadcast = pass
        .frames
        .iter()
        .find(|frame| frame.message.contains("DF18"))
        .unwrap();
    assert!(rebroadcast.transmitter.is_none());
    assert!(rebroadcast.message.contains("reported address 00abcd"));
    assert_eq!(pass.counts.validated["APRS"], FRAME_LIMIT as u64 + 2);
    Ok(())
}

#[test]
fn aprs_type_uses_the_information_octet_even_on_binary_reports() -> Result<()> {
    let plan = ScanPlan {
        aprs: true,
        ..ScanPlan::default()
    };
    let mut frame = aprs();
    frame["information_hex"] = json!("3e6c616221fff87e00");
    frame["information_text"] = Value::Null;
    let report = json!({"schema_version":1,"operation":"replay_saved_sweep","aprs":channel(plan.aprs_hz,vec![frame])});
    let segment = read(&report, 1, &plan)?;
    assert_eq!(segment.frames[0].kind.key(), "aprs-status");
    Ok(())
}

#[test]
fn selection_rejects_unrequested_sections_tuning_and_impossible_counts() -> Result<()> {
    let plan = ScanPlan {
        aprs: true,
        ..ScanPlan::default()
    };
    let report = json!({"schema_version":1,"operation":"replay_saved_sweep","aprs":channel(plan.aprs_hz,vec![])});
    let mut evidence = Evidence::default();
    for ordinal in (1..=RECENT_LIMIT as u64 + 3).rev() {
        record_pass(&mut evidence, read(&report, ordinal, &plan)?)?;
    }
    assert!(evidence.recent.is_empty());
    assert_eq!(evidence.segments, RECENT_LIMIT as u64 + 3);
    assert_eq!(evidence.counts.validated["APRS"], 0);
    assert_eq!(evidence.counts.validated.len(), 1);
    assert!(read(&report, 1, &all()).is_err());
    let mut changed = report.clone();
    changed["ais"] = channel(plan.ais_hz, vec![]);
    assert!(read(&changed, 1, &plan).is_err());
    changed = report.clone();
    changed["aprs"]["channels"][0]["channel_frequency_hz"] = json!(1);
    assert!(read(&changed, 1, &plan).is_err());
    changed = report;
    changed["aprs"]["decoded_samples"] = json!(0);
    changed["aprs"]["validated_frames"] = json!(1);
    assert!(read(&changed, 1, &plan).is_err());
    Ok(())
}

#[test]
fn recent_findings_survive_quiet_intervals_and_out_of_order_decode() -> Result<()> {
    let plan = ScanPlan {
        aprs: true,
        ..ScanPlan::default()
    };
    let report = json!({"schema_version":1, "operation":"replay_saved_sweep","aprs":channel(plan.aprs_hz,vec![aprs()])});
    let positive = read(&report, 1, &plan)?;
    let mut evidence = Evidence::default();
    let retained = u64::try_from(RECENT_LIMIT)?;
    for ordinal in (1..=retained + 2).rev() {
        record_pass(
            &mut evidence,
            Segment {
                ordinal,
                ..positive.clone()
            },
        )?;
    }
    for ordinal in retained + 3..=retained * 3 {
        record_pass(
            &mut evidence,
            Segment {
                ordinal,
                ..Segment::default()
            },
        )?;
    }
    assert_eq!(evidence.segments, retained * 3);
    assert_eq!(evidence.counts.validated["APRS"], retained + 2);
    assert_eq!(evidence.recent.len(), RECENT_LIMIT);
    assert!(
        evidence
            .recent
            .iter()
            .map(|r| r.ordinal)
            .eq(3..=retained + 2)
    );
    Ok(())
}

#[test]
fn checked_sensor_readings_show_measurements_and_preserve_full_record() -> Result<()> {
    let plan = ScanPlan {
        ook: true,
        ..ScanPlan::default()
    };
    let records = json!([
        {"model":"acurite_iris","id":1187,"channel":0,"battery_ok":true,"wind_rotations_per_four_seconds":24,"reading":{"kind":"temperature","temperature_deci_f":720,"humidity_percent":45},"message_type":56,"valid_copies":2},
        {"model":"acurite_tower","id":5283,"channel":0,"battery_ok":true,"temperature_deci_c":234,"humidity_percent":null,"valid_copies":1},
        {"model":"acurite_atlas","id":322,"channel":1,"wind_mph":12,"battery_ok":true,"reading":{"kind":"light","uv_index":6,"illuminance_lux":22110},"lightning":{"strike_count":22,"distance_code":2},"valid_copies":1},
        {"model":"lacrosse_tx141th_bv2","id":231,"channel":1,"temperature_deci_c":-200,"humidity_percent":10,"first_input_sample":2100,"valid_copies":1}
    ]);
    let report = json!({"schema_version":1, "operation":"replay_saved_sweep","ook":{"channel_frequency_hz":plan.ook_hz,"replayed_dwells":1,"validated_frame_copies":5,"dwells":[{"status":"replayed","replay":{"transmissions":records}}]}});
    let segment = read(&report, 1, &plan)?;
    let frames = segment.frames;
    assert!(frames[0].message.contains("72.0 °F · 45% RH"));
    assert!(frames[1].message.contains("23.4 °C · battery OK"));
    assert!(frames[2].message.contains("UV index 6 · 22110 lx"));
    assert!(frames[2].message.contains("22 strikes · distance code 2"));
    assert!(frames[3].message.contains("-20.0 °C · 10% RH"));
    assert_eq!(
        frames[3].transmitter.as_deref(),
        Some("Power-cycle session 0xe7")
    );
    assert_eq!(
        serde_json::from_str::<Value>(frames[3].detail.as_deref().unwrap())?,
        records[3]
    );
    Ok(())
}
