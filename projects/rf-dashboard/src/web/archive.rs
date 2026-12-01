//! Browse compact persistent findings and stream a selected compressed file.
use std::io::{self, BufRead, BufReader, Read};
use std::time::{Duration, SystemTime};

use askama::Template;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use flate2::read::GzDecoder;
use serde::Deserialize;
use tokio_util::io::ReaderStream;

use super::{App, problem};
use crate::archive::{Archive, ArchiveEntry};

#[derive(Template)]
#[template(path = "archive.html")]
struct Catalog {
    entries: Vec<Entry>,
    next: Option<String>,
}

struct Entry {
    file: ArchiveEntry,
    session_time: String,
}

#[derive(Deserialize)]
pub(super) struct Cursor {
    before: Option<String>,
}

pub(super) async fn index(State(app): State<App>, Query(cursor): Query<Cursor>) -> Response {
    let result = tokio::task::spawn_blocking(move || {
        Archive::open(app.engine.workspace())?.page(cursor.before.as_deref())
    })
    .await;
    let Ok(Ok(page)) = result else {
        return problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "Could not read the decoded archive.",
        );
    };
    let entries = page
        .entries
        .into_iter()
        .map(|file| {
            let session_time = u64::try_from(file.session_id / 1_000_000_000)
                .ok()
                .filter(|s| *s < 253_402_300_800)
                .and_then(|s| SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(s)))
                .map_or_else(|| "Unknown session time".into(), httpdate::fmt_http_date);
            Entry { file, session_time }
        })
        .collect();
    Html(
        Catalog {
            entries,
            next: page.next,
        }
        .to_string(),
    )
    .into_response()
}

pub(super) async fn download(State(app): State<App>, Path(name): Path<String>) -> Response {
    let file = match open(app, name.clone()).await {
        Ok(file) => file,
        Err((status, message)) => return problem(status, message),
    };
    let stream = ReaderStream::new(tokio::fs::File::from_std(file));
    (
        [
            (header::CONTENT_TYPE, "application/gzip".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

async fn open(app: App, requested: String) -> Result<std::fs::File, (StatusCode, &'static str)> {
    let result = tokio::task::spawn_blocking(move || {
        Archive::open(app.engine.workspace())
            .map_err(io::Error::other)?
            .file(&requested)
    })
    .await;
    match result {
        Ok(Ok(file)) => Ok(file),
        Ok(Err(error))
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::InvalidInput
            ) =>
        {
            Err((StatusCode::NOT_FOUND, "This decoded file is unavailable."))
        }
        _ => Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "Could not open the decoded file.",
        )),
    }
}

#[derive(Deserialize)]
pub(super) struct Position {
    #[serde(default)]
    page: u16,
}

#[derive(Template)]
#[template(path = "archived-records.html")]
struct Records {
    name: String,
    page: u16,
    more: bool,
    rows: Vec<Option<Row>>,
    limit_reached: bool,
}

#[derive(Deserialize)]
struct Row {
    protocol: String,
    transmitter: Option<String>,
    message: String,
    frequency_hz: Option<u64>,
    decoder_fields: serde_json::Value,
}

pub(super) async fn records(
    State(app): State<App>,
    Path(name): Path<String>,
    Query(position): Query<Position>,
) -> Response {
    let file = match open(app, name.clone()).await {
        Ok(file) => file,
        Err((status, message)) => return problem(status, message),
    };
    static READERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let Ok(permit) = READERS.try_acquire() else {
        return problem(
            StatusCode::TOO_MANY_REQUESTS,
            "Archive readers are busy. Try again shortly.",
        );
    };
    let page = position.page.max(1);
    let read = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        // Keep browsing within a fixed memory and decompression budget. A download
        // always exposes the original chunk, including unusually large records.
        let _permit = permit;
        const PAGE_SIZE: usize = 16;
        const ROW_LIMIT: u64 = 64 * 1024;
        let mut reader = BufReader::new(GzDecoder::new(file)).take(128 * 1024 * 1024);
        for _ in 0..usize::from(page - 1) * PAGE_SIZE {
            if reader.skip_until(b'\n')? == 0 {
                break;
            }
        }
        let mut rows = Vec::with_capacity(PAGE_SIZE);
        let mut line = Vec::new();
        for _ in 0..PAGE_SIZE {
            line.clear();
            if reader
                .by_ref()
                .take(ROW_LIMIT + 1)
                .read_until(b'\n', &mut line)?
                == 0
            {
                break;
            }
            if reader.limit() == 0 && line.last() != Some(&b'\n') {
                break;
            }
            if line.len() as u64 > ROW_LIMIT {
                if line.last() != Some(&b'\n') {
                    reader.skip_until(b'\n')?;
                }
                rows.push(None);
            } else {
                rows.push(Some(serde_json::from_slice(&line)?));
            }
        }
        let limit_reached = reader.limit() == 0;
        Ok(Records {
            name,
            page,
            rows,
            limit_reached,
            more: page < u16::MAX && !reader.fill_buf()?.is_empty(),
        }
        .to_string())
    })
    .await;
    match read {
        Ok(Ok(html)) => Html(html).into_response(),
        _ => problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "Could not read the archived records.",
        ),
    }
}
