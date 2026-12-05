//! Bounded HTTP parsing, responses and strict cookie extraction.

use super::{Metrics, session::COOKIE, tls::Tls};
use crate::bootstrap::credentials::token_shape;
use std::io::{self, Read, Write};
use zeroize::Zeroizing;

pub(super) const MAX_HEAD: usize = 8192;
const MAX_BODY: usize = 1024;

pub(super) struct Head {
    pub(super) method: String,
    pub(super) path: String,
    headers: Vec<(String, Zeroizing<String>)>,
    pub(super) raw: Zeroizing<Vec<u8>>,
    pub(super) end: usize,
    pub(super) body_len: usize,
}
impl Head {
    pub(super) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// This API has no browser entry point. These browser-controlled headers
    /// are refusal signals, never proof that requests without them are trusted.
    pub(super) fn is_browser_request(&self) -> bool {
        self.headers.iter().any(|(name, _)| {
            name == "origin"
                || name.starts_with("sec-fetch-")
                || name.starts_with("access-control-request-")
        })
    }

    /// Transfer only the bytes the WebSocket parser still needs. Parsed header
    /// copies, including Cookie, are erased when this consumed owner returns.
    pub(super) fn into_prefix(self) -> (usize, Zeroizing<Vec<u8>>) {
        (self.end, self.raw)
    }
}

pub(super) fn parse_head(raw: &[u8]) -> Result<Option<Head>, &'static str> {
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut request = httparse::Request::new(&mut headers);
    let end = match request.parse(raw).map_err(|_| "invalid_http")? {
        httparse::Status::Partial => return Ok(None),
        httparse::Status::Complete(n) => n,
    };
    if end > MAX_HEAD || request.version != Some(1) {
        return Err("invalid_http");
    }
    let path = request.path.ok_or("invalid_http")?;
    if path.contains('?') || path.contains('#') {
        return Err("invalid_http");
    }
    let mut owned: Vec<(String, Zeroizing<String>)> = Vec::new();
    for header in request.headers {
        if header
            .value
            .iter()
            .any(|b| !b.is_ascii() || (b.is_ascii_control() && *b != b'\t'))
        {
            return Err("invalid_http");
        }
        let value = std::str::from_utf8(header.value)
            .map_err(|_| "invalid_http")?
            .trim_matches([' ', '\t']);
        if header.name.eq_ignore_ascii_case("transfer-encoding")
            || header.name.eq_ignore_ascii_case("expect")
            || owned
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(header.name))
        {
            return Err("ambiguous_http");
        }
        owned.push((
            header.name.to_ascii_lowercase(),
            Zeroizing::new(value.to_string()),
        ));
    }
    let content_length = owned
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("content-length"));
    let body_len = match content_length {
        Some((_, value)) if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) => {
            value.parse::<usize>().map_err(|_| "invalid_http")?
        }
        Some(_) => return Err("invalid_http"),
        None => 0,
    };
    if body_len > MAX_BODY {
        return Err("http_body_limit");
    }
    Ok(Some(Head {
        method: request.method.ok_or("invalid_http")?.into(),
        path: path.into(),
        headers: owned,
        raw: Zeroizing::new(raw.to_vec()),
        end,
        body_len,
    }))
}

pub(super) fn read_head(tls: &mut Tls) -> Result<Head, &'static str> {
    // A fixed scratch buffer cannot reallocate after receiving a credential or
    // Cookie. Only the complete bounded head is copied into its own owner.
    let mut raw = Zeroizing::new([0u8; MAX_HEAD]);
    let mut used = 0;
    loop {
        if let Some(head) = parse_head(&raw[..used])? {
            return Ok(head);
        }
        if used >= MAX_HEAD {
            return Err("http_head_limit");
        }
        let end = (used + 2048).min(MAX_HEAD);
        let n = tls
            .read(&mut raw[used..end])
            .map_err(|_| "http_read_failed")?;
        if n == 0 {
            return Err("http_read_failed");
        }
        used += n;
    }
}

pub(super) fn body(tls: &mut Tls, head: &Head) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let already = head.raw.len() - head.end;
    if already > head.body_len {
        return Err("http_trailing_data");
    }
    // Allocate once, before copying any secret prefix or reading its suffix.
    let mut bytes = Zeroizing::new(vec![0; head.body_len]);
    bytes[..already].copy_from_slice(&head.raw[head.end..]);
    tls.read_exact(&mut bytes[already..])
        .map_err(|_| "http_body_failed")?;
    // Inspect only plaintext already owned by rustls. Another stream read could
    // wait for future bytes even though the declared request body is complete.
    match tls.conn.reader().into_first_chunk() {
        Ok(chunk) if !chunk.is_empty() => return Err("http_trailing_data"),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
        Err(_) => return Err("http_body_failed"),
    }
    Ok(bytes)
}

pub(super) fn response(
    tls: &mut Tls,
    status: &str,
    kind: &str,
    body: &str,
    cookie: Option<&str>,
) -> io::Result<()> {
    let mut header = Zeroizing::new(format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nPragma: no-cache\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; base-uri 'none'; frame-ancestors 'none'\r\n",
        body.len()
    ));
    if let Some(cookie) = cookie {
        // Reserve before adding the secret; no growth may strand its old copy.
        header.reserve("Set-Cookie: ".len() + cookie.len() + 4);
        header.push_str("Set-Cookie: ");
        header.push_str(cookie);
        header.push_str("\r\n");
    }
    header.push_str("\r\n");
    tls.write_all(header.as_bytes())?;
    tls.write_all(body.as_bytes())?;
    tls.conn.send_close_notify();
    tls.flush()
}
pub(super) fn reject(tls: &mut Tls, status: &str, metrics: &Metrics) -> Result<(), &'static str> {
    metrics.update(|m| {
        m.http_rejected = m.http_rejected.saturating_add(1);
    });
    rejection_response(tls, status)
}

pub(super) fn reject_login_rate(tls: &mut Tls, metrics: &Metrics) -> Result<(), &'static str> {
    metrics.update(|m| {
        m.http_rejected = m.http_rejected.saturating_add(1);
        m.login_rate_rejected = m.login_rate_rejected.saturating_add(1);
    });
    rejection_response(tls, "429 Too Many Requests")
}

/// Internal failures remain visible to the trusted owner without disclosing
/// implementation details or counting them as rejected client requests.
pub(super) fn unavailable(tls: &mut Tls, code: &'static str) -> Result<(), &'static str> {
    response(
        tls,
        "503 Service Unavailable",
        "application/json",
        r#"{"error":"temporarily_unavailable"}"#,
        None,
    )
    .map_err(|_| "http_write_failed")?;
    Err(code)
}

fn rejection_response(tls: &mut Tls, status: &str) -> Result<(), &'static str> {
    response(
        tls,
        status,
        "application/json",
        r#"{"error":"request_rejected"}"#,
        None,
    )
    .map_err(|_| "http_write_failed")
}

pub(super) fn cookie_token(head: &Head) -> Option<&str> {
    let mut token = None;
    for item in head.header("cookie")?.split(';') {
        let (name, value) = item.trim().split_once('=')?;
        if name == COOKIE {
            if token.is_some() || !token_shape(value) {
                return None;
            }
            token = Some(value);
        }
    }
    token
}
