use super::*;
use crate::test_support::peer_pki as pki;
use ring::signature::{Ed25519KeyPair, KeyPair};
mod runtime;

#[test]
fn actual_tls_status_consumes_the_same_directory_and_revocation_then_recovery() {
    use ekdys_peer::{
        Control, Listener,
        account::{AuthorityClient, DeviceSelection, SCOPE},
    };
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (alice, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "authority@example.test",
        &control,
    );
    let mut session = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    let device = signer(39);
    let generation = enroll(&mut owner, &mut session, &device, &control);
    let instance = owner.authority_instance().unwrap();
    let pki = pki::Pki::new();
    let stopped = || false;
    let network = Control::new(Instant::now(), &stopped);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
    let address = listener.local_addr().unwrap();
    let make_client = |instance: &str, generation: u64| {
        AuthorityClient::new(
            &pki.pair(0, 1, SCOPE),
            address,
            "peer.ekdys.test",
            &pki.pin(1),
            DeviceSelection::new(
                instance,
                DEPLOYMENT,
                &alice,
                &generation.to_string(),
                &public(&device),
            )
            .unwrap(),
        )
        .unwrap()
    };
    let old = make_client(&instance, generation);
    let query = |owner: &mut UserDirectory, client: &AuthorityClient| {
        std::thread::scope(|threads| {
            let serving = threads.spawn(|| {
                let stopped = || false;
                let network = Control::new(Instant::now(), &stopped);
                owner.serve_device_status(&listener, pki.pair(1, 0, SCOPE), &network, &control)
            });
            let result = client.check(&network);
            serving.join().unwrap().unwrap();
            result
        })
    };
    assert_eq!(query(&mut owner, &old), Ok(()));
    let prepared = owner
        .prepare_device_revocation(&mut session, generation, &control)
        .unwrap();
    let hash = prepared.candidate().record_hash().to_string();
    prepared.commit(&hash).unwrap();
    assert_eq!(query(&mut owner, &old), Err("peer_account_revoked"));
    let next = enroll(&mut owner, &mut session, &device, &control);
    assert!(next > generation);
    assert_eq!(query(&mut owner, &old), Err("peer_account_revoked"));
    assert_eq!(query(&mut owner, &make_client(&instance, next)), Ok(()));
    assert_eq!(
        query(&mut owner, &make_client(OTHER, next)),
        Err("peer_account_revoked")
    );
    let hash = owner.selection().unwrap().record_hash().to_string();
    drop(owner);
    let mut owner = directory.open(&hash, &control);
    assert_ne!(owner.authority_instance().unwrap(), instance);
    assert_eq!(
        query(&mut owner, &make_client(&instance, next)),
        Err("peer_account_revoked")
    );
    let restored = owner.authority_instance().unwrap();
    assert_eq!(query(&mut owner, &make_client(&restored, next)), Ok(()));
}

#[test]
fn ordinary_status_listener_rejects_other_accounts_and_requires_a_fresh_session_after_failure() {
    use ekdys_peer::{
        Control, Listener,
        account::{AuthorityClient, DeviceSelection, SCOPE},
    };
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (alice, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "scoped-authority@example.test",
        &control,
    );
    let mut session = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    let device = signer(40);
    let generation = enroll(&mut owner, &mut session, &device, &control);
    let instance = owner.authority_instance().unwrap();
    let pki = pki::Pki::new();
    let stopped = || false;
    let network = Control::new(Instant::now(), &stopped);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
    let make_client = |user: &str| {
        AuthorityClient::new(
            &pki.pair(0, 1, SCOPE),
            listener.local_addr().unwrap(),
            "peer.ekdys.test",
            &pki.pin(1),
            DeviceSelection::new(
                &instance,
                DEPLOYMENT,
                user,
                &generation.to_string(),
                &public(&device),
            )
            .unwrap(),
        )
        .unwrap()
    };
    let query = |owner: &mut UserDirectory, session: &mut UserSession, client: &AuthorityClient| {
        std::thread::scope(|threads| {
            let serving = threads.spawn(|| {
                let stopped = || false;
                let network = Control::new(Instant::now(), &stopped);
                owner.serve_user_device_status(
                    session,
                    &listener,
                    pki.pair(1, 0, SCOPE),
                    &network,
                    &control,
                )
            });
            let result = client.check(&network);
            (result, serving.join().unwrap())
        })
    };
    assert_eq!(
        query(&mut owner, &mut session, &make_client(&alice)),
        (Ok(()), Ok(()))
    );
    assert_eq!(
        query(
            &mut owner,
            &mut session,
            &make_client(&format!("user:{}", "11".repeat(16)))
        ),
        (
            Err("peer_account_unavailable"),
            Err("peer_exchange_unknown")
        )
    );
    assert_eq!(
        owner.with_session(&mut session, &control, |_, current| current()),
        Err("account_session_closed")
    );
    let mut fresh = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    assert_eq!(
        query(&mut owner, &mut fresh, &make_client(&alice)),
        (Ok(()), Ok(()))
    );
}

