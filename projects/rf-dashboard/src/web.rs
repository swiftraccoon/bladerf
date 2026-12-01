//! HTTP routes for the console, its partial updates and same-origin controls.

mod archive;
mod filters;
mod record;

use std::io;
use std::sync::Arc;

#[cfg(test)]
use anyhow::Result;
use askama::Template;
use axum::Router;
use axum::extract::{DefaultBodyLimit, Form, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use serde::Deserialize;

use crate::access::{self, Access};
use crate::engine::{Engine, Session};
use crate::scan::ScanPlan;
use crate::{evidence, view};

const HTMX: &str = include_str!("../../../vendor/htmx-2.0.11/htmx.min.js");

#[derive(Clone)]
struct App {
    engine: Arc<Engine>,
    access: Access,
}

impl App {
    fn reading(&self) -> (Session, evidence::Evidence) {
        let mut session = self.engine.snapshot();
        let evidence = std::mem::take(&mut session.sweep_evidence);
        (session, evidence)
    }
}

pub(crate) fn router(engine: Arc<Engine>, access: Access) -> Router {
    let app = App {
        engine,
        access: access.clone(),
    };
    Router::new()
        .route("/", get(page))
        .route("/live", get(live))
        .route("/receiver", get(receiver))
        .route("/record/{session}/{report}/{index}", get(record::show))
        .route("/archive", get(archive::index))
        .route("/archive/{name}", get(archive::download))
        .route("/archive/{name}/records", get(archive::records))
        .route("/start", post(start))
        .route("/configure", post(configure))
        .route("/stop", post(stop))
        .route(
            "/filters",
            post(filters::save).layer(DefaultBodyLimit::max(8192)),
        )
        .route("/pair", get(pair_page).post(pair))
        .route(
            "/assets/console.css",
            get(|| async { ([(header::CONTENT_TYPE, "text/css")], view::CSS) }),
        )
        .route(
            "/assets/htmx.js",
            get(|| async { ([(header::CONTENT_TYPE, "text/javascript")], HTMX) }),
        )
        .layer(DefaultBodyLimit::max(1024))
        .layer(middleware::from_fn_with_state(access, access::guard))
        .with_state(app)
}

async fn render(app: App, options: view::FeedOptions, partial: bool) -> Response {
    match tokio::task::spawn_blocking(move || {
        let (session, evidence) = app.reading();
        view::render(&session, &evidence, options, partial)
    })
    .await
    {
        Ok(document) => Html(document).into_response(),
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not read dashboard state.",
        )
            .into_response(),
    }
}

async fn page(
    State(app): State<App>,
    Query(mut options): Query<view::FeedOptions>,
    headers: HeaderMap,
) -> Response {
    options.hidden = filters::hidden(&headers);
    render(app, options, false).await
}

async fn live(
    State(app): State<App>,
    Query(mut options): Query<view::FeedOptions>,
    headers: HeaderMap,
) -> Response {
    options.hidden = filters::hidden(&headers);
    render(app, options, true).await
}

async fn receiver(State(app): State<App>) -> Response {
    match tokio::task::spawn_blocking(move || app.engine.progress().panel().to_string()).await {
        Ok(fragment) => Html(fragment).into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Receiver status unavailable.",
        )
            .into_response(),
    }
}

async fn start(State(app): State<App>, Form(plan): Form<ScanPlan>) -> Response {
    control(move || app.engine.start(plan)).await
}

async fn configure(State(app): State<App>, Form(plan): Form<ScanPlan>) -> Response {
    control(move || app.engine.reconfigure(plan)).await
}

async fn stop(State(app): State<App>) -> Response {
    control(move || app.engine.stop()).await
}

async fn control(action: impl FnOnce() -> io::Result<()> + Send + 'static) -> Response {
    match tokio::task::spawn_blocking(action).await {
        Ok(Ok(())) => Redirect::to("/").into_response(),
        Ok(Err(error)) => {
            let status = match error.kind() {
                io::ErrorKind::InvalidInput => StatusCode::UNPROCESSABLE_ENTITY,
                io::ErrorKind::AlreadyExists
                | io::ErrorKind::WouldBlock
                | io::ErrorKind::NotConnected => StatusCode::CONFLICT,
                _ => StatusCode::SERVICE_UNAVAILABLE,
            };
            problem(status, &error.to_string())
        }
        Err(_) => problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Control task interrupted.",
        ),
    }
}

#[derive(Deserialize)]
struct Pair {
    code: String,
}

async fn pair_page(State(app): State<App>) -> Response {
    if app.access.pairing_code().is_none() {
        return Redirect::to("/").into_response();
    }
    Html(include_str!("../templates/pair.html")).into_response()
}

async fn pair(State(app): State<App>, Form(pair): Form<Pair>) -> Response {
    let Some(cookie) = app.access.cookie(pair.code.trim()) else {
        return problem(
            StatusCode::FORBIDDEN,
            "Pairing code did not match. Check the server terminal.",
        );
    };
    ([(header::SET_COOKIE, cookie)], Redirect::to("/")).into_response()
}

#[derive(Template)]
#[template(path = "problem.html")]
struct Problem<'a> {
    title: &'static str,
    message: &'a str,
}

fn problem(status: StatusCode, message: &str) -> Response {
    let title = match status {
        StatusCode::GONE => "Record expired",
        StatusCode::UNPROCESSABLE_ENTITY => "Check scan settings",
        StatusCode::FORBIDDEN => "Pairing code rejected",
        StatusCode::NOT_FOUND => "File unavailable",
        _ => "Dashboard unavailable",
    };
    (status, Html(Problem { title, message }.to_string())).into_response()
}

#[cfg(test)]
mod tests;
