//! Pure protocol, session and fixed-window rules; no socket or TLS connection.

mod credential_updates;

use super::{
    RateLimit, SessionControl,
    http::{Head, MAX_HEAD, cookie_token, parse_head},
    session::{COOKIE, SESSION_TTL, Sessions},
};
use crate::bootstrap::credentials::{
    tests::{HASHES, from_subject_tokens, from_tokens},
    token_shape,
};
use crate::engine::RequestControl;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

fn event_revision(result: crate::engine::DispatchResult) -> u64 {
    match result {
        crate::engine::DispatchResult::Event(commit) => commit.revision,
        crate::engine::DispatchResult::Data(_)
        | crate::engine::DispatchResult::Publication(_)
        | crate::engine::DispatchResult::Upload(_) => {
            panic!("expected an application event commit")
        }
    }
}

fn head(headers: &str) -> Result<Head, &'static str> {
    parse_head(format!("GET / HTTP/1.1\r\nHost: localhost:443\r\n{headers}\r\n").as_bytes())?
        .ok_or("incomplete")
}
#[test]
fn rejects_ambiguous_headers_and_bodies() {
    for headers in [
        "host: localhost:443\r\n",
        "Transfer-Encoding: chunked\r\n",
        "Content-Length: 1\r\nContent-Length: 1\r\n",
        "Content-Length: +1\r\n",
        "Content-Length: 1025\r\n",
        "Expect: 100-continue\r\n",
    ] {
        assert!(head(headers).is_err());
    }
    assert!(head("Content-Length: 1024\r\n").is_ok());
    assert!(parse_head(b"GET /?token=x HTTP/1.1\r\nHost: localhost:443\r\n\r\n").is_err());
}

#[test]
fn browser_headers_are_refused_without_treating_absence_as_identity() {
    for headers in [
        "Origin: https://localhost:443\r\n",
        "oRiGiN: null\r\n",
        "Origin:\r\n",
        "Sec-Fetch-Site: same-origin\r\n",
        "sEc-FeTcH-Mode: navigate\r\n",
        "Sec-Fetch-Future:\r\n",
        "Access-Control-Request-Method: POST\r\n",
        "aCcEsS-CoNtRoL-ReQuEsT-Headers:\r\n",
    ] {
        assert!(head(headers).unwrap().is_browser_request());
    }
    for headers in [
        "",
        "User-Agent: ekdys-cli\r\n",
        "Sec-WebSocket-Version: 13\r\n",
    ] {
        assert!(!head(headers).unwrap().is_browser_request());
    }
    assert!(head("Origin: null\r\nORIGIN: null\r\n").is_err());
}
#[test]
fn preserves_handshake_and_frame_prefix_and_limits_headers() {
    let raw = b"GET /ws HTTP/1.1\r\nHost: localhost:443\r\n\r\nFRAME";
    let parsed = parse_head(raw).unwrap().unwrap();
    assert_eq!(parsed.raw.as_slice(), raw);
    assert_eq!(&parsed.raw[parsed.end..], b"FRAME");
    assert!(head(&format!("X: {}\r\n", "a".repeat(MAX_HEAD))).is_err());
    let many = (0..32).map(|i| format!("X-{i}: x\r\n")).collect::<String>();
    assert!(head(&many).is_err());
}
#[test]
fn strict_cookie_and_random_token_encoding() {
    assert!(
        cookie_token(&head(&format!("Cookie: {COOKIE}={}\r\n", "1".repeat(64))).unwrap()).is_some()
    );
    assert!(
        cookie_token(
            &head(&format!(
                "Cookie: {COOKIE}={0}; {COOKIE}={0}\r\n",
                "1".repeat(64)
            ))
            .unwrap()
        )
        .is_none()
    );
    assert!(cookie_token(&head(&format!("Cookie: {COOKIE}=short\r\n")).unwrap()).is_none());
    assert!(!token_shape(&"A".repeat(64)));
    assert!(!token_shape(&"a".repeat(63)));
}
#[test]
fn connection_binding_cannot_survive_relogin_or_release_its_replacement() {
    use super::session::BindError;
    let credential = "1".repeat(64);
    let mut sessions = Sessions {
        credentials: from_tokens([&credential, &"2".repeat(64)]),
        slots: Default::default(),
    };
    let now = Instant::now();
    let token = sessions.login(&credential, now).unwrap();
    let closing = Arc::new(AtomicBool::new(false));
    let old = sessions.bind_connection(&token, 1, &closing, now).unwrap();
    let open = Arc::new(AtomicBool::new(false));
    assert_eq!(
        sessions.bind_connection(&token, 2, &open, now).err(),
        Some(BindError::Active)
    );
    let token = sessions.login(&credential, now).unwrap();
    assert!(!sessions.is_current(&old, now));
    assert_eq!(
        sessions.bind_connection(&token, 2, &open, now).err(),
        Some(BindError::Closing)
    );
    sessions.release_connection(&old);
    let new = sessions.bind_connection(&token, 2, &open, now).unwrap();
    sessions.release_connection(&old);
    assert!(!sessions.is_current(&old, now));
    assert!(sessions.is_current(&new, now));
    assert!(!sessions.is_current(&new, now + SESSION_TTL));
    assert!(sessions.logout(&token, now));
    assert!(!sessions.is_current(&new, now));
}

