use super::*;
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    sync::atomic::{AtomicU64, Ordering},
};
struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "ekdys-current-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
    fn path(&self) -> PathBuf {
        self.0.join("state.enc")
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn selection() -> Selection {
    Selection {
        deployment: [1; 32],
        instance: [2; 32],
        revision: 0,
        hash: [3; 32],
    }
}
fn key() -> Zeroizing<[u8; 32]> {
    Zeroizing::new([4; 32])
}
fn request(
    owner: &mut Authority,
    selected: Selection,
    op: Operation,
    candidate: Option<Selection>,
) -> Result<(), &'static str> {
    let request = Request::new(selected, op, candidate)?;
    let response = owner.respond(request.bytes(), &|| Ok(()))?;
    request.verify(&response)
}
#[test]
fn encrypted_current_publication_reopen_revocation_and_fresh_activation() {
    let dir = Directory::new();
    let old = selection();
    let new = old.candidate(1, [5; 32]).unwrap();
    let mut owner = Authority::initialize(&dir.path(), old, key(), &|| Ok(())).unwrap();
    let initial = owner.record_hash().unwrap();
    assert_eq!(
        fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(fs::read(dir.path()).unwrap().len(), CIPHERTEXT_BYTES);
    assert_eq!(
        Authority::open(
            &dir.path(),
            old.deployment,
            parse_hex(&initial).unwrap(),
            key(),
            &|| Ok(())
        )
        .err(),
        Some("current_busy")
    );
    request(&mut owner, old, Operation::Check, None).unwrap();
    request(&mut owner, old, Operation::Prepare, Some(new)).unwrap();
    assert_eq!(
        request(&mut owner, old, Operation::Check, None),
        Err("current_rejected")
    );
    assert_eq!(
        request(&mut owner, old, Operation::Prepare, Some(new)),
        Err("current_rejected")
    );
    let pending_hash = owner.record_hash().unwrap();
    owner.close().unwrap();
    assert_eq!(
        Authority::open(
            &dir.path(),
            old.deployment,
            parse_hex(&initial).unwrap(),
            key(),
            &|| Ok(())
        )
        .err(),
        Some("current_hash_mismatch")
    );
    let mut owner = Authority::open(
        &dir.path(),
        old.deployment,
        parse_hex(&pending_hash).unwrap(),
        key(),
        &|| Ok(()),
    )
    .unwrap();
    request(&mut owner, old, Operation::CheckPrepared, Some(new)).unwrap();
    request(&mut owner, old, Operation::Complete, Some(new)).unwrap();
    assert_eq!(
        request(&mut owner, old, Operation::Complete, Some(new)),
        Err("current_rejected")
    );
    assert_eq!(
        request(&mut owner, old, Operation::Check, None),
        Err("current_rejected")
    );
    request(&mut owner, new, Operation::Check, None).unwrap();
    owner.revoke(1, &|| Ok(())).unwrap();
    assert_eq!(
        request(&mut owner, new, Operation::Check, None),
        Err("current_rejected")
    );
    assert_eq!(
        owner.activate(2, new, &|| Ok(())),
        Err("current_selection_rejected")
    );
    let fresh = Selection {
        instance: [6; 32],
        ..new
    };
    owner.activate(2, fresh, &|| Ok(())).unwrap();
    assert_eq!(
        request(&mut owner, new, Operation::Check, None),
        Err("current_rejected")
    );
    request(&mut owner, fresh, Operation::Check, None).unwrap();
    owner.close().unwrap();
}
#[test]
fn unresolved_candidate_needs_explicit_recovery_and_never_allows_old_instance() {
    let dir = Directory::new();
    let old = selection();
    let candidate = old.candidate(1, [7; 32]).unwrap();
    let mut owner = Authority::initialize(&dir.path(), old, key(), &|| Ok(())).unwrap();
    request(&mut owner, old, Operation::Prepare, Some(candidate)).unwrap();
    owner.revoke(1, &|| Ok(())).unwrap();
    assert_eq!(
        request(&mut owner, old, Operation::CheckPrepared, Some(candidate)),
        Err("current_rejected")
    );
    assert_eq!(
        owner.activate(
            2,
            Selection {
                instance: [8; 32],
                hash: [9; 32],
                ..candidate
            },
            &|| Ok(())
        ),
        Err("current_selection_rejected")
    );
    let fresh = Selection {
        instance: [8; 32],
        ..candidate
    };
    owner.activate(2, fresh, &|| Ok(())).unwrap();
    assert_eq!(
        request(&mut owner, old, Operation::CheckPrepared, Some(candidate)),
        Err("current_rejected")
    );
    request(&mut owner, fresh, Operation::Check, None).unwrap();
    owner.close().unwrap();
}
#[test]
fn malformed_stale_response_and_changed_file_cannot_grant_current() {
    let dir = Directory::new();
    let selected = selection();
    let mut owner = Authority::initialize(&dir.path(), selected, key(), &|| Ok(())).unwrap();
    let first = Request::new(selected, Operation::Check, None).unwrap();
    let response = owner.respond(first.bytes(), &|| Ok(())).unwrap();
    let second = Request::new(selected, Operation::Check, None).unwrap();
    assert_eq!(second.verify(&response), Err("current_protocol"));
    for n in 0..first.bytes().len() {
        assert!(Request::parse(&first.bytes()[..n]).is_err());
    }
    let mut trailing = first.bytes().to_vec();
    trailing.push(0);
    assert!(Request::parse(&trailing).is_err());
    let before = fs::read(dir.path()).unwrap();
    assert_eq!(
        owner.respond(first.bytes(), &|| Err("cancelled")).err(),
        Some("cancelled")
    );
    assert_eq!(fs::read(dir.path()).unwrap(), before);
    let expected = hash(std::str::from_utf8(&before).unwrap());
    assert_eq!(
        owner.respond(first.bytes(), &|| Ok(())).err(),
        Some("current_retired")
    );
    owner.close().unwrap();
    let mut owner = Authority::open(
        &dir.path(),
        selected.deployment,
        expected,
        key(),
        &|| Ok(()),
    )
    .unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        owner.respond(first.bytes(), &|| Ok(())).err(),
        Some("current_permissions")
    );
    owner.close().unwrap();
}
#[test]
fn exhausted_generation_and_wrong_keys_preserve_ciphertext() {
    let dir = Directory::new();
    let selected = selection();
    let mut owner = Authority::initialize(&dir.path(), selected, key(), &|| Ok(())).unwrap();
    owner
        .publish(
            State {
                generation: u64::MAX,
                ..owner.state().unwrap()
            },
            &|| Ok(()),
        )
        .unwrap();
    let before = fs::read(dir.path()).unwrap();
    let hash = owner.record_hash().unwrap();
    assert_eq!(owner.revoke(u64::MAX, &|| Ok(())), Err("current_exhausted"));
    owner.close().unwrap();
    assert_eq!(
        Authority::open(
            &dir.path(),
            selected.deployment,
            parse_hex(&hash).unwrap(),
            Zeroizing::new([9; 32]),
            &|| Ok(())
        )
        .err(),
        Some("current_authentication_failed")
    );
    assert_eq!(fs::read(dir.path()).unwrap(), before);
}

