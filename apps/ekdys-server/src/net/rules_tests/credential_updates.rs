use super::*;

#[test]
fn three_live_sessions_keep_their_slots_across_reordering_and_targeted_revocation() {
    let secrets = ["1".repeat(64), "2".repeat(64), "3".repeat(64)];
    let initial = [
        ("subject:alice", secrets[0].as_str()),
        ("subject:bob", secrets[1].as_str()),
        ("subject:carol", secrets[2].as_str()),
    ];
    let now = Instant::now();
    let mut state = Sessions::new(from_subject_tokens(initial));
    assert_eq!(state.slots.len(), initial.len());
    let sessions_by_slot = initial.map(|(_, secret)| state.login(secret, now).unwrap());
    let closes = initial.map(|_| Arc::new(AtomicBool::new(false)));
    let bindings = std::array::from_fn::<_, 3, _>(|index| {
        let binding = state
            .bind_connection(
                &sessions_by_slot[index],
                index as u64 + 1,
                &closes[index],
                now,
            )
            .unwrap();
        assert_eq!(usize::from(binding.subject()), index + 1);
        binding
    });
    let sessions = Arc::new(Mutex::new(state));
    let control = SessionControl::new(Arc::clone(&sessions));
    let assert_active = |revoked: Option<usize>| {
        let state = sessions.lock().unwrap();
        assert_eq!(state.credentials.subject_ids(), initial.map(|(id, _)| id));
        for (index, binding) in bindings.iter().enumerate() {
            let active = Some(index) != revoked;
            assert_eq!(state.is_current(binding, now), active);
            assert_eq!(closes[index].load(Ordering::Acquire), !active);
            assert_eq!(
                state.subject_index(&sessions_by_slot[index], now),
                active.then_some(index)
            );
        }
    };

    let extra = "4".repeat(64);
    for mut candidate in [
        from_subject_tokens([initial[0], initial[1]]),
        from_subject_tokens([initial[0], initial[1], initial[2], ("subject:dave", &extra)]),
    ] {
        candidate.revoke(0);
        assert_eq!(
            control.apply_credentials(candidate),
            Err("credential_subjects_changed")
        );
        assert_active(None);
    }

    let reordered = [initial[2], initial[0], initial[1]];
    control
        .apply_credentials(from_subject_tokens(reordered))
        .unwrap();
    assert_active(None);
    let mut restricted = from_subject_tokens(reordered);
    restricted.revoke(0);
    control.apply_credentials(restricted).unwrap();
    assert_active(Some(2));
    assert_eq!(
        control.apply_credentials(from_subject_tokens(initial)),
        Err("credential_update_not_restrictive")
    );
    assert_eq!(
        sessions.lock().unwrap().login(&secrets[2], now),
        Err("unauthorized")
    );
    assert_active(Some(2));
}