#[test]
fn two_subjects_preserve_failed_login_then_replace_logout_expire_and_recover() {
    let mut sessions = Sessions {
        credentials: from_tokens([&"1".repeat(64), &"2".repeat(64)]),
        slots: Default::default(),
    };
    let started = Instant::now();
    let first = sessions.login(&"1".repeat(64), started).unwrap();
    let second_login = started + Duration::from_secs(2);
    let second = sessions.login(&"2".repeat(64), second_login).unwrap();
    let closes = [
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    ];
    for (index, close) in closes.iter().enumerate() {
        sessions.slots[index].active = Some((index as u64 + 1, close.clone()));
    }
    let failed_login = started + Duration::from_secs(3);
    for credential in [
        "wrong".into(),
        "3".repeat(64),
        "A".repeat(64),
        HASHES[0].into(),
        HASHES[1].into(),
    ] {
        assert!(matches!(
            sessions.login(&credential, failed_login),
            Err("unauthorized")
        ));
        for (index, token, expires) in [
            (0, &first, started + SESSION_TTL),
            (1, &second, second_login + SESSION_TTL),
        ] {
            assert_eq!(sessions.subject_index(token, failed_login), Some(index));
            assert_eq!(
                sessions.slots[index].session.as_ref().unwrap().expires,
                expires
            );
            let (connection, close) = sessions.slots[index].active.as_ref().unwrap();
            assert_eq!(*connection, index as u64 + 1);
            assert!(Arc::ptr_eq(close, &closes[index]));
            assert!(!close.load(Ordering::Acquire));
        }
    }

    let replacement_time = started + Duration::from_secs(4);
    let replacement = sessions.login(&"1".repeat(64), replacement_time).unwrap();
    assert_ne!(first, replacement);
    assert_eq!(sessions.subject_index(&first, replacement_time), None);
    assert_eq!(
        sessions.subject_index(&replacement, replacement_time),
        Some(0)
    );
    assert_eq!(sessions.subject_index(&second, replacement_time), Some(1));
    assert!(closes[0].load(Ordering::Acquire));
    assert!(!closes[1].load(Ordering::Acquire));
    assert_eq!(sessions.slots[0].active.as_ref().unwrap().0, 1);
    assert_eq!(
        sessions.slots[0].session.as_ref().unwrap().expires,
        replacement_time + SESSION_TTL
    );

    // Model the separate I/O owner's release and a fresh registration. These
    // synthetic flags do not prove a real connection or lease was reclaimed.
    sessions.slots[0].active.take();
    let replacement_close = Arc::new(AtomicBool::new(false));
    sessions.slots[0].active = Some((3, replacement_close.clone()));
    let logout_time = started + Duration::from_secs(5);
    assert!(!sessions.logout(&first, logout_time));
    assert!(!replacement_close.load(Ordering::Acquire));
    assert!(sessions.logout(&replacement, logout_time));
    assert!(replacement_close.load(Ordering::Acquire));
    assert!(sessions.slots[0].session.is_none());
    assert!(!sessions.logout(&replacement, logout_time));
    assert_eq!(sessions.subject_index(&second, logout_time), Some(1));
    assert!(!closes[1].load(Ordering::Acquire));

    let recovery_time = started + Duration::from_secs(6);
    let recovered_first = sessions.login(&"1".repeat(64), recovery_time).unwrap();
    let second_expires = second_login + SESSION_TTL;
    for (time, expected) in [
        (second_expires - Duration::from_nanos(1), Some(1)),
        (second_expires, None),
        (second_expires + Duration::from_nanos(1), None),
    ] {
        assert_eq!(sessions.subject_index(&second, time), expected);
        assert_eq!(sessions.subject_index(&recovered_first, time), Some(0));
    }
    assert!(!sessions.logout(&second, second_expires + Duration::from_nanos(1)));
    // Lookup only rejects expiry. The I/O owner checks the same deadline;
    // lookup itself neither clears the slot nor sends its close signal.
    assert!(sessions.slots[1].session.is_some());
    assert_eq!(sessions.slots[1].active.as_ref().unwrap().0, 2);
    assert!(!closes[1].load(Ordering::Acquire));

    let recovered_second = sessions
        .login(&"2".repeat(64), second_expires + Duration::from_secs(1))
        .unwrap();
    assert!(closes[1].load(Ordering::Acquire));
    let first_expires = recovery_time + SESSION_TTL;
    assert_eq!(
        sessions.subject_index(&recovered_first, first_expires),
        None
    );
    assert_eq!(
        sessions.subject_index(&recovered_second, first_expires),
        Some(1)
    );
    let final_time = first_expires + Duration::from_secs(1);
    let fresh_first = sessions.login(&"1".repeat(64), final_time).unwrap();
    assert_eq!(sessions.subject_index(&fresh_first, final_time), Some(0));
    assert_eq!(
        sessions.subject_index(&recovered_second, final_time),
        Some(1)
    );
    for retired in [&first, &replacement, &recovered_first, &second] {
        assert_eq!(sessions.subject_index(retired, final_time), None);
        assert!(!sessions.logout(retired, final_time));
    }
    assert_eq!(sessions.subject_index(&fresh_first, final_time), Some(0));
    assert_eq!(
        sessions.subject_index(&recovered_second, final_time),
        Some(1)
    );
}
#[test]
fn trusted_session_revocation_preserves_other_subject_and_owner_then_recovers_from_poison() {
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
    for (index, close) in closes.iter().enumerate() {
        sessions.slots[index].active = Some((index as u64 + 1, Arc::clone(close)));
    }
    let sessions = Arc::new(Mutex::new(sessions));
    let control = SessionControl::new(Arc::clone(&sessions));
    for subject in ["", "1", "subject:unknown"] {
        assert_eq!(control.revoke(subject), Err("invalid_subject"));
    }
    {
        let sessions = sessions.lock().unwrap();
        for (index, token) in tokens.iter().enumerate() {
            assert_eq!(sessions.subject_index(token, now), Some(index));
            assert_eq!(
                sessions.slots[index].session.as_ref().unwrap().expires,
                now + SESSION_TTL
            );
            assert!(!closes[index].load(Ordering::Acquire));
        }
    }
    assert_eq!(control.revoke("subject:1"), Ok(()));
    assert_eq!(control.revoke("subject:1"), Ok(()));
    let replacement_close = Arc::new(AtomicBool::new(false));
    let replacement = {
        let mut sessions = sessions.lock().unwrap();
        assert!(sessions.slots[0].session.is_none());
        assert_eq!(sessions.subject_index(&tokens[0], now), None);
        assert_eq!(sessions.subject_index(&tokens[1], now), Some(1));
        assert_eq!(
            sessions.slots[1].session.as_ref().unwrap().expires,
            now + SESSION_TTL
        );
        assert!(closes[0].load(Ordering::Acquire));
        assert!(!closes[1].load(Ordering::Acquire));
        let (connection, close) = sessions.slots[0].active.as_ref().unwrap();
        assert_eq!(*connection, 1);
        assert!(Arc::ptr_eq(close, &closes[0]));
        let token = sessions.login(&"1".repeat(64), now).unwrap();
        assert_ne!(token, tokens[0]);
        assert_eq!(sessions.slots[0].active.as_ref().unwrap().0, 1);
        // Only model the original owner's release here. These registrations
        // prove close signals and ownership, not real socket/Lease cleanup.
        sessions.slots[0].active.take();
        sessions.slots[0].active = Some((3, Arc::clone(&replacement_close)));
        token
    };
    assert!(!replacement_close.load(Ordering::Acquire));
    assert_eq!(control.revoke("subject:2"), Ok(()));
    assert_eq!(control.revoke("subject:2"), Ok(()));
    {
        let sessions = sessions.lock().unwrap();
        assert_eq!(sessions.subject_index(&replacement, now), Some(0));
        assert_eq!(sessions.subject_index(&tokens[1], now), None);
        assert!(sessions.slots[1].session.is_none());
        assert_eq!(sessions.slots[1].active.as_ref().unwrap().0, 2);
        assert!(closes[1].load(Ordering::Acquire));
        assert!(!replacement_close.load(Ordering::Acquire));
    }
    let poisoned = Arc::clone(&sessions);
    assert!(
        std::thread::spawn(move || {
            let _guard = poisoned.lock().unwrap();
            panic!("synthetic session owner failure");
        })
        .join()
        .is_err()
    );
    for subject in ["", "1", "subject:unknown", "subject:1", "subject:2"] {
        assert_eq!(control.revoke(subject), Err("session_lock_failed"));
    }
    {
        let sessions = sessions
            .lock()
            .err()
            .expect("store remains poisoned")
            .into_inner();
        assert_eq!(sessions.subject_index(&replacement, now), Some(0));
        assert_eq!(sessions.slots[0].active.as_ref().unwrap().0, 3);
        assert!(Arc::ptr_eq(
            &sessions.slots[0].active.as_ref().unwrap().1,
            &replacement_close
        ));
        assert!(!replacement_close.load(Ordering::Acquire));
        assert!(sessions.slots[1].session.is_none());
        assert_eq!(sessions.slots[1].active.as_ref().unwrap().0, 2);
    }
    let fresh = Arc::new(Mutex::new(Sessions {
        credentials: from_tokens([&"1".repeat(64), &"2".repeat(64)]),
        slots: Default::default(),
    }));
    let recovered = SessionControl::new(Arc::clone(&fresh));
    assert_eq!(recovered.revoke("subject:1"), Ok(()));
    let token = fresh.lock().unwrap().login(&"1".repeat(64), now).unwrap();
    assert_eq!(fresh.lock().unwrap().subject_index(&token, now), Some(0));
    assert_eq!(recovered.revoke("subject:1"), Ok(()));
    assert_eq!(fresh.lock().unwrap().subject_index(&token, now), None);
    assert_eq!(control.revoke("subject:1"), Err("session_lock_failed"));
}

