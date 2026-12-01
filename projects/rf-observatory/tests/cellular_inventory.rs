//! Exercise persistent cellular inventory updates from saved reports.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};

fn lte_report(cell_identity: Option<u64>, resource_blocks: u64, imsi_records: u64) -> Value {
    let sib1 = cell_identity.map(|identity| {
        json!({
            "sib1": {
                "plmns": [{"mcc": [3, 1, 0], "mnc": [2, 6, 0], "reserved_for_operator_use": false}],
                "tracking_area_code": 42,
                "cell_identity": identity,
                "cell_barred": false,
                "intra_freq_reselection": true,
                "csg_indication": false,
                "csg_identity": null,
                "q_rx_lev_min": -70,
                "q_rx_lev_min_offset": null,
                "p_max": null,
                "freq_band_indicator": 13,
                "scheduling": [{"periodicity_frames": 16, "sib_types": ["sibType3"]}],
                "tdd_subframe_assignment": null,
                "tdd_special_subframe_patterns": null,
                "si_window_length_ms": 20,
                "system_info_value_tag": 3
            },
            "mcs": 3,
            "transport_block_bits": 1000,
            "aggregation": 8,
            "first_cce": 0
        })
    });
    json!({
        "schema_version": 1,
        "operation": "identify_lte_in_saved_iq",
        "center_frequency_hz": 751000000,
        "channel_frequency_hz": 751000000,
        "frequency_contexts": [{"band": 13, "duplex": "fdd", "downlink_earfcn": 5230}],
        "analyzed_samples": 2000000,
        "cells": [{
            "physical_cell_id": 179,
            "duplex": "fdd",
            "cyclic_prefix": "normal",
            "longest_sync_run": 3,
            "measurements": {
                "strongest_pss_score": 0.91,
                "strongest_sss_score": 0.87,
                "mean_pss_score": 0.83,
                "mean_sss_score": 0.79,
                "mean_carrier_offset_hz": 120.0,
                "min_carrier_offset_hz": 90.0,
                "max_carrier_offset_hz": 150.0,
                "timing_drift_ppm": 0.4,
                "max_timing_residual_channel_samples": 1.5
            },
            "observations": [{}, {}, {}],
            "pbch": {
                "confirmations": [{
                    "antenna_ports": 2,
                    "checks": [{
                        "mib": {
                            "downlink_resource_blocks": resource_blocks,
                            "phich": {"duration": "normal", "resource": "one"},
                            "system_frame_number": 12,
                            "scheduling_info_sib1_br": 0,
                            "sib1_br_scheduled": false,
                            "system_info_unchanged_br": false
                        }
                    }]
                }]
            },
            "sib1": sib1,
            "paging": [{
                "system_frame_number": 12,
                "subframe": 4,
                "summary": {
                    "s_tmsi_records": 2,
                    "imsi_records": imsi_records,
                    "ng_5g_s_tmsi_records": 0,
                    "full_i_rnti_records": 0,
                    "extension_unknown_records": 0,
                    "ps_domain_records": 2,
                    "cs_domain_records": 0,
                    "system_info_modification": false,
                    "etws_indication": false
                }
            }],
            "rar": []
        }]
    })
}

fn write_json(root: &Path, name: &str, value: &Value) {
    fs::write(root.join(name), serde_json::to_vec_pretty(value).unwrap()).unwrap();
}

fn update(root: &Path, output: &str, observed_at: u64, reports: &[&str], dry_run: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rf-observatory"));
    command.current_dir(root).args([
        "cellular-inventory",
        "update",
        "--state",
        "inventory.json",
        "--output",
        output,
        "--observed-at-unix-ms",
        &observed_at.to_string(),
    ]);
    if dry_run {
        command.arg("--dry-run");
    }
    command.args(reports).output().unwrap()
}

fn read_json(root: &Path, name: &str) -> Value {
    serde_json::from_slice(&fs::read(root.join(name)).unwrap()).unwrap()
}