#[test]
fn whole_policy_restriction_preserves_slots_and_peer_before_all_revoked_and_poisoned_states() {
    let secrets = ["1".repeat(64), "2".repeat(64)];
    let initial = [
        ("subject:operator", secrets[0].as_str()),
        ("subject:peer", secrets[1].as_str()),
    ];
    for subjects in [initial, [initial[1], initial[0]]] {
        let credentials = from_subject_tokens(subjects);
        let ids = credentials.subject_ids();
        let target = credentials.index_for_id("subject:operator").unwrap();
        let peer = credentials.index_for_id("subject:peer").unwrap();
        let now = Instant::now();
        let mut state = Sessions::new(credentials);
        let target_session = state.login(&secrets[0], now).unwrap();
        let peer_session = state.login(&secrets[1], now).unwrap();
        let closes = [
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        ];
        for (index, close) in closes.iter().enumerate() {
            // Pure session ownership observation; no connection or Lease exists.
            state.slots[index].active = Some((index as u64 + 10, Arc::clone(close)));
        }
        let peer_expiry = state.slots[peer].session.as_ref().unwrap().expires;
        let sessions = Arc::new(Mutex::new(state));
        let control = SessionControl::new(Arc::clone(&sessions));
        let assert_peer = |state: &Sessions| {
            assert_eq!(state.credentials.subject_ids(), ids);
            assert_eq!(state.subject_index(&peer_session, now), Some(peer));
            assert_eq!(state.credentials.subject_index(&secrets[1]), Some(peer));
            assert_eq!(
                state.slots[peer].session.as_ref().unwrap().expires,
                peer_expiry
            );
            let (connection, close) = state.slots[peer].active.as_ref().unwrap();
            assert_eq!(*connection, peer as u64 + 10);
            assert!(Arc::ptr_eq(close, &closes[peer]));
            assert!(!close.load(Ordering::Acquire));
        };

        // A proposed target revocation must not take effect if its peer changes.
        let new_secret = "3".repeat(64);
        for (peer_id, peer_secret, error) in [
            (
                "subject:peer",
                new_secret.as_str(),
                "credential_update_not_restrictive",
            ),
            (
                "subject:other",
                secrets[1].as_str(),
                "credential_subjects_changed",
            ),
        ] {
            let mut candidate = from_subject_tokens([initial[0], (peer_id, peer_secret)]);
            candidate.revoke(0);
            assert_eq!(control.apply_credentials(candidate), Err(error));
            let state = sessions.lock().unwrap();
            assert_eq!(state.subject_index(&target_session, now), Some(target));
            assert_eq!(state.credentials.subject_index(&secrets[0]), Some(target));
            assert!(!closes[target].load(Ordering::Acquire));
            assert_peer(&state);
        }

        // Reordering an unchanged snapshot never replaces stable slots/sessions.
        assert_eq!(
            control.apply_credentials(from_subject_tokens([initial[1], initial[0]])),
            Ok(())
        );
        {
            let state = sessions.lock().unwrap();
            assert_eq!(state.subject_index(&target_session, now), Some(target));
            assert!(!closes[target].load(Ordering::Acquire));
            assert_peer(&state);
        }
        let restricted = || {
            let mut candidate = from_subject_tokens([initial[1], initial[0]]);
            candidate.revoke(1);
            candidate
        };
        for _ in 0..2 {
            assert_eq!(control.apply_credentials(restricted()), Ok(()));
            let mut state = sessions.lock().unwrap();
            assert_eq!(state.credentials.subject_ids(), ids);
            assert_eq!(state.subject_index(&target_session, now), None);
            assert!(state.slots[target].session.is_none());
            assert_eq!(
                state.slots[target].active.as_ref().unwrap().0,
                target as u64 + 10
            );
            assert!(closes[target].load(Ordering::Acquire));
            assert_eq!(state.login(&secrets[0], now), Err("unauthorized"));
            assert_peer(&state);
        }
        assert_eq!(
            control.apply_credentials(from_subject_tokens(initial)),
            Err("credential_update_not_restrictive")
        );
        assert_peer(&sessions.lock().unwrap());

        // The original command and signed updates share the same revoked state.
        assert_eq!(control.revoke_credential("subject:peer"), Ok(()));
        assert_eq!(
            control.apply_credentials(restricted()),
            Err("credential_update_not_restrictive")
        );
        let all_revoked = || {
            let mut candidate = restricted();
            candidate.revoke(0);
            candidate
        };
        assert_eq!(control.apply_credentials(all_revoked()), Ok(()));
        assert_eq!(control.apply_credentials(all_revoked()), Ok(()));
        {
            let mut state = sessions.lock().unwrap();
            assert_eq!(state.credentials.subject_ids(), ids);
            for secret in &secrets {
                assert_eq!(state.login(secret, now), Err("unauthorized"));
            }
            for (index, close) in closes.iter().enumerate() {
                assert!(close.load(Ordering::Acquire));
                assert!(state.slots[index].session.is_none());
                assert_eq!(
                    state.slots[index].active.as_ref().unwrap().0,
                    index as u64 + 10
                );
            }
        }
        let poisoned = Arc::clone(&sessions);
        assert!(
            std::thread::spawn(move || {
                let _guard = poisoned.lock().unwrap();
                panic!("synthetic policy lock failure");
            })
            .join()
            .is_err()
        );
        assert_eq!(
            control.apply_credentials(all_revoked()),
            Err("session_lock_failed")
        );
        assert_eq!(
            control.apply_credentials(from_subject_tokens(initial)),
            Err("session_lock_failed")
        );
        // Recovery requires a fresh owner; the old poisoned table stays unusable.
        let mut fresh = Sessions::new(all_revoked());
        assert_eq!(
            fresh.credentials.subject_ids(),
            ["subject:peer", "subject:operator"]
        );
        assert_eq!(fresh.login(&secrets[0], now), Err("unauthorized"));
        assert_eq!(fresh.subject_index(&peer_session, now), None);
    }
}

