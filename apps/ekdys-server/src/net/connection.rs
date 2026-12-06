//! TLS handshake and fixed HTTP routes before WebSocket ownership begins.

use super::{
    Shared,
    http::{Head, body, cookie_token, read_head, reject, reject_login_rate, response, unavailable},
    session::{COOKIE, Sessions},
    tls::{HANDSHAKE_TIME, Socket, Tls},
    websocket::websocket,
};
use rustls::{ServerConnection, StreamOwned};
use serde::Deserialize;
use std::{
    net::TcpStream,
    sync::{Arc, Mutex},
    time::Instant,
};
use zeroize::Zeroizing;

/// Deserialize directly into the secret owner, without a general JSON Value
/// tree. The derived object parser still rejects duplicate/unknown fields.
fn login_credential(bytes: &[u8]) -> Option<Zeroizing<String>> {
    // Serde structs also accept positional arrays. The login contract permits
    // only an object; reject other roots before the typed parser allocates.
    if bytes.iter().find(|byte| !byte.is_ascii_whitespace()) != Some(&b'{') {
        return None;
    }
    fn secret<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Zeroizing<String>, D::Error> {
        String::deserialize(deserializer).map(Zeroizing::new)
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Login {
        #[serde(deserialize_with = "secret")]
        credential: Zeroizing<String>,
    }
    serde_json::from_slice::<Login>(bytes)
        .ok()
        .map(|login| login.credential)
}

fn session_cookie(token: &str) -> Zeroizing<String> {
    const SUFFIX: &str = "; Secure; HttpOnly; SameSite=Strict; Path=/";
    let mut cookie = Zeroizing::new(String::with_capacity(
        COOKIE.len() + 1 + token.len() + SUFFIX.len(),
    ));
    cookie.push_str(COOKIE);
    cookie.push('=');
    cookie.push_str(token);
    cookie.push_str(SUFFIX);
    cookie
}

/// Validate the empty request before touching session state. The caller has
/// already checked the route, Host and browser refusal; response I/O stays with it.
fn logout_session(head: &Head, sessions: &Mutex<Sessions>) -> Result<bool, &'static str> {
    if head.body_len != 0 || head.raw.len() != head.end {
        return Err("invalid_http");
    }
    match cookie_token(head) {
        Some(token) => sessions
            .lock()
            .map(|mut sessions| sessions.logout(token, Instant::now()))
            .map_err(|_| "session_lock_failed"),
        None => Ok(false),
    }
}

pub(super) fn connection(tcp: TcpStream, shared: Arc<Shared>) -> Result<(), &'static str> {
    // Some Unix targets inherit the listener's nonblocking mode on accept.
    tcp.set_nonblocking(false)
        .map_err(|_| "socket_configuration_failed")?;
    tcp.set_nodelay(true)
        .map_err(|_| "socket_configuration_failed")?;
    let deadline = Instant::now() + HANDSHAKE_TIME;
    let socket = Socket {
        tcp,
        #[cfg(any(not(unix), target_os = "aix"))]
        applied_read_timeout: None,
        #[cfg(any(not(unix), target_vendor = "apple", target_os = "aix"))]
        applied_write_timeout: None,
        #[cfg(test)]
        timeout_updates: (0, 0),
        #[cfg(test)]
        write_blocked: None,
        deadline,
        write_deadline: deadline,
        poll: HANDSHAKE_TIME,
        shutdown: shared.shutdown.clone(),
        close: None,
        #[cfg(unix)]
        wakeup: None,
    };
    let started = Instant::now();
    let handshake: Result<_, &'static str> = (|| {
        let mut tls = StreamOwned::new(
            ServerConnection::new(shared.tls.clone()).map_err(|_| "tls_failed")?,
            socket,
        );
        while tls.conn.is_handshaking() {
            tls.conn
                .complete_io(&mut tls.sock)
                .map_err(|_| "tls_failed")?;
        }
        Ok(tls)
    })();
    let elapsed = started.elapsed();
    shared.metrics.update(|m| {
        m.tls_handshake.record(elapsed);
        if handshake.is_err() {
            m.tls_failed = m.tls_failed.saturating_add(1);
        }
    });
    let mut tls = handshake?;
    let head = match read_head(&mut tls) {
        Ok(head) => head,
        Err("http_read_failed") => return Err("http_read_failed"),
        Err(_) => return reject(&mut tls, "400 Bad Request", &shared.metrics),
    };
    route(tls, head, shared)
}