#[test]
fn credential_revocation_blocks_relogin_preserves_peer_and_requires_explicit_new_material() {
    for (index, subject) in ["subject:1", "subject:2"].into_iter().enumerate() {
        let peer = 1 - index;
        let credentials = ["1".repeat(64), "2".repeat(64)];
        let mut sessions = Sessions {
            credentials: from_tokens(credentials.each_ref().map(String::as_str)),
            slots: Default::default(),
        };
        let now = Instant::now();
        let tokens = credentials
            .each_ref()
            .map(|secret| sessions.login(secret, now).unwrap());
        let closes = std::array::from_fn::<_, 2, _>(|_| Arc::new(AtomicBool::new(false)));
        for (slot, close) in sessions.slots.iter_mut().zip(&closes) {
            // Observe only the state and close signal. No real connection or
            // Lease is created or reclaimed by this pure session journey.
            slot.active = Some((1, Arc::clone(close)));
        }
        let peer_expiry = sessions.slots[peer].session.as_ref().unwrap().expires;
        let sessions = Arc::new(Mutex::new(sessions));
        let control = SessionControl::new(Arc::clone(&sessions));
        let assert_peer = |sessions: &Sessions| {
            assert_eq!(sessions.subject_index(&tokens[peer], now), Some(peer));
            assert_eq!(
                sessions.credentials.subject_index(&credentials[peer]),
                Some(peer)
            );
            assert_eq!(
                sessions.slots[peer].session.as_ref().unwrap().expires,
                peer_expiry
            );
            let (connection, close) = sessions.slots[peer].active.as_ref().unwrap();
            assert_eq!(*connection, 1);
            assert!(Arc::ptr_eq(close, &closes[peer]));
            assert!(!close.load(Ordering::Acquire));
        };

        for invalid in ["", "1", "subject:unknown"] {
            assert_eq!(control.revoke_credential(invalid), Err("invalid_subject"));
        }
        {
            let sessions = sessions.lock().unwrap();
            for (slot, token) in tokens.iter().enumerate() {
                assert_eq!(sessions.subject_index(token, now), Some(slot));
                assert_eq!(
                    sessions.credentials.subject_index(&credentials[slot]),
                    Some(slot)
                );
                assert!(!closes[slot].load(Ordering::Acquire));
            }
        }

        // Revoking a session still permits an explicit login with its unchanged
        // credential. Credential revocation has a separate, stronger effect.
        assert_eq!(control.revoke(subject), Ok(()));
        let replacement_close = Arc::new(AtomicBool::new(false));
        let replacement = {
            let mut sessions = sessions.lock().unwrap();
            assert_eq!(sessions.subject_index(&tokens[index], now), None);
            assert!(closes[index].load(Ordering::Acquire));
            assert!(sessions.slots[index].session.is_none());
            assert_peer(&sessions);
            // Model the I/O owner's separate retirement and next registration.
            sessions.slots[index].active.take();
            let replacement = sessions.login(&credentials[index], now).unwrap();
            sessions.slots[index].active = Some((2, Arc::clone(&replacement_close)));
            replacement
        };
        assert_eq!(control.revoke_credential(subject), Ok(()));
        assert_eq!(control.revoke_credential(subject), Ok(()));
        assert_eq!(control.revoke(subject), Ok(()));
        {
            let mut sessions = sessions.lock().unwrap();
            assert!(
                sessions
                    .credentials
                    .subject_index(&credentials[index])
                    .is_none()
            );
            assert!(sessions.slots[index].session.is_none());
            assert_eq!(sessions.subject_index(&replacement, now), None);
            assert!(replacement_close.load(Ordering::Acquire));
            let (connection, close) = sessions.slots[index].active.as_ref().unwrap();
            assert_eq!(*connection, 2);
            assert!(Arc::ptr_eq(close, &replacement_close));
            assert_eq!(
                sessions.login(&credentials[index], now),
                Err("unauthorized")
            );
            assert_eq!(sessions.login("", now), Err("unauthorized"));
            assert!(
                sessions
                    .credentials
                    .subject_index(&credentials[index])
                    .is_none()
            );
            assert_peer(&sessions);
        }

        let poisoned = Arc::clone(&sessions);
        assert!(
            std::thread::spawn(move || {
                let _guard = poisoned.lock().unwrap();
                panic!("synthetic session lock failure");
            })
            .join()
            .is_err()
        );
        for target in ["", "1", "subject:unknown", "subject:1", "subject:2"] {
            assert_eq!(
                control.revoke_credential(target),
                Err("session_lock_failed")
            );
        }
        {
            // Test-only inspection proves failed management did not mutate the
            // table; production never uses a poisoned guard to authenticate.
            let sessions = sessions.lock().err().unwrap().into_inner();
            assert!(
                sessions
                    .credentials
                    .subject_index(&credentials[index])
                    .is_none()
            );
            assert!(sessions.slots[index].session.is_none());
            assert_eq!(sessions.slots[index].active.as_ref().unwrap().0, 2);
            assert_peer(&sessions);
        }

        // A new table models an explicit restart with different operator-supplied
        // material. The old process remains revoked and cannot be reapproved.
        let fresh_credentials = ["3".repeat(64), "4".repeat(64)];
        let mut fresh = Sessions {
            credentials: from_tokens(fresh_credentials.each_ref().map(String::as_str)),
            slots: Default::default(),
        };
        for old in &credentials {
            assert_eq!(fresh.login(old, now), Err("unauthorized"));
        }
        for (slot, secret) in fresh_credentials.iter().enumerate() {
            let token = fresh.login(secret, now).unwrap();
            assert_eq!(fresh.subject_index(&token, now), Some(slot));
            assert!(fresh.slots[slot].active.is_none());
        }
        assert_eq!(
            control.revoke_credential(subject),
            Err("session_lock_failed")
        );
    }
}