fn finding_kinds(update: &Value) -> Vec<&str> {
    update["cells"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|cell| cell["findings"].as_array().unwrap())
        .filter_map(|finding| finding["kind"].as_str())
        .collect()
}

#[test]
fn promotes_a_physical_cell_to_its_global_identity_and_deduplicates_reports() {
    let root = tempfile::tempdir().unwrap();
    write_json(root.path(), "sync.json", &lte_report(None, 50, 0));
    let first = update(
        root.path(),
        "first-update.json",
        1_000,
        &["sync.json"],
        false,
    );
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let state = read_json(root.path(), "inventory.json");
    assert_eq!(state["cells"].as_array().unwrap().len(), 1);
    assert_eq!(state["cells"][0]["identity"]["basis"], "physical");

    write_json(root.path(), "sib1.json", &lte_report(Some(12_345), 50, 1));
    let second = update(
        root.path(),
        "second-update.json",
        2_000,
        &["sib1.json"],
        false,
    );
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    let second_update = read_json(root.path(), "second-update.json");
    assert!(finding_kinds(&second_update).contains(&"identity_linked_to_global_identity"));
    assert!(finding_kinds(&second_update).contains(&"imsi_paging_observed"));
    let state = read_json(root.path(), "inventory.json");
    let cells = state["cells"].as_array().unwrap();
    assert_eq!(cells.len(), 1);
    assert_eq!(cells[0]["first_observed_at_unix_ms"], 1_000);
    assert_eq!(cells[0]["last_observed_at_unix_ms"], 2_000);
    assert_eq!(cells[0]["observation_count"], 2);
    assert_eq!(cells[0]["identity"]["plmns"][0], "310-260");
    assert_eq!(cells[0]["identity"]["tracking_area_code"], 42);
    assert_eq!(cells[0]["identity"]["cell_identity"], 12_345);

    let duplicate = update(
        root.path(),
        "duplicate-update.json",
        3_000,
        &["sib1.json"],
        false,
    );
    assert!(duplicate.status.success());
    let update = read_json(root.path(), "duplicate-update.json");
    assert_eq!(update["sources"][0]["duplicate"], true);
    let state = read_json(root.path(), "inventory.json");
    assert_eq!(state["cells"][0]["observation_count"], 2);
    assert_eq!(state["cells"][0]["last_observed_at_unix_ms"], 2_000);
}

#[test]
fn separates_a_reassigned_physical_identity_and_reports_configuration_changes() {
    let root = tempfile::tempdir().unwrap();
    write_json(root.path(), "first.json", &lte_report(Some(111), 50, 0));
    assert!(
        update(
            root.path(),
            "first-update.json",
            1_000,
            &["first.json"],
            false
        )
        .status
        .success()
    );

    write_json(root.path(), "second.json", &lte_report(Some(222), 50, 0));
    let reassigned = update(
        root.path(),
        "second-update.json",
        2_000,
        &["second.json"],
        false,
    );
    assert!(reassigned.status.success());
    let second_update = read_json(root.path(), "second-update.json");
    assert!(finding_kinds(&second_update).contains(&"physical_identity_reassigned"));
    assert_eq!(second_update["new_cells"], 1);
    assert_eq!(second_update["cells"][0]["status"], "new");
    let state = read_json(root.path(), "inventory.json");
    assert_eq!(state["cells"].as_array().unwrap().len(), 2);

    write_json(root.path(), "changed.json", &lte_report(Some(222), 75, 0));
    let changed = update(
        root.path(),
        "third-update.json",
        3_000,
        &["changed.json"],
        false,
    );
    assert!(changed.status.success());
    let update = read_json(root.path(), "third-update.json");
    assert!(finding_kinds(&update).contains(&"configuration_changed"));
    assert!(!finding_kinds(&update).contains(&"physical_identity_reassigned"));
}