pub(super) fn signer(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap()
}
pub(super) fn public(pair: &Ed25519KeyPair) -> String {
    encode_hex(pair.public_key().as_ref())
}
pub(super) fn enroll(
    owner: &mut UserDirectory,
    session: &mut UserSession,
    pair: &Ed25519KeyPair,
    control: &MailControl<'_>,
) -> u64 {
    let proof = owner
        .prepare_device_registration(session, &public(pair), control)
        .unwrap();
    let signature = pair.sign(proof.message());
    let prepared = proof
        .prove(&signature.as_ref().try_into().unwrap())
        .unwrap();
    let hash = prepared.candidate().record_hash().to_string();
    let generation = prepared.generation();
    prepared.commit(&hash).unwrap();
    generation
}
fn login(
    owner: &mut UserDirectory,
    id: &str,
    generation: u64,
    pair: &Ed25519KeyPair,
    control: &MailControl<'_>,
) -> UserSession {
    let challenge = owner
        .prepare_device_login(id, generation, &public(pair), Instant::now(), control)
        .unwrap();
    let signature = pair.sign(challenge.message());
    challenge
        .authenticate(owner, &signature.as_ref().try_into().unwrap())
        .unwrap()
}
#[test]
fn fresh_proofs_revoke_old_sessions_reenroll_same_key_and_reopen() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (alice, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "device@example.test",
        &control,
    );
    let mut password_session = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    let pair = signer(21);
    let proof = owner
        .prepare_device_registration(&mut password_session, &public(&pair), &control)
        .unwrap();
    let enrollment = pair.sign(proof.message());
    let prepared = proof
        .prove(&enrollment.as_ref().try_into().unwrap())
        .unwrap();
    let hash = prepared.candidate().record_hash().to_string();
    assert_eq!(prepared.generation(), 1);
    drop(prepared); // Abandoned candidate does not register or change current.
    assert_ne!(owner.selection().unwrap().record_hash(), hash);
    let proof = owner
        .prepare_device_registration(&mut password_session, &public(&pair), &control)
        .unwrap();
    assert_eq!(
        proof.prove(&enrollment.as_ref().try_into().unwrap()).err(),
        Some("account_unauthorized")
    );
    assert_eq!(
        enroll(&mut owner, &mut password_session, &pair, &control),
        1
    );
    let mut first = login(&mut owner, &alice, 1, &pair, &control);
    let mut second = login(&mut owner, &alice, 1, &pair, &control);
    assert_eq!(whoami(&mut owner, &mut first, &control).unwrap(), alice);
    assert_eq!(
        owner
            .prepare_device_registration(&mut first, &public(&signer(22)), &control)
            .err(),
        Some("user_device_password_required")
    );
    assert_eq!(
        owner
            .prepare_device_revocation(&mut first, 1, &control)
            .err(),
        Some("user_device_password_required")
    );
    let pending = owner
        .prepare_device_login(&alice, 1, &public(&pair), Instant::now(), &control)
        .unwrap();
    let old_signature = pair.sign(pending.message());
    let prepared = owner
        .prepare_device_revocation(&mut password_session, 1, &control)
        .unwrap();
    let hash = prepared.candidate().record_hash().to_string();
    prepared.commit(&hash).unwrap();
    assert_eq!(
        whoami(&mut owner, &mut first, &control).err(),
        Some("account_session_revoked")
    );
    assert_eq!(
        pending
            .authenticate(&mut owner, &old_signature.as_ref().try_into().unwrap())
            .err(),
        Some("account_session_revoked")
    );
    assert_eq!(
        owner
            .prepare_device_login(&alice, 1, &public(&pair), Instant::now(), &control)
            .err(),
        Some("account_unauthorized")
    );
    assert_eq!(
        enroll(&mut owner, &mut password_session, &pair, &control),
        2
    );
    assert_eq!(
        whoami(&mut owner, &mut second, &control).err(),
        Some("account_session_revoked")
    );
    let mut current = login(&mut owner, &alice, 2, &pair, &control);
    assert_eq!(whoami(&mut owner, &mut current, &control).unwrap(), alice);
    let hash = owner.selection().unwrap().record_hash().to_string();
    drop(owner);
    let mut owner = directory.open(&hash, &control);
    assert_eq!(
        whoami(&mut owner, &mut current, &control).err(),
        Some("account_session_revoked")
    );
    let mut current = login(&mut owner, &alice, 2, &pair, &control);
    assert_eq!(whoami(&mut owner, &mut current, &control).unwrap(), alice);
}
#[test]
fn wrong_signer_purpose_nonce_user_and_directory_instance_never_authenticate() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let mut mail = Mail::new();
    let (alice, password) = activate(&mut owner, &mut mail, "proof@example.test", &control);
    let mut session = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    let pair = signer(23);
    let proof = owner
        .prepare_device_registration(&mut session, &public(&pair), &control)
        .unwrap();
    let registration_signature = pair.sign(proof.message());
    let prepared = proof
        .prove(&registration_signature.as_ref().try_into().unwrap())
        .unwrap();
    let hash = prepared.candidate().record_hash().to_string();
    prepared.commit(&hash).unwrap();
    let challenge = owner
        .prepare_device_login(&alice, 1, &public(&pair), Instant::now(), &control)
        .unwrap();
    let signature = pair.sign(challenge.message());
    let wrong = signer(24).sign(challenge.message());
    assert_eq!(
        challenge
            .authenticate(&mut owner, &wrong.as_ref().try_into().unwrap())
            .err(),
        Some("account_unauthorized")
    );
    let challenge = owner
        .prepare_device_login(&alice, 1, &public(&pair), Instant::now(), &control)
        .unwrap();
    assert_eq!(
        challenge
            .authenticate(&mut owner, &signature.as_ref().try_into().unwrap())
            .err(),
        Some("account_unauthorized")
    );
    let challenge = owner
        .prepare_device_login(&alice, 1, &public(&pair), Instant::now(), &control)
        .unwrap();
    assert_eq!(
        challenge
            .authenticate(
                &mut owner,
                &registration_signature.as_ref().try_into().unwrap()
            )
            .err(),
        Some("account_unauthorized")
    );
    let challenge = owner
        .prepare_device_login(&alice, 1, &public(&pair), Instant::now(), &control)
        .unwrap();
    let mut changed = challenge.message().to_vec();
    changed[b"Ekdys ordinary account device\0\x01".len() + 1] ^= 1;
    let wrong_deployment = pair.sign(&changed);
    assert_eq!(
        challenge
            .authenticate(&mut owner, &wrong_deployment.as_ref().try_into().unwrap())
            .err(),
        Some("account_unauthorized")
    );
    let challenge = owner
        .prepare_device_login(&alice, 1, &public(&pair), Instant::now(), &control)
        .unwrap();
    let signature = pair.sign(challenge.message());
    drop(owner);
    let mut owner = directory.open(&hash, &control);
    assert_eq!(
        challenge
            .authenticate(&mut owner, &signature.as_ref().try_into().unwrap())
            .err(),
        Some("account_session_revoked")
    );
}
#[test]
fn cancellation_confirmation_failure_retire_and_explicit_recovery_preserves_ciphertext() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (alice, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "cancel-device@example.test",
        &control,
    );
    let mut session = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    let original = fs::read(directory.path()).unwrap();
    let hash = owner.selection().unwrap().record_hash().to_string();
    let pair = signer(25);
    let proof = owner
        .prepare_device_registration(&mut session, &public(&pair), &control)
        .unwrap();
    let signature = pair.sign(proof.message());
    let prepared = proof
        .prove(&signature.as_ref().try_into().unwrap())
        .unwrap();
    assert_eq!(
        prepared.commit(OTHER).err(),
        Some("user_directory_confirmation")
    );
    assert!(owner.selection().is_err());
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    let mut owner = directory.open(&hash, &control);
    assert_eq!(
        whoami(&mut owner, &mut session, &control).err(),
        Some("account_session_closed")
    );
    let mut session = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    let proof = owner
        .prepare_device_registration(&mut session, &public(&pair), &control)
        .unwrap();
    let signature = pair.sign(proof.message());
    let prepared = proof
        .prove(&signature.as_ref().try_into().unwrap())
        .unwrap();
    let candidate = prepared.candidate().record_hash().to_string();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        prepared.commit(&candidate).err(),
        Some("account_permissions")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    assert!(owner.selection().is_err());
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o600)).unwrap();
    let mut owner = directory.open(&hash, &control);
    let mut session = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    let proof = owner
        .prepare_device_registration(&mut session, &public(&pair), &control)
        .unwrap();
    let signature = pair.sign(proof.message());
    let prepared = proof
        .prove(&signature.as_ref().try_into().unwrap())
        .unwrap();
    let candidate = prepared.candidate().record_hash().to_string();
    cancel.store(true, Ordering::Release);
    assert_eq!(
        prepared.commit(&candidate).err(),
        Some("user_directory_cancelled_or_expired")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    cancel.store(false, Ordering::Release);
    let mut owner = directory.open(&hash, &control);
    let mut session = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    enroll(&mut owner, &mut session, &pair, &control);
    let challenge = owner
        .prepare_device_login(&alice, 1, &public(&pair), Instant::now(), &control)
        .unwrap();
    let signature = pair.sign(challenge.message());
    cancel.store(true, Ordering::Release);
    assert_eq!(
        challenge
            .authenticate(&mut owner, &signature.as_ref().try_into().unwrap())
            .err(),
        Some("user_directory_cancelled_or_expired")
    );
    assert!(owner.selection().is_err());
}
#[test]
fn bounded_devices_nonwrapping_generations_and_account_disablement() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (alice, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "bounded-device@example.test",
        &control,
    );
    let mut session = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    for seed in 30..38 {
        assert_eq!(
            enroll(&mut owner, &mut session, &signer(seed), &control),
            u64::from(seed - 29)
        );
    }
    assert_eq!(
        owner
            .prepare_device_registration(&mut session, &public(&signer(30)), &control)
            .err(),
        Some("user_device_duplicate")
    );
    assert_eq!(
        owner
            .prepare_device_registration(&mut session, &public(&signer(38)), &control)
            .err(),
        Some("user_devices_full")
    );
    assert_eq!(
        owner
            .prepare_device_revocation(&mut session, 0, &control)
            .err(),
        Some("user_device_unknown")
    );
    let change = owner
        .prepare_device_revocation(&mut session, 1, &control)
        .unwrap();
    assert_eq!(change.generation(), 1);
    let hash = change.candidate().record_hash().to_string();
    change.commit(&hash).unwrap();
    assert_eq!(enroll(&mut owner, &mut session, &signer(38), &control), 9);
    let mut device_session = login(&mut owner, &alice, 2, &signer(31), &control);
    let admin = Admin::new(DEPLOYMENT);
    let mut administrator = admin.login();
    let change = administrator
        .prepare_user_disablement(&mut owner, &alice, &control)
        .unwrap();
    let hash = change.candidate().record_hash().to_string();
    change.commit(&hash).unwrap();
    assert_eq!(
        whoami(&mut owner, &mut device_session, &control).err(),
        Some("account_session_revoked")
    );
    assert_eq!(
        whoami(&mut owner, &mut session, &control).err(),
        Some("account_session_revoked")
    );
}
#[test]
fn authenticated_device_codec_rejects_duplicates_padding_zero_and_future_generations() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (alice, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "codec-device@example.test",
        &control,
    );
    let mut session = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    enroll(&mut owner, &mut session, &signer(40), &control);
    enroll(&mut owner, &mut session, &signer(41), &control);
    let active = owner.active().unwrap();
    let cipher = fs::read_to_string(directory.path()).unwrap();
    let envelope: [u8; ENVELOPE_BYTES] = parse_hex(&cipher).unwrap();
    let mut buffer = Zeroizing::new(vec![0; ENVELOPE_BYTES - 32]);
    let plaintext = Zeroizing::new(
        active
            .key
            .0
            .open_payload(DOMAIN, &active.deployment, &envelope, &mut buffer)
            .unwrap()
            .to_vec(),
    );
    let mut cases = Vec::new();
    for (offset, value) in [
        (0, 2),
        (HEADER + 346, 9),
        (HEADER + 347, 4),
        (HEADER + 347, 3),
        (HEADER + 348, 4),
        (HEADER + 349, 1),
        (HEADER + 359, 0),
        (HEADER + 359, 3),
        (HEADER + 352 + 80, 1),
    ] {
        let mut p = plaintext.clone();
        p[offset] = value;
        cases.push(p);
    }
    let mut duplicate = plaintext.clone();
    duplicate[HEADER + 392..HEADER + 432].copy_from_slice(&plaintext[HEADER + 352..HEADER + 392]);
    cases.push(duplicate);
    let mut zero_key = plaintext.clone();
    zero_key[HEADER + 360..HEADER + 392].fill(0);
    cases.push(zero_key);
    drop(owner);
    for mut p in cases {
        let mut envelope = vec![0; ENVELOPE_BYTES];
        key()
            .0
            .seal_payload(
                DOMAIN,
                &parse_hex::<32>(DEPLOYMENT).unwrap(),
                &mut p,
                &mut envelope,
            )
            .unwrap();
        let invalid = encode_hex(&envelope);
        fs::write(directory.path(), &invalid).unwrap();
        assert_eq!(
            UserDirectory::open(
                &directory.path(),
                DEPLOYMENT,
                &record_hash(&invalid),
                key(),
                &control
            )
            .err(),
            Some("user_directory_invalid")
        );
        assert_eq!(fs::read_to_string(directory.path()).unwrap(), invalid);
    }
    // Counter exhaustion is accepted on disk but must never wrap into a new key.
    let mut p = plaintext.clone();
    p[HEADER + 338..HEADER + 346].copy_from_slice(&u64::MAX.to_be_bytes());
    let mut envelope = vec![0; ENVELOPE_BYTES];
    key()
        .0
        .seal_payload(
            DOMAIN,
            &parse_hex::<32>(DEPLOYMENT).unwrap(),
            &mut p,
            &mut envelope,
        )
        .unwrap();
    let cipher = encode_hex(&envelope);
    fs::write(directory.path(), &cipher).unwrap();
    let mut owner = directory.open(&record_hash(&cipher), &control);
    let mut session = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    assert_eq!(
        owner
            .prepare_device_registration(&mut session, &public(&signer(42)), &control)
            .err(),
        Some("user_device_exhausted")
    );
    assert_eq!(fs::read_to_string(directory.path()).unwrap(), cipher);
    drop(owner);
    let mut old_plaintext = Zeroizing::new(vec![0; 22_544]);
    old_plaintext[0] = 2;
    let mut envelope = vec![0; 22_592];
    key()
        .0
        .seal_payload(
            b"Ekdys ordinary account directory\0\x02",
            &parse_hex::<32>(DEPLOYMENT).unwrap(),
            &mut old_plaintext,
            &mut envelope,
        )
        .unwrap();
    let old_cipher = encode_hex(&envelope);
    fs::write(directory.path(), &old_cipher).unwrap();
    assert_eq!(
        UserDirectory::open(
            &directory.path(),
            DEPLOYMENT,
            &record_hash(&old_cipher),
            key(),
            &control
        )
        .err(),
        Some("user_directory_invalid")
    );
    assert_eq!(fs::read_to_string(directory.path()).unwrap(), old_cipher);
}

