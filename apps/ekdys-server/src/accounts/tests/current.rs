use super::*;
use crate::{
    current::Authority,
    test_support::{
        current::{serve_with, serve_with_fault},
        peer_pki::Pki,
    },
};
use std::time::Instant;

#[test]
fn administrator_current_follows_rotation_and_rejects_old_copies_before_login() {
    let directory = Directory::new();
    let state = Directory::new();
    let original = initialized(&directory);
    let before = fs::read(directory.path()).unwrap();
    let password = original["password"].as_str().unwrap();
    let owner = plan(original["recordHash"].as_str())
        .open(&directory.path(), key(), &|| Ok(()))
        .unwrap();
    let selected = owner.current_selection();
    let mut authority = Authority::initialize(
        &state.path(),
        selected,
        Zeroizing::new([71; 32]),
        &|| Ok(()),
    )
    .unwrap();
    let pki = Pki::new();
    let mut next = Zeroizing::new(Vec::new());
    serve_with(&mut authority, &pki, |client| {
        let mut session = owner
            .bind_current_authority(client, &|| Ok(()))
            .unwrap()
            .login(password, Instant::now(), &|| Ok(()))
            .unwrap();
        assert!(session.has_current_authority());
        session.whoami(std::io::sink(), &|| Ok(())).unwrap();
        session.reauthenticate(password, &|| Ok(())).unwrap();
        let change = session
            .prepare_rotation(password, &|| Ok(()))
            .unwrap()
            .deliver(&mut *next)
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&next).unwrap();
        change
            .commit(&acknowledge(&value), None, &|| Ok(()))
            .unwrap();
    });
    assert_eq!(
        authority.state().unwrap().selection.revision,
        selected.revision + 1
    );
    let latest = fs::read(directory.path()).unwrap();
    fs::write(directory.path(), before).unwrap();
    serve_with(&mut authority, &pki, |client| {
        let old = plan(original["recordHash"].as_str())
            .open(&directory.path(), key(), &|| Ok(()))
            .unwrap();
        assert_eq!(
            old.bind_current_authority(client, &|| Ok(())).err(),
            Some("current_rejected")
        );
    });
    fs::write(directory.path(), latest).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&next).unwrap();
    let owner = plan(value["recordHash"].as_str())
        .open(&directory.path(), key(), &|| Ok(()))
        .unwrap();
    let selected = owner.current_selection();
    authority
        .activate(authority.state().unwrap().generation, selected, &|| Ok(()))
        .unwrap();
    serve_with(&mut authority, &pki, |client| {
        let mut session = owner
            .bind_current_authority(client, &|| Ok(()))
            .unwrap()
            .login(value["password"].as_str().unwrap(), Instant::now(), &|| {
                Ok(())
            })
            .unwrap();
        session.whoami(std::io::sink(), &|| Ok(())).unwrap();
        session.logout();
    });
    authority.close().unwrap();
}

#[test]
fn administrator_lost_completion_preserves_changed_record_and_unknown() {
    let directory = Directory::new();
    let state = Directory::new();
    let original = initialized(&directory);
    let before = fs::read(directory.path()).unwrap();
    let password = original["password"].as_str().unwrap();
    let owner = plan(original["recordHash"].as_str())
        .open(&directory.path(), key(), &|| Ok(()))
        .unwrap();
    let selected = owner.current_selection();
    let mut authority = Authority::initialize(
        &state.path(),
        selected,
        Zeroizing::new([72; 32]),
        &|| Ok(()),
    )
    .unwrap();
    serve_with_fault(&mut authority, &Pki::new(), true, |client| {
        let session = owner
            .bind_current_authority(client, &|| Ok(()))
            .unwrap()
            .login(password, Instant::now(), &|| Ok(()))
            .unwrap();
        let mut output = Zeroizing::new(Vec::new());
        let change = session
            .prepare_rotation(password, &|| Ok(()))
            .unwrap()
            .deliver(&mut *output)
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(
            change.commit(&acknowledge(&value), None, &|| Ok(())).err(),
            Some("account_delivery_unknown")
        );
    });
    assert_ne!(fs::read(directory.path()).unwrap(), before);
    assert_eq!(
        authority.state().unwrap().selection.revision,
        selected.revision + 1
    );
    authority.close().unwrap();
}

#[test]
fn administrator_current_recovery_requires_independent_signature_and_advances_once() {
    for approved in [false, true] {
        let directory = Directory::new();
        let state = Directory::new();
        let original = initialized(&directory);
        let before = fs::read(directory.path()).unwrap();
        let owner = plan(original["recordHash"].as_str())
            .open(&directory.path(), key(), &|| Ok(()))
            .unwrap();
        let selected = owner.current_selection();
        let mut authority = Authority::initialize(
            &state.path(),
            selected,
            Zeroizing::new([73; 32]),
            &|| Ok(()),
        )
        .unwrap();
        serve_with(&mut authority, &Pki::new(), |client| {
            let owner = owner.bind_current_authority(client, &|| Ok(())).unwrap();
            let mut output = Zeroizing::new(Vec::new());
            let proposal = owner
                .prepare_recovery(&|| Ok(()))
                .unwrap()
                .deliver(&mut *output)
                .unwrap();
            let candidate: serde_json::Value = serde_json::from_slice(&output).unwrap();
            let signature = if approved {
                recovery_signature(&candidate)
            } else {
                [0; 64]
            };
            let result = proposal.commit(&acknowledge(&candidate), Some(&signature), &|| Ok(()));
            if approved {
                result.unwrap();
                assert_eq!(
                    plan(candidate["recordHash"].as_str())
                        .verify(
                            &directory.path(),
                            key(),
                            original["password"].as_str().unwrap(),
                            &|| Ok(())
                        )
                        .err(),
                    Some("account_unauthorized")
                );
            } else {
                assert_eq!(result.err(), Some("account_recovery_unauthorized"));
                assert_eq!(fs::read(directory.path()).unwrap(), before);
            }
        });
        assert_eq!(
            authority.state().unwrap().selection.revision,
            selected.revision + u64::from(approved)
        );
        assert!(authority.state().unwrap().pending.is_none());
        authority.close().unwrap();
    }
}