pub(super) fn route(mut tls: Tls, head: Head, shared: Arc<Shared>) -> Result<(), &'static str> {
    shared.check_current(tls.sock.deadline)?;
    if head.header("host") != Some(shared.authority.as_str()) {
        return reject(&mut tls, "403 Forbidden", &shared.metrics);
    }
    if head.is_browser_request() {
        return reject(&mut tls, "403 Forbidden", &shared.metrics);
    }
    if head.method == "GET" && head.body_len != 0 {
        return reject(&mut tls, "400 Bad Request", &shared.metrics);
    }
    if head.method == "GET" && head.path != "/ws" && head.raw.len() != head.end {
        return reject(&mut tls, "400 Bad Request", &shared.metrics);
    }
    match (head.method.as_str(), head.path.as_str()) {
        ("GET", "/health") => response(
            &mut tls,
            "200 OK",
            "application/json",
            r#"{"transport":"ready"}"#,
            None,
        )
        .map_err(|_| "http_write_failed"),
        ("POST", "/session") => {
            if head.header("content-type") != Some("application/json")
                || head.header("content-length").is_none()
            {
                return reject(&mut tls, "400 Bad Request", &shared.metrics);
            }
            let allowed = shared
                .login_rate_limit
                .lock()
                .map(|mut rate_limit| rate_limit.allow(Instant::now()))
                .map_err(|_| "session_lock_failed");
            let allowed = match allowed {
                Ok(allowed) => allowed,
                Err(code) => return unavailable(&mut tls, code),
            };
            if !allowed {
                return reject_login_rate(&mut tls, &shared.metrics);
            }
            let bytes = match body(&mut tls, &head) {
                Ok(bytes) => bytes,
                Err("http_trailing_data") => {
                    return reject(&mut tls, "400 Bad Request", &shared.metrics);
                }
                Err(error) => return Err(error),
            };
            let Some(credential) = login_credential(&bytes) else {
                return reject(&mut tls, "400 Bad Request", &shared.metrics);
            };
            let token = shared
                .sessions
                .lock()
                .map_err(|_| "session_lock_failed")
                .and_then(|mut sessions| sessions.login(&credential, Instant::now()));
            drop(credential);
            drop(bytes);
            shared.check_current(tls.sock.deadline)?;
            match token {
                Ok(token) => response(
                    &mut tls,
                    "200 OK",
                    "application/json",
                    r#"{"ok":true}"#,
                    Some(&session_cookie(&token)),
                )
                .map_err(|_| "http_write_failed"),
                Err("unauthorized") => reject(&mut tls, "401 Unauthorized", &shared.metrics),
                Err(error) => unavailable(&mut tls, error),
            }
        }
        ("POST", "/logout") => {
            match logout_session(&head, &shared.sessions) {
                Ok(true) => {}
                Ok(false) => return reject(&mut tls, "401 Unauthorized", &shared.metrics),
                Err("invalid_http") => {
                    return reject(&mut tls, "400 Bad Request", &shared.metrics);
                }
                Err(code) => return unavailable(&mut tls, code),
            }
            response(
                &mut tls,
                "200 OK",
                "application/json",
                r#"{"ok":true}"#,
                Some(&format!(
                    "{COOKIE}=; Secure; HttpOnly; SameSite=Strict; Path=/; Max-Age=0"
                )),
            )
            .map_err(|_| "http_write_failed")
        }
        ("GET", "/ws") => websocket(tls, head, shared),
        _ => reject(&mut tls, "404 Not Found", &shared.metrics),
    }
}

#[cfg(test)]
mod tests;