#[test]
fn device_challenges_share_login_rate_live_slots_and_original_deadlines() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (alice, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "device-limits@example.test",
        &control,
    );
    let mut session = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    let pair = signer(43);
    enroll(&mut owner, &mut session, &pair, &control);
    let mut pending = Vec::new();
    for _ in 0..7 {
        pending.push(
            owner
                .prepare_device_login(&alice, 1, &public(&pair), Instant::now(), &control)
                .unwrap(),
        );
    }
    assert_eq!(
        owner
            .login(&alice, &password, Instant::now(), &control)
            .err(),
        Some("user_login_rate_limited")
    );
    assert_eq!(
        owner
            .prepare_device_login(&alice, 1, &public(&pair), Instant::now(), &control)
            .err(),
        Some("user_login_rate_limited")
    );
    drop(pending);
    let expired = Instant::now() - Duration::from_secs(16);
    assert_eq!(
        owner
            .prepare_device_login(&alice, 1, &public(&pair), expired, &control)
            .err(),
        Some("account_session_expired")
    );
    assert_eq!(
        owner
            .prepare_device_login(
                &alice,
                1,
                &public(&pair),
                Instant::now() + Duration::from_secs(1),
                &control
            )
            .err(),
        Some("account_session_expired")
    );
    assert_eq!(whoami(&mut owner, &mut session, &control).unwrap(), alice);
    session.logout();
    owner.close().unwrap();
}