#[test]
fn dry_run_extracts_nr_sib1_from_a_combined_replay_shape_without_writing_state() {
    let root = tempfile::tempdir().unwrap();
    let report = json!({
        "schema_version": 1,
        "operation": "replay_saved_sweep",
        "nr": {
            "schema_version": 1,
            "operation": "identify_nr_in_saved_sweeps",
            "dwells": [{
                "selected_samples": 4000000,
                "status": "replayed",
                "replay": {
                    "channels": [{
                        "profile": {"ss_ref_hz": 631350000, "subcarrier_spacing_hz": 15000},
                        "frequency_contexts": [{"band": 71, "duplex": "fdd"}],
                        "cells": [{
                            "physical_cell_id": 321,
                            "matched_spacing_ms": 20,
                            "measurements": {
                                "strongest_pss_score": 0.95,
                                "strongest_sss_score": 0.9,
                                "mean_pss_score": 0.8,
                                "mean_sss_score": 0.75,
                                "mean_carrier_offset_hz": -40.0,
                                "min_carrier_offset_hz": -50.0,
                                "max_carrier_offset_hz": -30.0,
                                "timing_drift_ppm": -0.2,
                                "max_timing_residual_channel_samples": 1.0
                            },
                            "observations": [{}, {}]
                        }],
                        "pbch": {
                            "status": "checked",
                            "frames": [{
                                "physical_cell_id": 321,
                                "interpretations": [{
                                    "l_max": 4,
                                    "mib": {
                                        "system_frame_number": 100,
                                        "half_frame": 0,
                                        "ssb_index": 0,
                                        "common_subcarrier_spacing_hz": 15000,
                                        "k_ssb": 4,
                                        "sib1_associated": true,
                                        "dmrs_type_a_position": 2,
                                        "pdcch_config_sib1": {
                                            "control_resource_set_zero": 6,
                                            "search_space_zero": 4
                                        },
                                        "cell_barred": false,
                                        "intra_freq_reselection_allowed": true
                                    }
                                }]
                            }],
                            "sib1": {
                                "physical_cell_id": 321,
                                "sib1": {
                                    "plmns": [
                                        {"mcc": [3, 1, 0], "mnc": [2, 6]},
                                        {"mcc": null, "mnc": [4, 8, 0]}
                                    ],
                                    "tracking_area_code": 77,
                                    "ranac": 4,
                                    "cell_identity": 987654321,
                                    "cell_reserved_for_operator_use": false,
                                    "q_rx_lev_min": -60
                                }
                            },
                            "paging": [{
                                "physical_cell_id": 321,
                                "summary": {
                                    "ng_5g_s_tmsi_records": 3,
                                    "full_i_rnti_records": 1
                                },
                                "short_message_indicator": 0,
                                "short_message": 0
                            }],
                            "rar": [{
                                "physical_cell_id": 321,
                                "ra_rnti": 12,
                                "summary": {
                                    "backoff_indicator": 2,
                                    "entries": [{"rapid": 7, "distance_bin_500m": 1}]
                                }
                            }]
                        }
                    }]
                }
            }]
        }
    });
    write_json(root.path(), "nr.json", &report);
    let result = update(root.path(), "dry-update.json", 4_000, &["nr.json"], true);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(!root.path().join("inventory.json").exists());
    let update = read_json(root.path(), "dry-update.json");
    assert_eq!(update["state_written"], false);
    assert_eq!(update["cells"].as_array().unwrap().len(), 1);
    assert_eq!(
        update["cells"][0]["identity"]["plmns"],
        json!(["310-26", "310-480"])
    );
    assert_eq!(update["cells"][0]["identity"]["cell_identity"], 987_654_321);
    assert!(finding_kinds(&update).contains(&"new_cell"));
}

#[test]
fn rejects_an_existing_update_output_before_creating_state() {
    let root = tempfile::tempdir().unwrap();
    write_json(root.path(), "lte.json", &lte_report(Some(111), 50, 0));
    fs::write(root.path().join("update.json"), b"already here").unwrap();
    let result = update(root.path(), "update.json", 1_000, &["lte.json"], false);
    assert!(!result.status.success());
    assert!(!root.path().join("inventory.json").exists());
}

