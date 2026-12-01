//! Inventory projection, change assessment and storage regressions.

use super::*;
use super::{findings::is_spike, measurements::MetricStats, reconcile::new_entry};
use serde_json::json;

fn observation(configuration: Value) -> CellObservation {
    CellObservation {
        identity: Identity {
            rat: Rat::Nr,
            basis: IdentityBasis::Sib1Global,
            plmns: vec!["310-260".to_owned()],
            tracking_area_code: Some(42),
            cell_identity: Some(99),
            physical_cell_id: Some(321),
            narrowband_cell_id: None,
            bsic: None,
        },
        global_key: Some("nr:plmn=310-260:cell=99".to_owned()),
        physical_alias: "nr:ss_ref:631350000:scs:15000:pci:321".to_owned(),
        frequency_hz: Some(631_350_000),
        bands: vec![71],
        configuration,
        measurements: MeasurementSample::default(),
        pbch_confirmed: true,
        sib1_confirmed: true,
        alternate_sync_run: false,
        paging: PagingTotals::default(),
        rar: RarTotals::default(),
        coverage: ActivityCoverage::default(),
        observed_at_unix_ms: 2_000,
        source_sha256: "source".to_owned(),
    }
}

#[test]
fn additive_configuration_detail_is_not_a_configuration_change() {
    let baseline_observation = observation(json!({
        "rat": "nr",
        "sib1": {"cell_identity": 99}
    }));
    let mut baseline = new_entry(
        baseline_observation.global_key.clone().unwrap(),
        &baseline_observation,
    );
    baseline.physical_cell_ids = vec![321];
    baseline.frequencies_hz = vec![631_350_000];
    baseline.observation_count = 1;

    let richer = observation(json!({
        "rat": "nr",
        "mib": {"l_max": 4, "mib": {"k_ssb": 4}},
        "sib1": {"cell_identity": 99, "q_rx_lev_min": -60}
    }));
    let findings = assess_observation(Some(&baseline), &richer, None, false, false);
    assert!(
        !findings
            .iter()
            .any(|finding| finding.kind == FindingKind::ConfigurationChanged)
    );

    let changed = observation(json!({
        "rat": "nr",
        "sib1": {"cell_identity": 99, "q_rx_lev_min": -55}
    }));
    baseline.latest_configuration = richer.configuration;
    let findings = assess_observation(Some(&baseline), &changed, None, false, false);
    assert!(
        findings
            .iter()
            .any(|finding| finding.kind == FindingKind::ConfigurationChanged)
    );
}

#[test]
fn differential_change_requires_the_same_reference_cell() {
    let mut baseline_observation = observation(json!({"rat": "nr"}));
    baseline_observation.measurements.differential = Some(DifferentialSample {
        reference_physical_cell_id: 10,
        cfo_offset_hz: 10.0,
        timing_drift_offset_ppm: 0.1,
    });
    let mut baseline = new_entry(
        baseline_observation.global_key.clone().unwrap(),
        &baseline_observation,
    );
    baseline.physical_cell_ids = vec![321];
    baseline.frequencies_hz = vec![631_350_000];
    baseline.latest_measurements.differential = baseline_observation.measurements.differential;

    let mut changed = observation(json!({"rat": "nr"}));
    changed.measurements.differential = Some(DifferentialSample {
        reference_physical_cell_id: 11,
        cfo_offset_hz: 900.0,
        timing_drift_offset_ppm: 9.0,
    });
    let findings = assess_observation(Some(&baseline), &changed, None, false, false);
    assert!(
        !findings
            .iter()
            .any(|finding| { finding.kind == FindingKind::DifferentialFingerprintChanged })
    );

    changed
        .measurements
        .differential
        .as_mut()
        .unwrap()
        .reference_physical_cell_id = 10;
    let findings = assess_observation(Some(&baseline), &changed, None, false, false);
    assert!(
        findings
            .iter()
            .any(|finding| { finding.kind == FindingKind::DifferentialFingerprintChanged })
    );
}

#[test]
fn metric_statistics_merge_without_losing_extremes() {
    let mut left = MetricStats::default();
    left.add(1.0);
    left.add(3.0);
    let mut right = MetricStats::default();
    right.add(10.0);
    left.merge(right);
    assert_eq!(left.count, 3);
    assert_eq!(left.minimum, Some(1.0));
    assert_eq!(left.maximum, Some(10.0));
    assert!((left.mean - 14.0 / 3.0).abs() < 1.0e-12);
}

