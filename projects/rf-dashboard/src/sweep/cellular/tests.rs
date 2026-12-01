use super::*;
use serde_json::json;

fn plan() -> ScanPlan {
    ScanPlan {
        lte: true,
        nr: true,
        ..ScanPlan::default()
    }
}

fn lte() -> Value {
    let plan = plan();
    let observations = (0..3)
        .map(|i| {
            json!({"pss_start_channel_sample":128+i*9600,
        "subframe":(i%2)*5,"pss_score":0.91,"sss_score":0.87})
        })
        .collect::<Vec<_>>();
    let checks = (0..2)
        .map(|i| {
            json!({"pss_start_channel_sample":128+i*19200,
        "pss_observed":true,"carrier_offset_hz":0.5,"radio_frames":1,
        "mib":{"downlink_resource_blocks":25,"system_frame_number":312+i,
            "phich":{"duration":"normal","resource":"one"},
            "sib1_br_scheduled":true}})
        })
        .collect::<Vec<_>>();
    let cell = json!({"physical_cell_id":11,"longest_sync_run":3,"observations":observations,
        "system_information":[{"scheduling_entry_number":1,"occurrences":[{
            "system_information":{"sib2":{"pcch_config":{"default_paging_cycle_frames":64}},
            "sib5":{"inter_frequencies":[]}}}]}],
        "pbch":{"subframe_zero_observations":2,"scheduled_radio_frames":3,"complete_blocks":2,
        "confirmations":[{"antenna_ports":2,"checks":checks}]}});
    json!({"schema_version":1,"operation":"identify_lte_in_saved_sweeps",
        "lower_hz":plan.lte_range().0,"upper_hz":plan.lte_range().1,"replayed_iq_samples":1_000_000,
        "cell_reports":1,"pbch_cell_reports":1,"dwells":[{"tune_directory":"tune-0001",
        "status":"replayed","replay":{"carriers":[{"channel_frequency_hz":plan.lte_hz,
            "frequency_contexts":[{"band":13,"duplex":"fdd","downlink_earfcn":5230}],
            "pss_candidates":9,"omitted_pss_candidates":2,"sss_matches":3,
            "cells":[cell]}]}}]})
}

fn nr() -> Value {
    let plan = plan();
    let profile = json!({"ss_ref_hz":plan.nr_hz,"subcarrier_spacing_hz":plan.nr_scs_khz*1000});
    let cell = json!({"physical_cell_id":22,"matched_spacing_ms":20,
        "observations":[{"pss_start_channel_sample":752,"pss_score":0.94,"sss_score":0.96,"carrier_offset_hz":8.0},
        {"pss_start_channel_sample":77552,"pss_score":0.93,"sss_score":0.92,"carrier_offset_hz":7.0}]});
    let frame = json!({"physical_cell_id":22,"pss_start_channel_sample":752,
        "interpretations":[{"l_max":4,"dmrs_index":0,"dmrs_score":0.95,
        "mib":{"system_frame_number":88,"ssb_index":0,"common_subcarrier_spacing_hz":15000,
            "k_ssb":3,"sib1_associated":true,"cell_barred":false,"pdcch_config_sib1":19}}]});
    json!({"schema_version":2, "operation":"identify_nr_in_saved_sweeps","profiles":[{"gscn":1578,"profile":profile,"covered_dwells":1,"replayed_samples":2_000_000}],
        "work":{"replayed_iq_samples":2_000_000},"cell_reports":1,"pbch_reports":1,
        "dwells":[{"tune_directory":"tune-0002","status":"replayed","replay":{"channels":[{
        "profile":profile,"frequency_contexts":[{"band":71,"duplex":"fdd","gscn":1578}],
        "pss_candidates":8,"omitted_pss_candidates":1,"sss_matches":2,
        "cells":[cell],"pbch":{"status":"checked","examined_observations":2,
        "omitted_observations":0,
        "ssb_measurements":[{"physical_cell_id":22,"ssb_index":0,"l_max":4,
            "interpretation_count":1,"strongest_dmrs_score":0.95,"mean_dmrs_score":0.95}],
        "sib1":[{"physical_cell_id":22,"sib1":{
            "plmns":[{"mcc":[3,1,0],"mnc":[2,6,0]}],
            "tracking_area_code":77,"cell_identity":305419896,
            "downlink_config_common":{"pcch_config":{"default_paging_cycle_frames":64}}}}],
        "system_information":[{"physical_cell_id":22,"scheduling_entry_number":1,"occurrences":[{
            "physical_cell_id":22,
            "system_information":{"sib2":{},"sib4":{}}}]}],
        "frames":[frame]}}]}}]})
}