#[test]
fn rejects_a_foreign_json_file_as_inventory_state() {
    let root = tempfile::tempdir().unwrap();
    write_json(root.path(), "lte.json", &lte_report(Some(111), 50, 0));
    write_json(
        root.path(),
        "inventory.json",
        &json!({"schema_version": 99, "operation": "something_else"}),
    );
    let result = update(root.path(), "update.json", 1_000, &["lte.json"], false);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("cellular inventory"));
}

fn ingest(root: &Path, filename: &str, at: u64, report: &Value) -> Value {
    write_json(root, filename, report);
    let output = Command::new(env!("CARGO_BIN_EXE_rf-observatory"))
        .current_dir(root)
        .args([
            "cellular-inventory",
            "update",
            "--state",
            "inventory.json",
            "--observed-at-unix-ms",
            &at.to_string(),
            filename,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("stdout contains exactly one update report")
}

#[test]
fn shared_plmns_are_global_aliases_and_tac_changes_preserve_the_cell() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut report = lte_report(Some(1234), 50, 0);
    let sib = &report["cells"][0]["sib1"]["sib1"];
    let first = sib["plmns"][0].clone();
    let mut second = first.clone();
    second["mnc"] = json!([0, 1]);
    ingest(root, "first", 1000, &report);
    report["cells"][0]["sib1"]["sib1"]["plmns"] = json!([second, first]);
    report["cells"][0]["sib1"]["sib1"]["tracking_area_code"] = json!(777);
    let expanded = ingest(root, "expanded", 2000, &report);
    assert!(!finding_kinds(&expanded).contains(&"physical_identity_reassigned"));
    report["cells"][0]["sib1"]["sib1"]["plmns"] = json!([second]);
    ingest(root, "shared", 3000, &report);
    let state = read_json(root, "inventory.json");
    let cells = state["cells"].as_array().unwrap();
    assert_eq!(cells.len(), 1);
    assert_eq!(cells[0]["observation_count"], 3);
    assert_eq!(cells[0]["identity"]["tracking_area_code"], 777);
    assert_eq!(cells[0]["global_aliases"].as_array().unwrap().len(), 2);

    // Archival replays can arrive after newer observations. Their evidence
    // belongs in history and must not move the current physical identity back.
    report["cells"][0]["physical_cell_id"] = json!(2);
    report["cells"][0]["sib1"]["sib1"]["tracking_area_code"] = json!(10);
    ingest(root, "historical", 500, &report);
    let state = read_json(root, "inventory.json");
    let entry = &state["cells"][0];
    assert_eq!(entry["first_observed_at_unix_ms"], 500);
    assert_eq!(entry["last_observed_at_unix_ms"], 3000);
    assert_eq!(entry["identity"]["physical_cell_id"], 179);
    assert_eq!(entry["identity"]["tracking_area_code"], 777);
    assert_eq!(entry["physical_cell_ids"], json!([2, 179]));
}

#[test]
fn ignores_unchecked_exposure_and_separates_paging_and_rar_searches() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut report = lte_report(Some(10), 50, 0);
    report["analyzed_samples"] = json!(200_000_000);
    report["cells"][0]["paging"] = json!([]);
    ingest(root, "unchecked", 1000, &report);
    let state = read_json(root, "inventory.json");
    assert_eq!(
        state["cells"][0]["activity"]["checked_paging"]["airtime_us"],
        0
    );
    let page = lte_report(None, 50, 0)["cells"][0]["paging"][0].clone();
    report["cells"][0]["paging"] = json!(vec![page.clone(); 10]);
    report["cells"][0]["activity_coverage"] =
        json!({"paging_checked_us":500_000,"rar_checked_us":0});
    let first = ingest(root, "checked", 2000, &report);
    assert!(!finding_kinds(&first).contains(&"paging_rate_spike"));
    report["cells"][0]["paging"] = json!([page]);
    report["cells"][0]
        .as_object_mut()
        .unwrap()
        .remove("activity_coverage");
    ingest(root, "legacy-counts", 3000, &report);
    let state = read_json(root, "inventory.json");
    let activity = &state["cells"][0]["activity"];
    assert_eq!(activity["paging"]["messages"], 11);
    assert_eq!(
        activity["checked_paging"],
        json!({"messages":10,"airtime_us":500_000})
    );
    assert_eq!(activity["checked_rar"]["airtime_us"], 0);
}