#[test]
fn extracts_allowlisted_nr_system_information_into_configuration() {
    let report = LoadedReport {
        sha256: "nr-si-source".to_owned(),
        operation: Some("identify_nr_in_saved_iq".to_owned()),
        observed_at_unix_ms: 7_000,
        value: json!({
            "schema_version": 1,
            "operation": "identify_nr_in_saved_iq",
            "channels": [{
                "profile": {"ss_ref_hz": 631350000, "subcarrier_spacing_hz": 15000},
                "frequency_contexts": [{"band": 71}],
                "cells": [{
                    "physical_cell_id": 321,
                    "matched_spacing_ms": 20,
                    "measurements": {},
                    "observations": [{}, {}]
                }],
                "pbch": {
                    "status": "checked",
                    "frames": [],
                    "system_information": [{
                        "scheduling_entry_number": 1,
                        "occurrences": [{
                            "physical_cell_id": 321,
                            "system_information": {
                                "sib2": {"q_hyst_index": 1},
                                "sib6": {"warning": "not retained"},
                                "sib9": {"time": "not retained"}
                            }
                        }, {
                            "physical_cell_id": 999,
                            "system_information": {
                                "sib5": {"t_reselection": 3}
                            }
                        }]
                    }]
                }
            }]
        }),
    };
    let observations = reports::observations(&report, &AtomicBool::new(false)).unwrap();
    assert_eq!(observations.len(), 1);
    let configuration = &observations[0].configuration;
    assert_eq!(
        configuration.pointer("/system_information/sib2/q_hyst_index"),
        Some(&json!(1))
    );
    assert!(configuration.pointer("/system_information/sib5").is_none());
    assert!(configuration.pointer("/system_information/sib6").is_none());
    assert!(configuration.pointer("/system_information/sib9").is_none());
}

#[test]
fn extracts_nb_iot_sib1_as_a_global_identity() {
    let report = LoadedReport {
        sha256: "nb-sib1-source".to_owned(),
        operation: Some("identify_nb_iot_sync_in_saved_iq".to_owned()),
        observed_at_unix_ms: 8_000,
        value: json!({
            "schema_version": 1,
            "operation": "identify_nb_iot_sync_in_saved_iq",
            "channel_frequency_hz": 751000000,
            "analyzed_samples": 60000000,
            "cells": [{
                "narrowband_cell_id": 42,
                "frame_number_mod_8": 3,
                "nsss_score": 0.88,
                "longest_npss_run": 3,
                "observations": vec![json!({"npss_score": 0.9, "carrier_offset_hz": 120.0}); 3],
                "broadcast": {"mib": {"scheduling_info_sib1": 0}},
                "sib1": {
                    "coverage": "decoded",
                    "sib1": {
                        "plmns": [{
                            "mcc": [3, 1, 0],
                            "mnc": [2, 6, 0],
                            "reserved_for_operator_use": false,
                            "attach_without_pdn_connectivity": false
                        }],
                        "tracking_area_code": 4660,
                        "cell_identity": 1234567,
                        "freq_band_indicator": 28
                    }
                }
            }]
        }),
    };
    let observations = reports::observations(&report, &AtomicBool::new(false)).unwrap();
    assert_eq!(observations.len(), 1);
    let observation = &observations[0];
    assert_eq!(observation.identity.basis, IdentityBasis::Sib1Global);
    assert_eq!(observation.identity.plmns, ["310-260"]);
    assert_eq!(observation.identity.tracking_area_code, Some(4660));
    assert_eq!(observation.identity.cell_identity, Some(1_234_567));
    assert_eq!(
        observation.global_key.as_deref(),
        Some("nb_iot:plmn=310-260:cell=1234567")
    );
    assert!(observation.sib1_confirmed);
    assert_eq!(
        observation
            .configuration
            .pointer("/sib1/freq_band_indicator"),
        Some(&json!(28))
    );
}

#[test]
fn extracts_gsm_si3_as_a_global_identity() {
    let report = LoadedReport {
        sha256: "gsm-source".to_owned(),
        operation: Some("identify_gsm_bcch_in_saved_iq".to_owned()),
        observed_at_unix_ms: 9_000,
        value: json!({
            "schema_version": 1,
            "operation": "identify_gsm_bcch_in_saved_iq",
            "channel_frequency_hz": 950000000,
            "cells": [{
                "synchronization": {
                    "bsic": 21,
                    "ncc": 2,
                    "bcc": 5,
                    "frame_number": 1327
                },
                "carrier_offset_hz": 42.0,
                "synchronization_score": 0.9,
                "bcch_messages": [{
                    "message_type": "sibType3",
                    "cell_identity": 4660,
                    "location_area": {
                        "mcc": [3, 1, 0],
                        "mnc": [2, 6, 0],
                        "lac": 4660
                    }
                }]
            }]
        }),
    };
    let observations = reports::observations(&report, &AtomicBool::new(false)).unwrap();
    assert_eq!(observations.len(), 1);
    let observation = &observations[0];
    assert_eq!(observation.identity.rat, Rat::Gsm);
    assert_eq!(observation.identity.basis, IdentityBasis::GsmGlobal);
    assert_eq!(observation.identity.bsic, Some(21));
    assert_eq!(observation.identity.plmns, ["310-260"]);
    assert_eq!(
        observation.global_key.as_deref(),
        Some("gsm:plmn=310-260:lac=4660:cell=4660")
    );
}