#[test]
fn applying_policy_during_evaluation_rejects_candidate_and_peer_continues() {
    use crate::test_support::package;
    use serde_json::json;

    let mut state = Sessions::new(from_tokens([&"1".repeat(64), &"2".repeat(64)]));
    let subject_ids = state.credentials.subject_ids();
    let now = Instant::now();
    let tokens = [
        state.login(&"1".repeat(64), now).unwrap(),
        state.login(&"2".repeat(64), now).unwrap(),
    ];
    let closes = [
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    ];
    for (index, close) in closes.iter().enumerate() {
        state.slots[index].active = Some((index as u64 + 1, Arc::clone(close)));
    }
    let sessions = Arc::new(Mutex::new(state));
    let control = SessionControl::new(Arc::clone(&sessions));
    let mut engine = crate::test_support::engine(
        package(r#"{"formatVersion":1,"name":"dev.test.application","version":"0.1.1","apiVersion":1,"target":"server","main":"plugin.js","permissions":[{"capability":"host.app.handle","scope":"self","purpose":"synthetic application","required":true}]}"#, "controlled application"),
        None,
        Duration::from_secs(900),
        Arc::new(move |_, raw, _, _| {
            let input = ekdys_core::parse_json(raw).unwrap();
            let count = if input["event"].is_null() { 0 } else { input["state"]["count"].as_u64().unwrap() + 1 };
            let output = json!({"eventVersion":1,"state":{"count":count},"view":{
                "inputBinding":"declaration","text":count.to_string(),"input":{"id":"append","label":"Append","maxBytes":64},"items":[]
            },"events":[]}).to_string();
            if input["event"]["value"] == "withdraw" {
                let mut candidate = from_tokens([&"1".repeat(64), &"2".repeat(64)]);
                candidate.revoke(0);
                control.apply_credentials(candidate).unwrap();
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
        .unwrap();
    let before = engine.view().unwrap().clone();
    let revision = engine.revision();
    let input_revision = engine.input_revision();
    let withdrawn = input(2, revision, input_revision, "withdraw");
    assert_eq!(
        engine
            .dispatch_connected(
                "subject:1",
                &withdrawn,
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
    {
        let mut state = sessions.lock().unwrap();
        assert_eq!(state.subject_index(&tokens[0], now), None);
        assert_eq!(state.login(&"1".repeat(64), now), Err("unauthorized"));
        assert_eq!(state.subject_index(&tokens[1], now), Some(1));
        assert_eq!(state.slots[0].active.as_ref().unwrap().0, 1);
    }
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
        revision + 1
    );
    assert_eq!(engine.view().unwrap()["text"], "2");
    assert_eq!(engine.request_floor("subject:2"), Ok(1));
    assert_eq!(engine.metrics().accepted, 2);
    assert_eq!(engine.metrics().rejected, 1);
    assert!(closes[0].load(Ordering::Acquire));
    assert!(!closes[1].load(Ordering::Acquire));
    assert_eq!(engine.shutdown_extension(), Ok(()));
}