#[test]
fn counts_a_gsm_synchronization_without_an_optional_bcch_array() {
    let temp = tempfile::tempdir().unwrap();
    let report = json!({"schema_version":1,"operation":"identify_gsm_bcch_in_saved_iq",
    "channel_frequency_hz":941400000,"cells":[{
        "synchronization":{"bsic":19,"bcc":3,"ncc":2,"frame_number":52},
        "carrier_offset_hz":0.0,"synchronization_score":0.95
    }]});
    let result = ingest(temp.path(), "gsm", 1000, &report);
    assert_eq!(result["sources"][0]["cell_observations"], 1);
    assert_eq!(result["cells"][0]["identity"]["bsic"], 19);
    assert_eq!(result["cells"][0]["identity"]["basis"], "physical");
}

#[test]
fn rejects_incompatible_reports_and_state_without_publishing_changes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let report = lte_report(Some(4321), 50, 0);
    ingest(root, "valid", 1000, &report);
    let original = fs::read(root.join("inventory.json")).unwrap();
    for (key, value) in [
        ("schema_version", json!(999)),
        ("operation", json!("foreign")),
        ("cells", json!({})),
        ("cells", json!([{"physical_cell_id": 179}])),
    ] {
        let mut foreign = report.clone();
        foreign[key] = value;
        write_json(root, "foreign", &foreign);
        let failed = update(root, "denied", 2000, &["foreign"], false);
        assert!(!failed.status.success());
        assert_eq!(fs::read(root.join("inventory.json")).unwrap(), original);
        assert!(!root.join("denied").exists());
    }
    write_json(
        root,
        "inventory.json",
        &json!({"schema_version":1,"operation":"cellular_inventory_state"}),
    );
    let legacy = fs::read(root.join("inventory.json")).unwrap();
    let failed = update(root, "denied", 2000, &["valid"], false);
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("rebuild"));
    assert_eq!(fs::read(root.join("inventory.json")).unwrap(), legacy);
}