type Rows = Vec<(String, String, Value, String, Option<u64>)>;

fn project(lte: Value, nr: Value, plan: ScanPlan) -> Result<(Counts, Rows)> {
    let mut counts = Counts::default();
    let mut rows = Vec::new();
    collect(
        serde_json::from_value(lte)?,
        serde_json::from_value(nr)?,
        &plan,
        &mut counts,
        &mut Vec::new(),
        &mut |frame, fields, tune| {
            rows.push((
                frame.message.clone(),
                tune.unwrap().to_owned(),
                serde_json::from_str(fields.get())?,
                frame.kind.key(),
                frame.frequency_hz,
            ));
            Ok(())
        },
    )?;
    Ok((counts, rows))
}

#[test]
fn checked_cells_preserve_synchronization_measurements_and_broadcast_contents() -> Result<()> {
    let (lte, nr) = (lte(), nr());
    let lte_cell = &lte["dwells"][0]["replay"]["carriers"][0]["cells"][0];
    let nr_channel = &nr["dwells"][0]["replay"]["channels"][0];
    let (counts, rows) = project(lte.clone(), nr.clone(), plan())?;
    assert_eq!((counts.validated["LTE"], counts.validated["5G NR"]), (1, 1));
    assert_eq!(rows.len(), 2);
    assert!(rows[0].0.contains("25 resource blocks (5 MHz)"));
    assert!(rows[0].0.contains("2 antenna port(s)"));
    assert!(rows[0].0.contains("PHICH normal/one"));
    assert!(rows[0].0.contains("SIB1-BR scheduled"));
    assert!(rows[0].0.contains("SI SIB2/SIB5"));
    assert!(rows[0].0.contains("PCCH 64"));
    assert!(rows[1].0.contains("system frame 88"));
    assert!(rows[1].0.contains("SSB 0"));
    assert!(rows[1].0.contains("kSSB 3"));
    assert!(rows[1].0.contains("SI SIB2/SIB4"));
    assert!(rows[1].0.contains("PCCH 64"));
    assert_eq!(
        (rows[0].3.as_str(), rows[1].3.as_str()),
        ("lte-si", "nr-si")
    );
    assert_eq!(
        (rows[0].4, rows[1].4),
        (Some(751_000_000), Some(631_350_000))
    );
    assert_eq!(rows[0].1, "tune-0001");
    assert_eq!(rows[0].2["physical_cell_id"], lte_cell["physical_cell_id"]);
    assert_eq!(rows[0].2["observations"], lte_cell["observations"]);
    assert_eq!(rows[0].2["pbch"], lte_cell["pbch"]);
    assert_eq!(rows[0].2["channel_frequency_hz"], 751_000_000);
    assert_eq!(rows[0].2["frequency_contexts"][0]["band"], 13);
    assert_eq!(rows[0].2["omitted_pss_candidates"], 2);
    assert_eq!(rows[1].1, "tune-0002");
    assert_eq!(rows[1].2["gscn"], 1578);
    assert_eq!(rows[1].2["frequency_contexts"][0]["band"], 71);
    assert_eq!(rows[1].2["pbch"], nr_channel["pbch"]);
    assert_eq!(
        rows[1].2["observations"],
        nr_channel["cells"][0]["observations"]
    );
    Ok(())
}