#[test]
fn explicit_identity_survives_reordered_bootstrap_and_only_new_material_restores_login() {
    let first_secret = "1".repeat(64);
    let peer_secret = "2".repeat(64);
    let replacement_secret = "3".repeat(64);
    let initial = [
        ("subject:operator", first_secret.as_str()),
        ("subject:peer", peer_secret.as_str()),
    ];
    let reordered = [initial[1], initial[0]];
    let now = Instant::now();
    for bootstrap in [initial, reordered] {
        let credentials = from_subject_tokens(bootstrap);
        let target = credentials.index_for_id("subject:operator").unwrap();
        let peer = credentials.index_for_id("subject:peer").unwrap();
        assert_ne!(target, peer);
        let mut sessions = Sessions {
            credentials,
            slots: Default::default(),
        };
        let target_token = sessions.login(&first_secret, now).unwrap();
        let peer_token = sessions.login(&peer_secret, now).unwrap();
        assert_eq!(sessions.subject_index(&target_token, now), Some(target));
        assert_eq!(sessions.subject_index(&peer_token, now), Some(peer));
        let target_close = Arc::new(AtomicBool::new(false));
        let peer_close = Arc::new(AtomicBool::new(false));
        sessions.slots[target].active = Some((10, Arc::clone(&target_close)));
        sessions.slots[peer].active = Some((11, Arc::clone(&peer_close)));
        let sessions = Arc::new(Mutex::new(sessions));
        let control = SessionControl::new(Arc::clone(&sessions));

        for unknown in ["1", "2", "subject:missing", "subject:Operator"] {
            assert_eq!(control.revoke(unknown), Err("invalid_subject"));
            assert_eq!(control.revoke_credential(unknown), Err("invalid_subject"));
        }
        {
            let state = sessions.lock().unwrap();
            assert_eq!(state.subject_index(&target_token, now), Some(target));
            assert_eq!(state.subject_index(&peer_token, now), Some(peer));
            assert!(!target_close.load(Ordering::Acquire));
            assert!(!peer_close.load(Ordering::Acquire));
        }
        assert_eq!(control.revoke("subject:operator"), Ok(()));
        let replacement = {
            let mut state = sessions.lock().unwrap();
            assert_eq!(state.subject_index(&target_token, now), None);
            assert_eq!(state.subject_index(&peer_token, now), Some(peer));
            assert!(target_close.load(Ordering::Acquire));
            assert!(!peer_close.load(Ordering::Acquire));
            // The original lease still owns its active registration.
            assert_eq!(state.slots[target].active.as_ref().unwrap().0, 10);
            state.login(&first_secret, now).unwrap()
        };
        assert_eq!(control.revoke_credential("subject:operator"), Ok(()));
        assert_eq!(control.revoke_credential("subject:operator"), Ok(()));
        assert_eq!(control.revoke("subject:operator"), Ok(()));
        {
            let mut state = sessions.lock().unwrap();
            assert_eq!(
                state.credentials.index_for_id("subject:operator"),
                Some(target)
            );
            assert_eq!(state.subject_index(&replacement, now), None);
            assert_eq!(state.login(&first_secret, now), Err("unauthorized"));
            assert_eq!(state.login(&replacement_secret, now), Err("unauthorized"));
            assert_eq!(state.subject_index(&peer_token, now), Some(peer));
            assert_eq!(
                state.slots[peer].session.as_ref().unwrap().expires,
                now + SESSION_TTL
            );
            assert_eq!(state.slots[peer].active.as_ref().unwrap().0, 11);
            assert!(!peer_close.load(Ordering::Acquire));
        }

        // A new owner explicitly loads the same identities in another order
        // with a new target verifier. Neither credentials nor sessions migrate.
        let mut fresh = Sessions {
            credentials: from_subject_tokens([
                ("subject:peer", peer_secret.as_str()),
                ("subject:operator", replacement_secret.as_str()),
            ]),
            slots: Default::default(),
        };
        assert_eq!(fresh.login(&first_secret, now), Err("unauthorized"));
        assert_eq!(fresh.subject_index(&target_token, now), None);
        assert_eq!(fresh.subject_index(&peer_token, now), None);
        let fresh_token = fresh.login(&replacement_secret, now).unwrap();
        let fresh_target = fresh.credentials.index_for_id("subject:operator").unwrap();
        assert_eq!(fresh.subject_index(&fresh_token, now), Some(fresh_target));
        assert!(fresh.slots[fresh_target].active.is_none());
        let fresh_peer = fresh.login(&peer_secret, now).unwrap();
        assert_eq!(fresh.subject_index(&fresh_peer, now), Some(0));
        assert_eq!(
            sessions.lock().unwrap().login(&replacement_secret, now),
            Err("unauthorized")
        );
    }
}