#[test]
fn attributes_nr_schema_two_broadcasts_and_searched_slots_to_each_pci() {
    let root = tempfile::tempdir().unwrap();
    let cell = |pci| {
        json!({"physical_cell_id": pci, "matched_spacing_ms": 20,
        "observations": [{"pss_start_channel_sample": 0}, {"pss_start_channel_sample": 76800}]})
    };
    let sib = |pci, identity| {
        json!({"physical_cell_id": pci, "sib1": {
        "plmns": [{"mcc": [3, 1, 0], "mnc": [2, 6]}], "cell_identity": identity}})
    };
    let channel = json!({
        "profile": {"ss_ref_hz": 630000000, "subcarrier_spacing_hz": 30000},
        "cells": [cell(1), cell(2)],
        "pbch": {
            "status": "checked",
            "sib1": [sib(2, 92), sib(1, 41)],
            "system_information": [{"physical_cell_id": 2, "scheduling_entry_number": 1,
                "occurrences": [{"physical_cell_id": 2, "system_information": {"sib2": {"q_hyst_index": 1}}}]}],
            "activity_exposure": [
                {"physical_cell_id": 2, "slot_duration_us": 500, "paging_slots": 6, "rar_slots": 0},
                {"physical_cell_id": 1, "slot_duration_us": 500, "paging_slots": 0, "rar_slots": 4}],
            "paging": [{"physical_cell_id": 2, "system_frame_number": 6, "slot": 2,
                "summary": {"ng_5g_s_tmsi_records": 2}}],
            "rar": [{"physical_cell_id": 1, "system_frame_number": 6, "slot": 3,
                "ra_rnti": 12, "summary": {"entries":[{"rapid":3}]}}]
        }
    });
    let report = json!({"schema_version": 1, "operation": "replay_saved_sweep", "nr":{
        "schema_version": 2, "operation": "identify_nr_in_saved_sweeps",
        "dwells":[{"status":"replayed","replay":{"channels":[channel]}}]}});
    ingest(root.path(), "combined", 1000, &report);
    let state = read_json(root.path(), "inventory.json");
    let rows = state["cells"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let by_pci = |pci: u64| {
        rows.iter()
            .find(|row| row["identity"]["physical_cell_id"] == pci)
            .unwrap()
    };
    let first = by_pci(1);
    let second = by_pci(2);
    assert_eq!(first["identity"]["cell_identity"], 41);
    assert_eq!(second["identity"]["cell_identity"], 92);
    assert_eq!(
        first["activity"]["checked_rar"],
        json!({"messages":1,"airtime_us":2000})
    );
    assert_eq!(
        second["activity"]["checked_paging"],
        json!({"messages":1,"airtime_us":3000})
    );
    assert_eq!(first["activity"]["paging"]["messages"], 0);
    assert_eq!(second["activity"]["rar"]["messages"], 0);
    assert_eq!(
        second["latest_configuration"]["system_information"]["sib2"]["q_hyst_index"],
        1
    );
    assert!(
        first["latest_configuration"]
            .get("system_information")
            .is_none()
    );

    let mut iq =
        json!({"schema_version": 2, "operation": "identify_nr_in_saved_iq", "channels": [channel]});
    let pbch = &mut iq["channels"][0]["pbch"];
    pbch["sib1"] = sib(1, 41);
    write_json(root.path(), "malformed", &iq);
    assert!(
        !update(root.path(), "failed", 2000, &["malformed"], true)
            .status
            .success()
    );
    iq["channels"][0]["pbch"]["sib1"] = json!([sib(3, 41)]);
    write_json(root.path(), "malformed", &iq);
    assert!(
        !update(root.path(), "failed", 2000, &["malformed"], true)
            .status
            .success()
    );
    iq["channels"][0]["pbch"]["sib1"] = json!([sib(1, 41)]);
    iq["schema_version"] = json!(1);
    write_json(root.path(), "malformed", &iq);
    assert!(
        !update(root.path(), "failed", 2000, &["malformed"], true)
            .status
            .success()
    );
}

#[test]
fn advancing_narrowband_frame_clocks_preserves_the_broadcast_configuration() {
    let root = tempfile::tempdir().unwrap();
    let mut report = json!({
    "schema_version":1,"operation":"identify_nb_iot_sync_in_saved_iq",
    "channel_frequency_hz":751000000,"cells":[{
        "narrowband_cell_id":42, "longest_npss_run":3,"observations":[{},{},{}],
        "broadcast":{"mib":{"system_frame_number_msb":0,"hyper_sfn_lsb":1,"scheduling_info_sib1":0}},
        "sib1":{"coverage":"decoded","sib1":{"hyper_sfn_msb":10, "freq_band_indicator":28}}
    }]});
    ingest(root.path(), "first", 1000, &report);
    report["cells"][0]["broadcast"]["mib"]["hyper_sfn_lsb"] = json!(2);
    report["cells"][0]["broadcast"]["mib"]["system_frame_number_msb"] = json!(3);
    report["cells"][0]["sib1"]["sib1"]["hyper_sfn_msb"] = json!(11);
    let update = ingest(root.path(), "clock-change", 2000, &report);
    assert!(!finding_kinds(&update).contains(&"configuration_changed"));
    let state = read_json(root.path(), "inventory.json");
    let history = state["cells"][0]["configurations"].as_array().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["observation_count"], 2);
}

