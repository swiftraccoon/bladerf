//! Load one selected decoder record without transferring its body on every live poll.

use super::{App, problem};
use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};

#[derive(Template)]
#[template(path = "record.html")]
struct Record<'a> {
    report: u64,
    capture_center: Option<String>,
    start_sample: Option<u64>,
    inspector_url: String,
    protocol: &'a str,
    transmitter: Option<&'a str>,
    frequency: Option<String>,
    message: &'a str,
    detail: &'a str,
}

pub(super) async fn show(
    State(app): State<App>,
    Path((session_id, ordinal, index)): Path<(u128, u64, usize)>,
    Query(options): Query<crate::view::FeedOptions>,
) -> Response {
    let Ok((session, evidence)) = tokio::task::spawn_blocking(move || app.reading()).await else {
        return problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "Decoder records are unavailable.",
        );
    };
    let row = evidence
        .recent
        .iter()
        .find(|segment| segment.ordinal == ordinal)
        .and_then(|segment| segment.frames.get(index).map(|frame| (segment, frame)))
        .filter(|_| crate::view::session_id(&session) == session_id);
    let Some((segment, frame, detail)) = row.and_then(|(segment, frame)| {
        frame
            .detail
            .as_deref()
            .map(|detail| (segment, frame, detail))
    }) else {
        return problem(
            StatusCode::GONE,
            "This record is outside the current session’s retained history.",
        );
    };
    Html(
        Record {
            report: ordinal,
            capture_center: segment.center_hz.map(crate::view::format_frequency),
            start_sample: segment.start_sample,
            inspector_url: options.inspector_url(session.plan),
            protocol: frame.kind.protocol(),
            transmitter: frame.transmitter.as_deref(),
            frequency: frame.frequency_hz.map(crate::view::format_frequency),
            message: &frame.message,
            detail,
        }
        .to_string(),
    )
    .into_response()
}
