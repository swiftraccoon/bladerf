//! Admit literal listener addresses and same-origin controls. LAN clients pair once per server run.

use std::net::{IpAddr, SocketAddr};

use anyhow::Result;
use axum::extract::{Request, State};
use axum::http::uri::Authority;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};

const COOKIE: &str = "rf_dashboard";

#[derive(Clone)]
pub(crate) struct Access {
    listen: SocketAddr,
    pairing: Option<String>,
}

impl Access {
    pub(crate) fn new(listen: SocketAddr) -> Result<Self> {
        let pairing = if listen.ip().is_loopback() {
            None
        } else {
            let mut random = [0u8; 16];
            getrandom::fill(&mut random)?;
            Some(format!("{:032x}", u128::from_be_bytes(random)))
        };
        Ok(Self { listen, pairing })
    }

    pub(crate) fn pairing_code(&self) -> Option<&str> {
        self.pairing.as_deref()
    }

    pub(crate) fn cookie(&self, code: &str) -> Option<String> {
        self.pairing
            .as_ref()
            .filter(|value| value.as_str() == code)
            .map(|value| format!("{COOKIE}={value}; Path=/; HttpOnly; SameSite=Strict"))
    }

    fn paired(&self, headers: &HeaderMap) -> bool {
        self.pairing
            .as_ref()
            .is_none_or(|secret| cookie_values(headers, COOKIE).any(|value| value == secret))
    }

    fn accepts_host(&self, host: &str) -> bool {
        let Ok(authority) = host.parse::<Authority>() else {
            return false;
        };
        if host.contains('@') || authority.port_u16().unwrap_or(80) != self.listen.port() {
            return false;
        }
        let host = authority.host();
        if host.eq_ignore_ascii_case("localhost") {
            return self.listen.ip().is_loopback() || self.listen.ip().is_unspecified();
        }
        let literal = host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(host);
        literal
            .parse::<IpAddr>()
            .is_ok_and(|address| self.listen.ip().is_unspecified() || address == self.listen.ip())
    }
}

/// Find exact cookie names across all Cookie header lines.
pub(crate) fn cookie_values<'a>(
    headers: &'a HeaderMap,
    name: &'a str,
) -> impl Iterator<Item = &'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|line| line.to_str().ok())
        .flat_map(|line| line.split(';'))
        .filter_map(|entry| entry.trim().split_once('='))
        .filter_map(move |(key, value)| (key == name).then_some(value))
}

pub(crate) async fn guard(State(access): State<Access>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let path = request.uri().path();
    let mut response = if !access.accepts_host(host) {
        (
            StatusCode::MISDIRECTED_REQUEST,
            "Use the dashboard listener address.",
        )
            .into_response()
    } else if request.method() == Method::POST
        && headers
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok())
            .and_then(|origin| origin.strip_prefix("http://"))
            != Some(host)
    {
        (
            StatusCode::FORBIDDEN,
            "Open the dashboard to use its controls.",
        )
            .into_response()
    } else if !access.paired(headers)
        && !matches!(path, "/pair" | "/assets/console.css" | "/assets/htmx.js")
    {
        if headers.contains_key("hx-request") {
            (StatusCode::OK, [("hx-redirect", "/pair")]).into_response()
        } else if request.method() == Method::GET {
            Redirect::to("/pair").into_response()
        } else {
            (
                StatusCode::FORBIDDEN,
                "Pair this browser before starting a session.",
            )
                .into_response()
        }
    } else {
        next.run(request).await
    };
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; connect-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; form-action 'self'; frame-ancestors 'none'; base-uri 'none'"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_admission_tracks_bind_address_and_port() -> Result<()> {
        let access = Access::new("[::1]:8787".parse()?)?;
        assert!(access.accepts_host("[::1]:8787"));
        assert!(access.accepts_host("localhost:8787"));
        assert!(!access.accepts_host("other.example:8787"));
        assert!(!access.accepts_host("localhost:1111"));
        assert!(!access.accepts_host("other.example@localhost:8787"));
        Ok(())
    }

    #[test]
    fn network_listener_requires_exact_cookie() -> Result<()> {
        let access = Access::new("0.0.0.0:8787".parse()?)?;
        let mut headers = HeaderMap::new();
        assert!(!access.paired(&headers));
        let secret = access.pairing_code().unwrap();
        assert!(access.cookie("").is_none());
        headers.insert(header::COOKIE, format!("x{COOKIE}={secret}").parse()?);
        assert!(!access.paired(&headers));
        headers.insert(
            header::COOKIE,
            format!("other=1; {COOKIE}={secret}").parse()?,
        );
        assert!(access.paired(&headers));
        Ok(())
    }
}