#[test]
fn status_only_coverage_preserves_cells_and_quiet_work_differs_from_short_dwells() -> Result<()> {
    let (mut lte, mut nr) = (lte(), nr());
    lte["dwells"][0]["replay"]["carriers"][0]["cells"][0]["pbch"]["confirmations"] = json!([]);
    lte["pbch_cell_reports"] = json!(0);
    lte["dwells"][0]["replay"]["carriers"][0]["cells"][0]["system_information"] = json!([]);
    nr["dwells"][0]["replay"]["channels"][0]["pbch"] = json!({"status":"outside_guarded_sideband"});
    nr["pbch_reports"] = json!(0);
    let (_, rows) = project(lte.clone(), nr.clone(), plan())?;
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (rows[0].3.as_str(), rows[1].3.as_str()),
        ("lte-sync", "nr-sync")
    );
    assert!(
        rows.iter()
            .all(|(summary, _, _, _, _)| !summary.contains("MIB"))
    );
    assert_eq!(rows[1].2["pbch"]["status"], "outside_guarded_sideband");
    lte["dwells"][0]["replay"]["carriers"] = json!([]);
    lte["cell_reports"] = json!(0);
    nr["dwells"][0] = json!({"tune_directory":"tune-0002","status":"short_dwell","profiles":[nr["profiles"][0]["profile"]]});
    nr["work"]["replayed_iq_samples"] = json!(0);
    nr["cell_reports"] = json!(0);
    let (quiet, rows) = project(lte, nr, plan())?;
    assert_eq!(quiet.validated.get("LTE"), Some(&0));
    assert!(!quiet.validated.contains_key("5G NR"));
    assert!(rows.is_empty());
    Ok(())
}

#[test]
fn raster_reports_preserve_each_carrier_and_profile_frequency() -> Result<()> {
    let raster_plan = ScanPlan {
        lte_raster: true,
        nr_raster: true,
        nr_scs30: true,
        ..plan()
    };
    let mut lte_report = lte();
    lte_report["lower_hz"] = json!(raster_plan.lte_lower_hz);
    lte_report["upper_hz"] = json!(raster_plan.lte_upper_hz);
    let mut second_carrier = lte_report["dwells"][0]["replay"]["carriers"][0].clone();
    second_carrier["channel_frequency_hz"] = json!(746_000_000);
    second_carrier["cells"][0]["physical_cell_id"] = json!(12);
    second_carrier["cells"][0]["duplex"] = json!("tdd");
    second_carrier["cells"][0]["cyclic_prefix"] = json!("normal");
    lte_report["dwells"][0]["replay"]["carriers"]
        .as_array_mut()
        .unwrap()
        .push(second_carrier);
    lte_report["cell_reports"] = json!(2);
    lte_report["pbch_cell_reports"] = json!(2);

    let mut nr_report = nr();
    let second_profile = json!({"ss_ref_hz":632_450_000,"subcarrier_spacing_hz":30000});
    nr_report["profiles"].as_array_mut().unwrap().push(json!({
        "gscn":1580,"profile":second_profile,
        "covered_dwells":1,"replayed_samples":2_000_000
    }));
    let second_channel = json!({
        "profile":second_profile,
        "cells":[{"physical_cell_id":23,"matched_spacing_ms":20,
            "observations":[
                {"pss_start_channel_sample":900,"pss_score":0.9,"sss_score":0.9,"carrier_offset_hz":0.0},
                {"pss_start_channel_sample":154500,"pss_score":0.9,"sss_score":0.9,"carrier_offset_hz":0.0}]}],
        "pbch":{"status":"outside_guarded_sideband"}
    });
    nr_report["dwells"][0]["replay"]["channels"]
        .as_array_mut()
        .unwrap()
        .push(second_channel);
    nr_report["cell_reports"] = json!(2);

    let (_, rows) = project(lte_report, nr_report, raster_plan)?;
    assert_eq!(rows.len(), 4);
    assert_eq!(
        rows.iter().map(|row| row.4).collect::<Vec<_>>(),
        [
            Some(751_000_000),
            Some(746_000_000),
            Some(631_350_000),
            Some(632_450_000)
        ]
    );
    assert!(rows[1].0.starts_with("TDD downlink"));
    assert_eq!(rows[3].2["gscn"], 1580);
    assert_eq!(rows[3].3, "nr-sync");
    Ok(())
}

