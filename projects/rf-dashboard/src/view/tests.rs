use super::*;
use crate::evidence::{Counts, Segment};

#[test]
fn auto_updates_escape_radio_input_and_leave_scan_targets_independent() {
    let session = Session {
        phase: Phase::Failed,
        error: Some("<script>alert(1)</script>".to_owned()),
        ..Session::default()
    };
    let evidence = Evidence::default();
    let fragment = render(&session, &evidence, FeedOptions::default(), true);
    assert!(render(&session, &evidence, FeedOptions::default(), false).contains(&fragment));
    assert!(!fragment.contains("<script>"));
    assert!(fragment.contains("alert(1)"));
    assert!(fragment.contains(r#"action="/start" method="post""#));
    assert_eq!(fragment.matches(r#"type="checkbox""#).count(), 15);
    assert!(fragment.contains(r#"name="lte_raster""#));
    assert!(fragment.contains(r#"name="nr_raster""#));
    assert!(fragment.contains("No packet details received"));
}

#[test]
fn packet_pages_keep_source_content_and_report_counts_separate() {
    let counts = Counts {
        validated: [("Wi-Fi".to_owned(), 75)].into(),
    };
    let frames = (0..26)
        .map(|index| Frame {
            kind: TransmissionKind::parse("aprs-message").unwrap(),
            transmitter: Some("N0CALL".into()),
            message: format!("fixture <tag> {index}"),
            frequency_hz: Some(144_390_000),
            detail: Some("{\"test\":true}".into()),
        })
        .collect();
    let evidence = Evidence {
        segments: 1,
        recent: vec![Segment {
            ordinal: 1,
            start_sample: Some(19_988_480),
            center_hz: Some(2_437_125_000),
            counts: counts.clone(),
            frames,
        }],
        counts,
    };
    let session = Session {
        phase: Phase::Running,
        ..Session::default()
    };
    let view = MonitorView::new(
        &session,
        &evidence,
        FeedOptions {
            page: 2,
            pause: true,
            ..FeedOptions::default()
        },
    );
    assert_eq!(view.validated, 75);
    assert_eq!(view.frames.len(), 2);
    assert_eq!(view.frames[0].frequency, "144.39 MHz");
    assert!(!view.as_live().to_string().contains("RF candidates"));
    let fragment = view.as_live().to_string();
    assert!(fragment.contains("N0CALL"));
    assert!(!fragment.contains("fixture <tag>"));
    assert!(fragment.contains("Page 2 of 2"));
    assert!(!fragment.contains(r#"hx-get="/live?"#));
}

#[test]
fn live_updates_replace_the_form_after_stop() {
    let mut session = Session {
        phase: Phase::Running,
        started_at: Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1)),
        ..Session::default()
    };
    let evidence = Evidence::default();
    let form = |session: &Session| render(session, &evidence, FeedOptions::default(), true);
    assert!(form(&session).contains(r#"id="scan-edit-1000000000""#));
    session.phase = Phase::Stopped;
    assert!(form(&session).contains(r#"id="scan-start-1000000000""#));
}

#[test]
fn packet_filter_keeps_sparse_records_and_whole_session_lane_totals() {
    let session = Session {
        phase: Phase::Running,
        plan: ScanPlan {
            aprs: true,
            lora: true,
            ..ScanPlan::default()
        },
        ..Session::default()
    };
    let mut frames = (0..26)
        .map(|_| Frame {
            kind: TransmissionKind::parse("wifi-0-8").unwrap(),
            transmitter: None,
            message: "Wi-Fi fixture".into(),
            frequency_hz: None,
            detail: None,
        })
        .collect::<Vec<_>>();
    for protocol in ["Bluetooth LE", "LoRa packets"] {
        frames.push(Frame {
            kind: TransmissionKind::all()
                .find(|k| k.protocol() == protocol)
                .unwrap(),
            transmitter: None,
            message: format!("{protocol} fixture"),
            frequency_hz: None,
            detail: Some("{}".into()),
        });
    }
    let evidence = Evidence {
        segments: 8,
        counts: Counts {
            validated: [
                ("Wi-Fi".into(), 10_000),
                ("Bluetooth LE".into(), 7),
                ("IEEE 802.15.4".into(), 0),
                ("LoRa packets".into(), 1),
            ]
            .into(),
        },
        recent: vec![Segment {
            ordinal: 8,
            frames,
            ..Default::default()
        }],
    };
    let filter = |field: &str, page, pause| {
        MonitorView::new(
            &session,
            &evidence,
            FeedOptions {
                signal: Some(field.to_owned()),
                page,
                pause,
                ..FeedOptions::default()
            },
        )
    };
    let ble = filter("ble", 99, false);
    assert_eq!((ble.current, ble.pages, ble.retained_frames), (1, 1, 1));
    assert_eq!(ble.frames[0].index, 26);
    let fragment = ble.as_live().to_string();
    assert!(fragment.contains("Bluetooth LE fixture"));
    assert!(!fragment.contains("Wi-Fi fixture"));
    assert!(fragment.contains("/record/0/8/26?signal=ble&amp;page=1&amp;pause=false"));
    assert!(fragment.contains("10000 decoded"));
    assert!(fragment.contains("7 decoded"));
    assert!(!fragment.contains(">0 decoded"));
    assert!(fragment.contains("1 decoded"));
    assert!(!fragment.contains("signal=aprs"));
    assert!(!fragment.contains("signal=tpms"));
    assert!(fragment.contains(r#"hx-get="/live?signal=ble&amp;page=1""#));
    assert!(fragment.contains(r#"href="/?signal=ble&amp;page=1&amp;pause=true#packets""#));
    let paused = filter("wifi", 1, true).as_live().to_string();
    assert!(paused.contains(r#"href="/?signal=wifi&amp;page=2&amp;pause=true#packets""#));
    assert!(paused.contains(r#"href="/?signal=wifi&amp;page=1#packets">Resume updates"#));
    assert!(!paused.contains(r#"hx-get="/live?"#));
    assert!(
        filter("ieee802154", 1, false)
            .as_live()
            .to_string()
            .contains("No retained records for IEEE 802.15.4.")
    );
    assert_eq!(filter("lora", 1, false).frames[0].index, 27);
    assert_eq!(filter("tpms", 1, false).retained_frames, 28);
}

#[test]
fn record_return_location_uses_only_selected_scan_fields() {
    let mut options = FeedOptions {
        signal: Some("ble".to_owned()),
        page: 2,
        pause: true,
        ..FeedOptions::default()
    };
    assert_eq!(
        options.inspector_url(ScanPlan::default()),
        "/?signal=ble&page=2&pause=true#packets"
    );
    for unknown in ["tpms", "//outside.example/path", "ble&pause=false"] {
        options.signal = Some(unknown.to_owned());
        assert_eq!(
            options.inspector_url(ScanPlan::default()),
            "/?signal=all&page=2&pause=true#packets"
        );
    }
}

#[test]
fn hiding_multiple_subtypes_filters_before_paging_and_keeps_original_record_links() {
    let mut evidence = Evidence::default();
    let frames = (0..50)
        .map(|index| {
            let key = match index {
                25 => "wifi-2-0",
                49 => "lte-mib",
                _ => "wifi-0-8",
            };
            Frame {
                kind: TransmissionKind::parse(key).unwrap(),
                transmitter: None,
                frequency_hz: None,
                message: format!("wire fixture {index}"),
                detail: Some("{}".into()),
            }
        })
        .collect();
    evidence.recent.push(Segment {
        ordinal: 17,
        frames,
        ..Segment::default()
    });
    evidence.counts.validated.insert("Wi-Fi".into(), 49);
    let hidden = ["wifi-0-8", "lte-mib"].map(|key| TransmissionKind::parse(key).unwrap());
    let session = Session::default();
    let view = MonitorView::new(
        &session,
        &evidence,
        FeedOptions {
            hidden: hidden.into_iter().collect(),
            page: 2,
            ..FeedOptions::default()
        },
    );
    assert_eq!(
        (
            view.current,
            view.pages,
            view.retained_frames,
            view.hidden_frames
        ),
        (1, 1, 1, 49)
    );
    assert_eq!((view.validated, view.frames[0].index), (49, 25));
    let html = view.as_live().to_string();
    assert!(html.contains("/record/0/17/25?"));
    assert!(html.contains("wire fixture 25"));
    assert!(!html.contains("wire fixture 49"));
    assert!(!html.contains("wire fixture 0"));
    let editor = MonitorView::new(
        &session,
        &evidence,
        FeedOptions {
            hidden: hidden.into_iter().collect(),
            edit_types: true,
            ..FeedOptions::default()
        },
    )
    .as_live()
    .to_string();
    assert!(editor.contains(r#"name="hide" value="wifi-0-8" checked"#));
    assert!(editor.contains(r#"name="hide" value="lte-mib" checked"#));
    assert!(!editor.contains(r#"hx-get="/live?"#));
}
