use super::logout_session;
use crate::bootstrap::credentials::tests::from_tokens;
use crate::net::{
    http::{Head, parse_head},
    session::{COOKIE, Sessions},
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Instant,
};

#[test]
fn login_schema_rejects_extreme_shapes_before_valid_bounded_input_recovers() {
    use super::login_credential;
    let token = "1".repeat(64);
    for input in [
        Vec::new(),
        b"null".to_vec(),
        b"{}".to_vec(),
        b"{\"credential\":null}".to_vec(),
        format!(r#"{{"credential":[{}]}}"#, "[".repeat(500)).into_bytes(),
        format!(r#"{{"credential":"{token}","credential":"{token}"}}"#).into_bytes(),
        format!(r#"{{"credential":"{token}","extra":null}}"#).into_bytes(),
        format!(r#"{{"credential":"{token}"}}x"#).into_bytes(),
        b"{\"credential\":\"\xff\"}".to_vec(),
    ] {
        assert!(login_credential(&input).is_none());
    }
    let mut exact = format!(r#"{{"credential":"{token}"}}"#).into_bytes();
    exact.resize(1024, b' ');
    assert!(login_credential(&exact).is_some_and(|credential| credential.as_str() == token));
    let escaped = format!(r#"{{"\u0063redential":"{}"}}"#, "\\u0031".repeat(64));
    assert!(
        login_credential(escaped.as_bytes()).is_some_and(|credential| credential.as_str() == token)
    );
}

struct SessionPair {
    sessions: Mutex<Sessions>,
    tokens: [zeroize::Zeroizing<String>; 2],
    closes: [Arc<AtomicBool>; 2],
    expires: [Instant; 2],
}

impl SessionPair {
    fn new() -> Self {
        let mut sessions = Sessions {
            credentials: from_tokens([&"1".repeat(64), &"2".repeat(64)]),
            slots: Default::default(),
        };
        let now = Instant::now();
        let tokens = [
            sessions.login(&"1".repeat(64), now).unwrap(),
            sessions.login(&"2".repeat(64), now).unwrap(),
        ];
        let closes = [
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        ];
        // These are synthetic registrations to observe Sessions::logout's
        // close signals, not proof that a real socket or Lease was reclaimed.
        for (index, close) in closes.iter().enumerate() {
            sessions.slots[index].active = Some((index as u64 + 1, close.clone()));
        }
        let expires =
            std::array::from_fn(|index| sessions.slots[index].session.as_ref().unwrap().expires);
        Self {
            sessions: Mutex::new(sessions),
            tokens,
            closes,
            expires,
        }
    }

    fn assert_unchanged(&self) {
        let sessions = self.sessions.lock().unwrap();
        for (index, token) in self.tokens.iter().enumerate() {
            assert_eq!(sessions.subject_index(token, Instant::now()), Some(index));
            let slot = &sessions.slots[index];
            assert_eq!(slot.session.as_ref().unwrap().expires, self.expires[index]);
        }
        assert_registrations(&sessions, &self.closes);
    }
}

fn assert_registrations(sessions: &Sessions, closes: &[Arc<AtomicBool>; 2]) {
    for (index, expected_close) in closes.iter().enumerate() {
        let (connection, close) = sessions.slots[index].active.as_ref().unwrap();
        assert_eq!(*connection, index as u64 + 1);
        assert!(Arc::ptr_eq(close, expected_close));
        assert!(!close.load(Ordering::Acquire));
    }
}

fn logout_head(length: Option<usize>, cookie: Option<&str>, trailing: &str) -> Head {
    let mut request = String::from(
        "POST /logout HTTP/1.1\r\nHost: localhost:443\r\nOrigin: https://localhost:443\r\n",
    );
    if let Some(length) = length {
        request.push_str(&format!("Content-Length: {length}\r\n"));
    }
    if let Some(cookie) = cookie {
        request.push_str(&format!("Cookie: {cookie}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(trailing);
    parse_head(request.as_bytes()).unwrap().unwrap()
}

fn cookie(token: &str) -> String {
    format!("{COOKIE}={token}")
}

#[test]
fn logout_rejects_buffered_body_before_revocation_then_valid_empty_requests_recover() {
    let pair = SessionPair::new();
    pair.assert_unchanged();
    let first_cookie = cookie(&pair.tokens[0]);
    for (length, trailing) in [
        (None, "unexpected"),
        (Some(0), "unexpected"),
        (
            Some(0),
            "GET /health HTTP/1.1\r\nHost: localhost:443\r\n\r\n",
        ),
        (Some(1), ""),
        (Some(1), "x"),
    ] {
        let head = logout_head(length, Some(&first_cookie), trailing);
        assert_eq!(logout_session(&head, &pair.sessions), Err("invalid_http"));
        pair.assert_unchanged();
    }

    // An absent Content-Length still means an empty request. A successful
    // logout revokes only its own subject, without taking the I/O owner's slot.
    let head = logout_head(None, Some(&first_cookie), "");
    assert_eq!(logout_session(&head, &pair.sessions), Ok(true));
    assert_eq!(logout_session(&head, &pair.sessions), Ok(false));
    let recovered_close = Arc::new(AtomicBool::new(false));
    let recovered = {
        let mut sessions = pair.sessions.lock().unwrap();
        assert!(sessions.slots[0].session.is_none());
        assert!(pair.closes[0].load(Ordering::Acquire));
        let (connection, close) = sessions.slots[0].active.as_ref().unwrap();
        assert_eq!(*connection, 1);
        assert!(Arc::ptr_eq(close, &pair.closes[0]));
        assert_eq!(
            sessions.subject_index(&pair.tokens[1], Instant::now()),
            Some(1)
        );
        assert_eq!(
            sessions.slots[1].session.as_ref().unwrap().expires,
            pair.expires[1]
        );
        assert!(!pair.closes[1].load(Ordering::Acquire));
        // Model the separate owner's release before a synthetic registration.
        sessions.slots[0].active.take();
        let token = sessions.login(&"1".repeat(64), Instant::now()).unwrap();
        sessions.slots[0].active = Some((3, recovered_close.clone()));
        token
    };
    assert_eq!(logout_session(&head, &pair.sessions), Ok(false));
    assert!(!recovered_close.load(Ordering::Acquire));
    let head = logout_head(Some(0), Some(&cookie(&recovered)), "");
    assert_eq!(logout_session(&head, &pair.sessions), Ok(true));
    assert!(recovered_close.load(Ordering::Acquire));
    assert!(!pair.closes[1].load(Ordering::Acquire));
    let head = logout_head(Some(0), Some(&cookie(&pair.tokens[1])), "");
    assert_eq!(logout_session(&head, &pair.sessions), Ok(true));
    assert!(pair.closes[1].load(Ordering::Acquire));
    let sessions = pair.sessions.lock().unwrap();
    assert!(sessions.slots.iter().all(|slot| slot.session.is_none()));
}

#[test]
fn logout_cookie_expiry_and_poison_failures_preserve_order_before_a_fresh_store_recovers() {
    let pair = SessionPair::new();
    pair.assert_unchanged();
    let valid_cookie = cookie(&pair.tokens[1]);
    let malformed_cookie = format!("{COOKIE}=short");
    let duplicate_cookie = format!("{valid_cookie}; {valid_cookie}");
    // Three distinct candidates guarantee a token absent from the two slots.
    let unknown = (0..3)
        .map(|value| format!("{value:064x}"))
        .find(|candidate| !pair.tokens.iter().any(|token| token.as_str() == candidate))
        .unwrap();
    let unknown_cookie = cookie(&unknown);
    for candidate in [
        None,
        Some(malformed_cookie.as_str()),
        Some(duplicate_cookie.as_str()),
        Some(unknown_cookie.as_str()),
    ] {
        let head = logout_head(Some(0), candidate, "");
        assert_eq!(logout_session(&head, &pair.sessions), Ok(false));
        pair.assert_unchanged();
    }

    let expired = Instant::now();
    pair.sessions.lock().unwrap().slots[0]
        .session
        .as_mut()
        .unwrap()
        .expires = expired;
    let head = logout_head(Some(0), Some(&cookie(&pair.tokens[0])), "");
    assert_eq!(logout_session(&head, &pair.sessions), Ok(false));
    {
        let sessions = pair.sessions.lock().unwrap();
        assert_eq!(sessions.slots[0].session.as_ref().unwrap().expires, expired);
        assert_eq!(
            sessions.subject_index(&pair.tokens[0], Instant::now()),
            None
        );
        assert_eq!(
            sessions.subject_index(&pair.tokens[1], Instant::now()),
            Some(1)
        );
        assert_registrations(&sessions, &pair.closes);
    }

    let sessions = Arc::new(pair.sessions);
    let failing_owner = sessions.clone();
    let owner_failed = thread::spawn(move || {
        let _guard = failing_owner.lock().unwrap();
        panic!("synthetic session owner failure");
    })
    .join();
    for head in [
        logout_head(Some(1), None, ""),
        logout_head(None, Some(&valid_cookie), "unexpected"),
        logout_head(Some(0), Some(&valid_cookie), "unexpected"),
    ] {
        assert_eq!(logout_session(&head, &sessions), Err("invalid_http"));
    }
    for candidate in [
        None,
        Some(malformed_cookie.as_str()),
        Some(duplicate_cookie.as_str()),
    ] {
        let head = logout_head(Some(0), candidate, "");
        assert_eq!(logout_session(&head, &sessions), Ok(false));
    }
    let head = logout_head(Some(0), Some(&valid_cookie), "");
    assert_eq!(logout_session(&head, &sessions), Err("session_lock_failed"));
    {
        let sessions = sessions
            .lock()
            .err()
            .expect("store remains poisoned")
            .into_inner();
        assert_eq!(sessions.slots[0].session.as_ref().unwrap().expires, expired);
        assert_eq!(
            sessions.subject_index(&pair.tokens[1], Instant::now()),
            Some(1)
        );
        assert_registrations(&sessions, &pair.closes);
    }
    assert!(owner_failed.is_err());

    let recovered = SessionPair::new();
    recovered.assert_unchanged();
    for (index, length) in [None, Some(0)].into_iter().enumerate() {
        let head = logout_head(length, Some(&cookie(&recovered.tokens[index])), "");
        assert_eq!(logout_session(&head, &recovered.sessions), Ok(true));
        assert!(recovered.closes[index].load(Ordering::Acquire));
    }
    assert!(
        recovered
            .sessions
            .lock()
            .unwrap()
            .slots
            .iter()
            .all(|slot| slot.session.is_none())
    );
}