#[test]
fn device_challenge_slot_release_preserves_password_session_and_deadline() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (alice, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "device-slots@example.test",
        &control,
    );
    let mut session = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    let pair = signer(43);
    enroll(&mut owner, &mut session, &pair, &control);
    // Most holders are synthetic; one real uncompleted challenge tests drop.
    // No budget clearing and no duplicate KDF/challenge work for 64 holders.
    let mut pending = (0..62)
        .map(|_| owner.active().unwrap().instance.clone())
        .collect::<Vec<_>>();
    let proof = owner
        .prepare_device_login(&alice, 1, &public(&pair), Instant::now(), &control)
        .unwrap();
    assert_eq!(
        owner
            .prepare_device_login(&alice, 1, &public(&pair), Instant::now(), &control)
            .err(),
        Some("user_sessions_full")
    );
    assert_eq!(
        owner
            .login(&alice, &password, Instant::now(), &control)
            .err(),
        Some("user_sessions_full")
    );
    drop(proof); // Dropping an uncompleted proof releases its slot.
    pending.pop();
    let proof = owner
        .prepare_device_login(&alice, 1, &public(&pair), Instant::now(), &control)
        .unwrap();
    let signature = pair.sign(proof.message());
    let mut current = proof
        .authenticate(&mut owner, &signature.as_ref().try_into().unwrap())
        .unwrap();
    current.expires = Instant::now();
    assert_eq!(
        whoami(&mut owner, &mut current, &control).err(),
        Some("account_session_expired")
    );
    assert_eq!(whoami(&mut owner, &mut session, &control).unwrap(), alice);
}