#[test]
fn trusted_session_revocation_during_evaluation_rejects_commit_and_fresh_login_recovers() {
    use crate::test_support::package;
    use serde_json::json;

    let mut sessions = Sessions {
        credentials: from_tokens([&"1".repeat(64), &"2".repeat(64)]),
        slots: Default::default(),
    };
    let subject_ids = sessions.credentials.subject_ids();
    let now = Instant::now();
    let tokens = [
        sessions.login(&"1".repeat(64), now).unwrap(),
        sessions.login(&"2".repeat(64), now).unwrap(),
    ];
    let closes = [
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    ];
    for (index, close) in closes.iter().enumerate() {
        sessions.slots[index].active = Some((index as u64 + 1, Arc::clone(close)));
    }
    let sessions = Arc::new(Mutex::new(sessions));
    let control = SessionControl::new(Arc::clone(&sessions));
    let counts = Arc::new(Mutex::new(Vec::new()));
    let candidates = Arc::clone(&counts);
    let mut engine = crate::test_support::engine(
        package(r#"{"formatVersion":1,"id":"dev.test.application","version":"0.1.1","publisher":"dev.test","apiVersion":1,"target":"server","entry":"plugin.js","permissions":[{"capability":"host.app.handle","scope":"self","purpose":"synthetic application","required":true}]}"#, "controlled application"),
        None,
        Duration::from_secs(900),
        Arc::new(move |_, raw, _, _| {
            let input = ekdys_core::parse_json(raw).unwrap();
            let count = if input["event"].is_null() { 0 } else { input["state"]["count"].as_u64().unwrap() + 1 };
            candidates.lock().unwrap().push(count);
            let output = json!({"eventVersion":1,"state":{"count":count},"view":{
                "inputBinding":"declaration","text":count.to_string(),"input":{"id":"append","label":"Append","maxBytes":64},"items":[]
            },"events":[]}).to_string();
            if input["event"]["value"] == "revoke" {
                control.revoke("subject:1").unwrap();
            }
            Ok(output)
        }),
        subject_ids,
    ).unwrap();
    let input = |id, revision, input_revision, value| {
        json!({"version":1,"kind":"input","id":id,"revision":revision,"inputRevision":input_revision,"action":"append","value":value}).to_string()
    };
    let expires = now + SESSION_TTL;
    let first = input(1, engine.revision(), engine.input_revision(), "first");
    assert_eq!(
        event_revision(
            engine
                .dispatch_connected(
                    "subject:1",
                    &first,
                    &RequestControl::new(
                        &closes[0],
                        expires,
                        &AtomicBool::new(false),
                        Instant::now() + Duration::from_secs(1),
                    ),
                )
                .unwrap()
        ),
        2
    );
    let before = engine.view().unwrap().clone();
    let revision = engine.revision();
    let input_revision = engine.input_revision();
    let revoked = input(2, revision, input_revision, "revoke");
    assert_eq!(
        engine
            .dispatch_connected(
                "subject:1",
                &revoked,
                &RequestControl::new(
                    &closes[0],
                    expires,
                    &AtomicBool::new(false),
                    Instant::now() + Duration::from_secs(1),
                ),
            )
            .err(),
        Some("session_closed")
    );
    assert_eq!(engine.view().unwrap(), &before);
    assert_eq!(
        (engine.revision(), engine.input_revision()),
        (revision, input_revision)
    );
    assert_eq!(engine.request_floor("subject:1"), Ok(2));
    assert_eq!(engine.request_floor("subject:2"), Ok(0));
    assert!(closes[0].load(Ordering::Acquire));
    assert!(!closes[1].load(Ordering::Acquire));
    {
        let sessions = sessions.lock().unwrap();
        assert_eq!(sessions.subject_index(&tokens[0], now), None);
        assert_eq!(sessions.subject_index(&tokens[1], now), Some(1));
        assert_eq!(sessions.slots[0].active.as_ref().unwrap().0, 1);
    }
    let closed = input(3, revision, input_revision, "closed connection");
    assert_eq!(
        engine
            .dispatch_connected(
                "subject:1",
                &closed,
                &RequestControl::new(
                    &closes[0],
                    expires,
                    &AtomicBool::new(false),
                    Instant::now() + Duration::from_secs(1),
                ),
            )
            .err(),
        Some("session_closed")
    );
    assert_eq!(engine.request_floor("subject:1"), Ok(2));
    let peer = input(1, revision, input_revision, "peer continues");
    assert_eq!(
        event_revision(
            engine
                .dispatch_connected(
                    "subject:2",
                    &peer,
                    &RequestControl::new(
                        &closes[1],
                        expires,
                        &AtomicBool::new(false),
                        Instant::now() + Duration::from_secs(1),
                    ),
                )
                .unwrap()
        ),
        3
    );
    assert_eq!(engine.view().unwrap()["text"], "2");
    let fresh_close = Arc::new(AtomicBool::new(false));
    {
        let mut sessions = sessions.lock().unwrap();
        let token = sessions.login(&"1".repeat(64), now).unwrap();
        assert_eq!(sessions.subject_index(&token, now), Some(0));
        assert_eq!(sessions.subject_index(&tokens[0], now), None);
        assert_eq!(sessions.slots[0].active.as_ref().unwrap().0, 1);
        // Model only the original I/O owner's release, then a new registration.
        sessions.slots[0].active.take();
        sessions.slots[0].active = Some((3, Arc::clone(&fresh_close)));
    }
    let repeated = input(
        2,
        engine.revision(),
        engine.input_revision(),
        "spent request",
    );
    assert_eq!(
        engine
            .dispatch_connected(
                "subject:1",
                &repeated,
                &RequestControl::new(
                    &fresh_close,
                    expires,
                    &AtomicBool::new(false),
                    Instant::now() + Duration::from_secs(1),
                ),
            )
            .err(),
        Some("request_repeated")
    );
    let recovered = input(
        3,
        engine.revision(),
        engine.input_revision(),
        "fresh request",
    );
    assert_eq!(
        event_revision(
            engine
                .dispatch_connected(
                    "subject:1",
                    &recovered,
                    &RequestControl::new(
                        &fresh_close,
                        expires,
                        &AtomicBool::new(false),
                        Instant::now() + Duration::from_secs(1),
                    ),
                )
                .unwrap()
        ),
        4
    );
    assert_eq!(engine.view().unwrap()["text"], "3");
    assert_eq!(*counts.lock().unwrap(), [0, 1, 2, 2, 3]);
    assert_eq!(engine.request_floor("subject:1"), Ok(3));
    assert_eq!(engine.request_floor("subject:2"), Ok(1));
    assert_eq!(engine.metrics().accepted, 3);
    assert_eq!(engine.metrics().rejected, 3);
    assert!(!fresh_close.load(Ordering::Acquire));
    assert!(!closes[1].load(Ordering::Acquire));
    assert_eq!(engine.shutdown_extension(), Ok(()));
}

#[test]
fn fixed_rates_do_not_queue_bursts() {
    let mut rate_limit = RateLimit::new(2);
    let now = rate_limit.start;
    assert!(rate_limit.allow(now));
    assert!(rate_limit.allow(now));
    assert!(!rate_limit.allow(now));
    assert!(!rate_limit.allow(now + Duration::from_secs(1) - Duration::from_nanos(1)));
    assert!(rate_limit.allow(now + Duration::from_secs(1)));
    assert!(rate_limit.allow(now + Duration::from_secs(1)));
    assert!(!rate_limit.allow(now + Duration::from_secs(1)));
    assert!(rate_limit.allow(now + Duration::from_secs(3)));
    assert!(rate_limit.allow(now + Duration::from_secs(3)));
    assert!(!rate_limit.allow(now + Duration::from_secs(3)));
}