#[test]
fn a_shared_network_broadcast_links_disjoint_plmn_histories() {
    let root = tempfile::tempdir().unwrap();
    let mut first = lte_report(Some(1234), 50, 0);
    let mut second = first["cells"][0].clone();
    let first_network = second["sib1"]["sib1"]["plmns"][0].clone();
    let mut second_network = first_network.clone();
    second_network["mnc"] = json!([0, 1]);
    second["sib1"]["sib1"]["plmns"] = json!([second_network]);
    second["physical_cell_id"] = json!(20);
    first["cells"].as_array_mut().unwrap().push(second.clone());
    ingest(root.path(), "disjoint", 1000, &first);
    assert_eq!(
        read_json(root.path(), "inventory.json")["cells"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    second["sib1"]["sib1"]["plmns"] = json!([first_network, second_network]);
    first["cells"] = json!([second]);
    ingest(root.path(), "bridge", 2000, &first);
    let state = read_json(root.path(), "inventory.json");
    let rows = state["cells"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["observation_count"], 3);
    assert_eq!(rows[0]["report_count"], 2);
    assert_eq!(rows[0]["physical_cell_ids"], json!([20, 179]));
}

#[test]
fn checked_rate_windows_span_short_captures_and_persist_across_updates() {
    let root = tempfile::tempdir().unwrap();
    let mut carrier = lte_report(Some(1234), 50, 0);
    let page = carrier["cells"][0]["paging"][0].clone();
    carrier["cells"][0]["activity_coverage"] =
        json!({"paging_checked_us": 500_000,"rar_checked_us": 0});
    carrier["cells"][0]["paging"] = json!([]);
    // Each dwell is a separate capture. Twenty quiet dwells supply the ten
    // seconds of checked baseline that a single input prefix cannot provide.
    let dwell = json!({"status":"replayed","replay":{"carriers":[carrier]}});
    let quiet = json!({"schema_version":1,"operation":"identify_lte_in_saved_sweeps",
        "dwells":vec![dwell; 20]});
    ingest(root.path(), "quiet", 1000, &quiet);
    carrier["cells"][0]["paging"] = json!(vec![page.clone(); 6]);
    let first = ingest(root.path(), "first-half", 2000, &carrier);
    assert!(!finding_kinds(&first).contains(&"paging_rate_spike"));
    carrier["cells"][0]["paging"] = json!(vec![page; 5]);
    let second = ingest(root.path(), "second-half", 3000, &carrier);
    let findings = second["cells"][0]["findings"].as_array().unwrap();
    let spike = findings
        .iter()
        .find(|finding| finding["kind"] == "paging_rate_spike")
        .unwrap();
    assert_eq!(spike["evidence"]["baseline_airtime_us"], 10_000_000);
    assert_eq!(spike["evidence"]["current_airtime_us"], 1_000_000);
    assert_eq!(spike["evidence"]["current_messages"], 11);
}

#[test]
fn rejects_overflowing_numbers_without_changing_the_inventory() {
    let root = tempfile::tempdir().unwrap();
    let mut report = lte_report(Some(1234), 50, 0);
    ingest(root.path(), "valid", 1000, &report);
    let state = fs::read(root.path().join("inventory.json")).unwrap();
    for (pointer, field, value) in [
        (
            "/cells/0",
            "activity_coverage",
            json!({"paging_checked_us":u64::MAX, "rar_checked_us":0}),
        ),
        (
            "/cells/0",
            "activity_coverage",
            json!({"paging_checked_us":0, "rar_checked_us":500_001}),
        ),
        (
            "/cells/0/paging/0/summary",
            "s_tmsi_records",
            json!(u64::MAX),
        ),
    ] {
        let mut invalid = report.clone();
        invalid.pointer_mut(pointer).unwrap()[field] = value;
        write_json(root.path(), "invalid", &invalid);
        let result = update(root.path(), "failed", 2000, &["invalid"], false);
        assert!(!result.status.success());
        assert!(!String::from_utf8_lossy(&result.stderr).contains("panicked"));
        assert_eq!(fs::read(root.path().join("inventory.json")).unwrap(), state);
    }
    let mut imported = read_json(root.path(), "inventory.json");
    imported["cells"][0]["activity"]["paging"]["s_tmsi_records"] = json!(u64::MAX);
    write_json(root.path(), "inventory.json", &imported);
    report["cells"][0]["paging"][0]["summary"]["s_tmsi_records"] = json!(1);
    write_json(root.path(), "one", &report);
    let result = update(root.path(), "failed", 2000, &["one"], false);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("overflow"));
    assert_eq!(read_json(root.path(), "inventory.json"), imported);
}
