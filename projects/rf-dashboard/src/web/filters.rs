//! Persist display preferences in a browser cookie shared by full pages and live polls.

use std::collections::BTreeSet;

use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};

use super::{App, problem};
use crate::{access, evidence::TransmissionKind, view::FeedOptions};

const COOKIE: &str = "rf_hidden_types";
const MAX_VALUE: usize = 3600;

pub(super) fn hidden(headers: &HeaderMap) -> BTreeSet<TransmissionKind> {
    access::cookie_values(headers, COOKIE)
        .find(|value| value.len() <= MAX_VALUE)
        .into_iter()
        .flat_map(|value| value.split('.'))
        .filter_map(TransmissionKind::parse)
        .collect()
}

pub(super) async fn save(
    State(app): State<App>,
    Query(options): Query<FeedOptions>,
    Form(fields): Form<Vec<(String, String)>>,
) -> Response {
    let mut hidden = BTreeSet::new();
    let mut clear = false;
    for (field, value) in &fields {
        match (field.as_str(), value.as_str()) {
            ("action", "clear") => clear = true,
            ("hide", key) => {
                let Some(kind) = TransmissionKind::parse(key) else {
                    return problem(
                        StatusCode::BAD_REQUEST,
                        "Unknown transmission type. Reopen the filter editor.",
                    );
                };
                hidden.insert(kind);
            }
            _ => {
                return problem(
                    StatusCode::BAD_REQUEST,
                    "Invalid transmission filter setting.",
                );
            }
        }
    }
    if clear {
        hidden.clear();
    }
    // Only canonical names from the decoder catalog can reach the header.
    let keys = hidden
        .into_iter()
        .map(TransmissionKind::key)
        .collect::<Vec<_>>()
        .join(".");
    if keys.len() > MAX_VALUE {
        return problem(
            StatusCode::BAD_REQUEST,
            "Too many transmission types for this browser preference.",
        );
    }
    let age = if keys.is_empty() { 0 } else { 31_536_000 };
    let cookie = format!("{COOKIE}={keys}; Path=/; Max-Age={age}; HttpOnly; SameSite=Strict");
    (
        [(header::SET_COOKIE, cookie)],
        Redirect::to(&options.inspector_url(app.engine.plan())),
    )
        .into_response()
}