#[test]
fn administrator_revokes_exact_device_then_all_without_replacing_password_or_reusing_generation() {
    let directory = Directory::new();
    let admin = Admin::new(DEPLOYMENT);
    let mut administrator = admin.login();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (alice, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "admin-devices@example.test",
        &control,
    );
    let (bob, bob_password) = activate(
        &mut owner,
        &mut Mail::new(),
        "unaffected@example.test",
        &control,
    );
    let mut password_session = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    let mut other = owner
        .login(&bob, &bob_password, Instant::now(), &control)
        .unwrap();
    let first = signer(71);
    let second = signer(72);
    let g1 = enroll(&mut owner, &mut password_session, &first, &control);
    let g2 = enroll(&mut owner, &mut password_session, &second, &control);
    let mut old = login(&mut owner, &alice, g1, &first, &control);
    let mut retained = login(&mut owner, &alice, g2, &second, &control);
    let pending = owner
        .prepare_device_login(&alice, g1, &public(&first), Instant::now(), &control)
        .unwrap();
    let signature = first.sign(pending.message());
    let original = owner.selection().unwrap().record_hash().to_owned();
    assert_eq!(
        administrator
            .prepare_user_device_revocation(&mut owner, &alice, Some(999), &control)
            .err(),
        Some("user_device_unknown")
    );
    administrator.logout();
    let mut administrator = admin.login();
    let prepared = administrator
        .prepare_user_device_revocation(&mut owner, &alice, Some(g1), &control)
        .unwrap();
    drop(prepared);
    assert_eq!(owner.selection().unwrap().record_hash(), original);
    let prepared = administrator
        .prepare_user_device_revocation(&mut owner, &alice, Some(g1), &control)
        .unwrap();
    let hash = prepared.candidate().record_hash().to_owned();
    prepared.commit(&hash).unwrap();
    assert_eq!(
        pending
            .authenticate(&mut owner, &signature.as_ref().try_into().unwrap())
            .err(),
        Some("account_session_revoked")
    );
    assert_eq!(
        whoami(&mut owner, &mut old, &control).err(),
        Some("account_session_revoked")
    );
    assert_eq!(whoami(&mut owner, &mut retained, &control).unwrap(), alice);
    assert_eq!(
        whoami(&mut owner, &mut password_session, &control).unwrap(),
        alice
    );
    assert_eq!(whoami(&mut owner, &mut other, &control).unwrap(), bob);
    let prepared = administrator
        .prepare_user_device_revocation(&mut owner, &alice, None, &control)
        .unwrap();
    let hash = prepared.candidate().record_hash().to_owned();
    prepared.commit(&hash).unwrap();
    assert_eq!(
        whoami(&mut owner, &mut retained, &control).err(),
        Some("account_session_revoked")
    );
    assert_eq!(
        administrator
            .prepare_user_device_revocation(&mut owner, &alice, None, &control)
            .err(),
        Some("user_device_none_registered")
    );
    let generation = enroll(&mut owner, &mut password_session, &first, &control);
    assert!(generation > g2);
    let hash = owner.selection().unwrap().record_hash().to_owned();
    owner.close().unwrap();
    let mut owner = directory.open(&hash, &control);
    let mut fresh = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    assert_eq!(whoami(&mut owner, &mut fresh, &control).unwrap(), alice);
    assert_eq!(
        owner
            .0
            .as_ref()
            .unwrap()
            .users
            .iter()
            .find(|u| encode_hex(&u.id) == alice[5..])
            .unwrap()
            .device_generation,
        generation
    );
    owner.close().unwrap();
    administrator.logout();
}

#[test]
fn administrator_device_revocation_rejects_changed_authority_before_commit_and_keeps_original_file()
{
    let directory = Directory::new();
    let admin = Admin::new(DEPLOYMENT);
    let mut administrator = admin.login();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (alice, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "changed-admin@example.test",
        &control,
    );
    let mut session = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    enroll(&mut owner, &mut session, &signer(73), &control);
    let original = fs::read(directory.path()).unwrap();
    let hash = owner.selection().unwrap().record_hash().to_owned();
    let prepared = administrator
        .prepare_user_device_revocation(&mut owner, &alice, None, &control)
        .unwrap();
    let candidate = prepared.candidate().record_hash().to_owned();
    fs::set_permissions(admin.directory.path(), fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        prepared.commit(&candidate).err(),
        Some("account_permissions")
    );
    assert!(owner.selection().is_err());
    owner.close().unwrap();
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    let owner = directory.open(&hash, &control);
    owner.close().unwrap();
    administrator.logout();
}