#[test]
fn extracts_nb_iot_cells_without_claiming_a_global_identity() {
    let report = LoadedReport {
        sha256: "nb-source".to_owned(),
        operation: Some("identify_nb_iot_sync_in_saved_iq".to_owned()),
        observed_at_unix_ms: 5_000,
        value: json!({
            "schema_version": 1,
            "operation": "identify_nb_iot_sync_in_saved_iq",
            "channel_frequency_hz": 751000000,
            "analyzed_samples": 14000000,
            "cells": [{
                "narrowband_cell_id": 42,
                "frame_number_mod_8": 3,
                "nsss_score": 0.88,
                "longest_npss_run": 3,
                "observations": [
                    {"npss_score": 0.7, "carrier_offset_hz": 100.0},
                    {"npss_score": 0.9, "carrier_offset_hz": 140.0},
                        {"npss_score": 0.8, "carrier_offset_hz": 120.0}
                ],
                "broadcast": {
                    "antenna_ports": 1,
                    "mib": {
                        "system_frame_number_msb": 4,
                        "hyper_sfn_lsb": 2,
                        "scheduling_info_sib1": 3,
                        "system_info_value_tag": 1,
                        "ab_enabled": false,
                        "operation_mode": {"mode": "standalone"},
                        "spare_bits": 0
                    }
                }
            }]
        }),
    };
    let observations = reports::observations(&report, &AtomicBool::new(false)).unwrap();
    assert_eq!(observations.len(), 1);
    let observation = &observations[0];
    assert_eq!(observation.identity.rat, Rat::NbIot);
    assert_eq!(observation.identity.narrowband_cell_id, Some(42));
    assert_eq!(observation.global_key, None);
    assert_eq!(observation.measurements.mean_carrier_offset_hz, Some(120.0));
    assert_eq!(observation.measurements.strongest_sync_score, Some(0.9));
    assert!(observation.pbch_confirmed);
    assert!(
        observation
            .configuration
            .pointer("/mib_nb/system_frame_number_msb")
            .is_none()
    );
}

#[test]
fn extracts_allowlisted_lte_system_information_into_configuration() {
    let report = LoadedReport {
        sha256: "lte-si-source".to_owned(),
        operation: Some("identify_lte_in_saved_iq".to_owned()),
        observed_at_unix_ms: 6_000,
        value: json!({
            "schema_version": 1,
            "operation": "identify_lte_in_saved_iq",
            "channel_frequency_hz": 751000000,
            "frequency_contexts": [{"band": 13}],
            "analyzed_samples": 2000000,
            "cells": [{
                "physical_cell_id": 179,
                "duplex": "fdd",
                "cyclic_prefix": "normal",
                "longest_sync_run": 3,
                "measurements": {},
                "observations": [{}, {}, {}],
                "system_information": [{
                    "scheduling_entry_number": 1,
                    "expected_sib_types": ["sibType2"],
                    "coverage": "decoded",
                    "occurrences": [{
                        "system_information": {
                            "sib2": {
                                "modification_period_coeff_index": 2,
                                "pcch_config": {
                                    "default_paging_cycle_frames": 64,
                                    "n_b_index": 2
                                },
                                "unexpected_time": "must-not-be-copied-by-key-filter"
                            },
                            "sib10": {"warning": "not retained"}
                        }
                    }]
                }, {
                    "scheduling_entry_number": 2,
                    "expected_sib_types": ["sibType5"],
                    "coverage": "decoded",
                    "occurrences": [{
                        "system_information": {
                            "sib5": {"inter_frequencies": [{"dl_carrier_frequency": 5230}]}
                        }
                    }]
                }]
            }]
        }),
    };
    let observations = reports::observations(&report, &AtomicBool::new(false)).unwrap();
    assert_eq!(observations.len(), 1);
    let configuration = &observations[0].configuration;
    assert_eq!(
        configuration.pointer("/system_information/sib2/pcch_config/default_paging_cycle_frames"),
        Some(&json!(64))
    );
    assert_eq!(
        configuration.pointer("/system_information/sib5/inter_frequencies/0/dl_carrier_frequency"),
        Some(&json!(5230))
    );
    assert!(configuration.pointer("/system_information/sib10").is_none());
}

#[test]
fn activity_spikes_require_both_baseline_and_current_exposure() {
    assert!(!is_spike(1, 9_999_999, 100, 1_000_000));
    assert!(!is_spike(1, 10_000_000, 100, 999_999));
    assert!(!is_spike(1, 10_000_000, 9, 1_000_000));
    assert!(is_spike(1, 10_000_000, 20, 1_000_000));
}