#[test]
fn real_tls_binds_nonce_pin_purpose_and_persistent_current_state() {
    use crate::test_support::peer_pki::Pki;
    use ekdys_peer::{
        Listener,
        current::{Client, SCOPE},
    };
    use std::{
        net::{Ipv4Addr, SocketAddrV4},
        time::Instant,
    };
    let pki = Pki::new();
    let dir = Directory::new();
    let selected = selection();
    let mut owner = Authority::initialize(&dir.path(), selected, key(), &|| Ok(())).unwrap();
    let control = Control::new(Instant::now(), &|| false);
    let listener = Listener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0), &control).unwrap();
    let address = listener.local_addr().unwrap();
    let client = Client::new(
        &pki.pair(0, 1, SCOPE),
        address,
        "peer.ekdys.test",
        &pki.pin(1),
    )
    .unwrap();
    let pair = pki.pair(1, 0, SCOPE);
    std::thread::scope(|scope| {
        let server = scope.spawn(move || {
            let service_control = Control::new(Instant::now(), &|| false);
            let mut service = Service::new(listener, pair, &service_control);
            for _ in 0..5 {
                owner
                    .serve(&mut service, &Control::new(Instant::now(), &|| false))
                    .unwrap();
            }
            assert_eq!(service.stats().rejected, 1);
            assert_eq!(service.stats().dispatched, 5);
            service.close().unwrap();
            assert_eq!(service.stats().pending, 0);
            owner.close().unwrap();
        });
        // An unauthenticated connection must not end service or dispatch state work.
        use std::io::Write;
        let mut rejected = std::net::TcpStream::connect(address).unwrap();
        rejected.write_all(b"not a TLS request").unwrap();
        drop(rejected);
        client
            .execute(selected, Operation::Check, None, &control)
            .unwrap();
        let next = selected.candidate(1, [8; 32]).unwrap();
        client
            .execute(selected, Operation::Prepare, Some(next), &control)
            .unwrap();
        assert_eq!(
            client.execute(selected, Operation::Check, None, &control),
            Err("current_rejected")
        );
        client
            .execute(selected, Operation::Complete, Some(next), &control)
            .unwrap();
        client
            .execute(next, Operation::Check, None, &control)
            .unwrap();
        server.join().unwrap();
    });
}
