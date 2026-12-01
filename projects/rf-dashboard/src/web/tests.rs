//! Route-level tests exercise middleware before receiver admission.

use super::*;
use axum::body::Body;
use axum::http::{Method, Request};
use tower::ServiceExt;

fn request(method: Method, path: &str) -> axum::http::request::Builder {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, "127.0.0.1:8787")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
}

#[tokio::test]
async fn controls_require_a_same_origin_post() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let engine = Arc::new(Engine::new(directory.path().into())?);
    let app = router(engine.clone(), Access::new("127.0.0.1:8787".parse()?)?);
    for (method, origin, body, status) in [
        (Method::GET, "", "", StatusCode::METHOD_NOT_ALLOWED),
        (
            Method::POST,
            "http://other.example",
            "profile=sweep",
            StatusCode::FORBIDDEN,
        ),
        (
            Method::POST,
            "http://127.0.0.1:8787",
            "",
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            Method::POST,
            "http://127.0.0.1:8787",
            "ieee802154=true&center_mhz=2480",
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
    ] {
        let req = request(method, "/start")
            .header(header::ORIGIN, origin)
            .body(Body::from(body))?;
        assert_eq!(app.clone().oneshot(req).await?.status(), status);
    }
    assert!(engine.snapshot().output.is_none());
    assert!(!directory.path().join("artifacts").exists());
    let configure = request(Method::POST, "/configure")
        .header(header::ORIGIN, "http://127.0.0.1:8787")
        .body(Body::from("wifi=true"))?;
    assert_eq!(
        app.clone().oneshot(configure).await?.status(),
        StatusCode::CONFLICT
    );
    let old = request(Method::GET, "/record/18446744073709551615/7/0").body(Body::empty())?;
    assert_eq!(app.oneshot(old).await?.status(), StatusCode::GONE);
    Ok(())
}

#[tokio::test]
async fn network_browser_pairs_before_reading_live_reports() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let engine = Arc::new(Engine::new(directory.path().into())?);
    let access = Access::new("0.0.0.0:8787".parse()?)?;
    let code = access.pairing_code().unwrap().to_owned();
    let app = router(engine, access);
    let response = app
        .clone()
        .oneshot(request(Method::GET, "/").body(Body::empty())?)
        .await?;
    assert_eq!(response.headers()[header::LOCATION], "/pair");
    let response = app
        .clone()
        .oneshot(
            request(Method::POST, "/pair")
                .header(header::ORIGIN, "http://127.0.0.1:8787")
                .body(Body::from(format!("code={code}")))?,
        )
        .await?;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let cookie = response.headers()[header::SET_COOKIE]
        .to_str()?
        .split(';')
        .next()
        .unwrap();
    let response = app
        .oneshot(
            request(Method::GET, "/live")
                .header(header::COOKIE, cookie)
                .body(Body::empty())?,
        )
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    // A no-referrer policy makes browser form navigation send Origin: null.
    assert_eq!(response.headers()[header::REFERRER_POLICY], "same-origin");
    Ok(())
}

#[tokio::test]
async fn archived_pages_escape_radio_text_and_keep_large_rows_downloadable() -> Result<()> {
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;
    let workspace = tempfile::tempdir()?;
    let path = workspace.path();
    crate::archive::Archive::open(path)?;
    let name = format!("{:039}-{:020}-v.jsonl.gz", 42, 1);
    let stored = path.join("artifacts/rf-dashboard/archive").join(&name);
    let mut gzip = GzEncoder::new(std::fs::File::create(&stored)?, Compression::fast());
    for n in 0..18 {
        let message = if n == 0 {
            "x".repeat(70_000)
        } else {
            format!("<radio>{n}")
        };
        serde_json::to_writer(
            &mut gzip,
            &serde_json::json!({
                "protocol":"APRS", "transmitter":"LAB", "message":message, "decoder_fields":{"fixture":n}
            }),
        )?;
        gzip.write_all(b"\n")?;
    }
    gzip.finish()?;
    let app = router(
        Arc::new(Engine::new(path.into())?),
        Access::new("127.0.0.1:8787".parse()?)?,
    );
    for (route, expected) in [
        ("/archive".to_owned(), "View records"),
        (
            format!("/archive/{name}/records"),
            "exceeds the 64 KiB browser preview",
        ),
        (
            format!("/archive/{name}/records?page=2"),
            "&#60;radio&#62;16",
        ),
    ] {
        let response = app
            .clone()
            .oneshot(request(Method::GET, &route).body(Body::empty())?)
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 100_000).await?;
        let text = std::str::from_utf8(&bytes)?;
        assert!(
            text.contains(expected),
            "missing expected content for {route}"
        );
        assert!(!text.contains("<radio>"));
    }
    let response = app
        .oneshot(request(Method::GET, &format!("/archive/{name}")).body(Body::empty())?)
        .await?;
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/gzip");
    assert_eq!(
        axum::body::to_bytes(response.into_body(), 100_000)
            .await?
            .as_ref(),
        std::fs::read(stored)?
    );
    Ok(())
}

#[tokio::test]
async fn checkbox_choices_round_trip_through_browser_cookies_and_clear_together() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let app = router(
        Arc::new(Engine::new(workspace.path().into())?),
        Access::new("127.0.0.1:8787".parse()?)?,
    );
    let save = |body: &str| {
        request(Method::POST, "/filters?signal=wifi&pause=true")
            .header(header::ORIGIN, "http://127.0.0.1:8787")
            .body(Body::from(body.to_owned()))
    };
    let response = app
        .clone()
        .oneshot(save("hide=wifi-1-13&hide=wifi-0-8&hide=wifi-0-8")?)
        .await?;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers()[header::LOCATION],
        "/?signal=wifi&page=1&pause=true#packets"
    );
    let cookie = response.headers()[header::SET_COOKIE].to_str()?;
    assert!(cookie.contains("HttpOnly; SameSite=Strict"));
    let pair = cookie.split(';').next().unwrap();
    for (value, checked) in [(pair, true), ("another_cookie=yes", false)] {
        let editor = request(Method::GET, "/?edit_types=true")
            .header(header::COOKIE, value)
            .body(Body::empty())?;
        let response = app.clone().oneshot(editor).await?;
        let bytes = axum::body::to_bytes(response.into_body(), 256_000).await?;
        let html = std::str::from_utf8(&bytes)?;
        for key in ["wifi-0-8", "wifi-1-13"] {
            assert_eq!(html.contains(&format!(r#"value="{key}" checked"#)), checked);
        }
    }
    let reset = app
        .clone()
        .oneshot(save("action=clear&hide=wifi-0-8")?)
        .await?;
    assert!(
        reset.headers()[header::SET_COOKIE]
            .to_str()?
            .contains("Max-Age=0;")
    );
    let invalid = app.clone().oneshot(save("hide=unrecognized")?).await?;
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert!(!invalid.headers().contains_key(header::SET_COOKIE));
    let all = crate::evidence::TransmissionKind::all()
        .map(|kind| format!("hide={}", kind.key()))
        .collect::<Vec<_>>()
        .join("&");
    let all = app.oneshot(save(&all)?).await?;
    assert_eq!(all.status(), StatusCode::SEE_OTHER);
    assert!(all.headers()[header::SET_COOKIE].as_bytes().len() < 4096);
    assert!(!workspace.path().join("artifacts").exists());
    Ok(())
}