#[test]
fn rejects_unselected_carriers_mismatched_reports_and_orphaned_broadcasts() {
    let plan = plan();
    let wrong_lte = ScanPlan {
        lte_hz: plan.lte_hz + 100_000,
        ..plan
    };
    let wrong_nr = ScanPlan {
        nr_scs_khz: 30,
        ..plan
    };
    assert!(project(lte(), nr(), wrong_lte).is_err());
    assert!(project(lte(), nr(), wrong_nr).is_err());
    assert!(project(lte(), Value::Null, plan).is_err());
    let mut foreign = lte();
    foreign["operation"] = json!("another_operation");
    assert!(project(foreign, nr(), plan).is_err());
    let mut unsupported = nr();
    unsupported["schema_version"] = json!(1);
    assert!(project(lte(), unsupported, plan).is_err());
    let mut bad = lte();
    bad["pbch_cell_reports"] = json!(0);
    assert!(project(bad, nr(), plan).is_err());
    let mut bad = nr();
    bad["dwells"][0]["replay"]["channels"][0]["pbch"]["frames"][0]["physical_cell_id"] = json!(99);
    bad["pbch_reports"] = json!(0);
    assert!(project(lte(), bad, plan).is_err());
}

#[test]
fn multiple_cells_keep_their_own_identity_activity_and_filter_kind() -> Result<()> {
    let mut lte_report = lte();
    lte_report["cell_reports"] = json!(2);
    lte_report["pbch_cell_reports"] = json!(2);
    let cells = lte_report["dwells"][0]["replay"]["carriers"][0]["cells"]
        .as_array_mut()
        .unwrap();
    let lte_fingerprint = json!({"reference_physical_cell_id":11, "cfo_offset_hz":-31.5, "timing_drift_offset_ppm":0.25});
    let mut second_lte = cells[0].clone();
    second_lte["physical_cell_id"] = json!(12);
    second_lte["differential_fingerprint"] = lte_fingerprint.clone();
    cells.push(second_lte);

    let mut report = nr();
    report["cell_reports"] = json!(2);
    report["pbch_reports"] = json!(2);
    let channel = &mut report["dwells"][0]["replay"]["channels"][0];
    let mut other = channel["cells"][0].clone();
    other["physical_cell_id"] = json!(11);
    channel["cells"].as_array_mut().unwrap().insert(0, other);
    let nr_fingerprint = json!({"reference_physical_cell_id":11, "cfo_offset_hz":87.25, "timing_drift_offset_ppm":-0.125});
    channel["cells"][1]["differential_fingerprint"] = nr_fingerprint.clone();
    let mut other_frame = channel["pbch"]["frames"][0].clone();
    other_frame["physical_cell_id"] = json!(11);
    channel["pbch"]["frames"]
        .as_array_mut()
        .unwrap()
        .push(other_frame);
    channel["pbch"]["paging"] =
        json!([{"physical_cell_id":22, "summary":{"ng_5g_s_tmsi_records":2}}]);
    let (_, rows) = project(lte_report, report, plan())?;
    assert_eq!(rows.len(), 4);
    assert!(rows[0].2.get("differential_fingerprint").is_none());
    assert_eq!(rows[1].2["physical_cell_id"], 12);
    assert_eq!(rows[1].2["differential_fingerprint"], lte_fingerprint);
    let older = &rows[2];
    assert!(older.2.get("differential_fingerprint").is_none());
    assert_eq!(older.3, "nr-mib");
    assert!(older.2["pbch"].get("sib1").is_none());
    let active = &rows[3];
    assert_eq!(active.2["physical_cell_id"], 22);
    assert_eq!(active.2["differential_fingerprint"], nr_fingerprint);
    assert_eq!(active.3, "nr-mixed");
    assert_eq!(active.2["pbch"]["sib1"][0]["physical_cell_id"], 22);
    assert!(active.0.contains("5G-S-TMSI 2"));
    Ok(())
}
