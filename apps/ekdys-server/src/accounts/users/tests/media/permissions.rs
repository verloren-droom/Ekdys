use super::super::super::permissions as policy;
use super::*;

fn change(
    administrator: &mut crate::accounts::AdministratorSession,
    owner: &mut UserDirectory,
    id: &str,
    object: &SharedMediaObject,
    change: MediaPermissionChange,
    control: &MailControl<'_>,
) {
    let prepared = administrator
        .prepare_media_permission(owner, id, object, change, control)
        .unwrap();
    let hash = prepared.candidate().record_hash().to_owned();
    prepared.commit(&hash).unwrap();
}

#[test]
fn shared_media_policy_persists_exact_objects_revokes_and_requires_new_authorization() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let mut mail = Mail::new();
    let (id, password) = activate(&mut owner, &mut mail, "shared@example.test", &control);
    let (other, other_password) = activate(&mut owner, &mut mail, "other@example.test", &control);
    let admin = Admin::new(DEPLOYMENT);
    let mut administrator = admin.login();
    let host = host();
    let mut store = store(&directory, &host, "media:shared");
    write(&mut store, &host, None, b"synthetic-private-shared-media");
    let request = protocol::Request::new(RECORD, 1, protocol::Profile::Rgba).unwrap();
    let object = SharedMediaObject::new(&package(), &store, request.clone()).unwrap();
    let selected = owner.select_user(&id, &control).unwrap();
    let rejected = |owner: &mut UserDirectory,
                    administrator: &mut crate::accounts::AdministratorSession,
                    store: &mut Store,
                    selected: &UserSelection,
                    password: &str,
                    request: &protocol::Request,
                    code: &str| {
        let (server, client) = exchange_route(
            owner,
            (selected, password),
            store,
            &host,
            request,
            &control,
            Some((administrator, &object)),
        );
        assert_eq!(server.unwrap_err().code, code);
        assert_eq!(client.unwrap().err().unwrap().code, code);
    };
    rejected(
        &mut owner,
        &mut administrator,
        &mut store,
        &selected,
        &password,
        &request,
        "user_media_permission_denied",
    );
    let before = owner.selection().unwrap().record_hash().to_owned();
    let prepared = administrator
        .prepare_media_permission(
            &mut owner,
            &id,
            &object,
            MediaPermissionChange::Grant { seconds: 60 },
            &control,
        )
        .unwrap();
    assert_eq!(
        prepared.commit(&"0".repeat(64)).err(),
        Some("user_directory_confirmation")
    );
    assert_eq!(owner.selection().unwrap().record_hash(), before);
    change(
        &mut administrator,
        &mut owner,
        &id,
        &object,
        MediaPermissionChange::Grant { seconds: 60 },
        &control,
    );
    let hash = owner.selection().unwrap().record_hash().to_owned();
    owner.close().unwrap();
    let mut owner = directory.open(&hash, &control);
    let selected = owner.select_user(&id, &control).unwrap();
    for request in [
        protocol::Request::new(RECORD, 2, protocol::Profile::Rgba).unwrap(),
        protocol::Request::new(RECORD, 1, protocol::Profile::Pcm).unwrap(),
    ] {
        rejected(
            &mut owner,
            &mut administrator,
            &mut store,
            &selected,
            &password,
            &request,
            "user_media_object_mismatch",
        );
    }
    let other = owner.select_user(&other, &control).unwrap();
    rejected(
        &mut owner,
        &mut administrator,
        &mut store,
        &other,
        &other_password,
        &request,
        "user_media_permission_denied",
    );
    change(
        &mut administrator,
        &mut owner,
        &id,
        &object,
        MediaPermissionChange::Revoke,
        &control,
    );
    rejected(
        &mut owner,
        &mut administrator,
        &mut store,
        &selected,
        &password,
        &request,
        "user_media_permission_revoked",
    );
    change(
        &mut administrator,
        &mut owner,
        &id,
        &object,
        MediaPermissionChange::Grant { seconds: 60 },
        &control,
    );
    let plugin = store.context().plugin();
    let media = host.begin_call(plugin, Capability::MediaDecode).unwrap();
    host.finish_call(plugin, media, Capability::MediaDecode)
        .unwrap();
    let mut report = Zeroizing::new(Vec::new());
    administrator
        .inspect_users(&mut owner, &mut *report, &control)
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&report).unwrap();
    let history = report["mediaPermissions"].as_array().unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(history[1]["operation"], "revoke");
    assert!(!report.to_string().contains("credential"));
    assert!(
        !fs::read_to_string(directory.path())
            .unwrap()
            .contains("shared@example.test")
    );
    // The original password material is the policy binding, never inspection data.
    let mut session = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    let prepared = owner
        .prepare_password_rotation(&mut session, &password, &control)
        .unwrap();
    let confirmation = prepared.candidate().record_hash().to_owned();
    let mut delivery = Zeroizing::new(Vec::new());
    prepared.commit(&confirmation, &mut *delivery).unwrap();
    let delivery: serde_json::Value = serde_json::from_slice(&delivery).unwrap();
    let selected = owner.select_user(&id, &control).unwrap();
    rejected(
        &mut owner,
        &mut administrator,
        &mut store,
        &selected,
        delivery["password"].as_str().unwrap(),
        &request,
        "user_media_permission_credential_changed",
    );
    session.logout();
    store.close().unwrap();
    owner.close().unwrap();
    administrator.logout();
}

#[test]
fn shared_media_policy_bounds_history_time_issuer_and_private_namespace() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, _) = activate(
        &mut owner,
        &mut Mail::new(),
        "bounds@example.test",
        &control,
    );
    let admin = Admin::new(DEPLOYMENT);
    let mut administrator = admin.login();
    let host = host();
    let private = Directory::new();
    let mut private_store = store(&private, &host, &id);
    let request = protocol::Request::new(RECORD, 1, protocol::Profile::Rgba).unwrap();
    assert_eq!(
        SharedMediaObject::new(&package(), &private_store, request.clone())
            .err()
            .unwrap(),
        "user_media_object_invalid"
    );
    private_store.close().unwrap();
    let mut store = store(&directory, &host, "media:shared");
    let object = SharedMediaObject::new(&package(), &store, request).unwrap();
    assert_eq!(
        administrator
            .prepare_media_permission(
                &mut owner,
                &id,
                &object,
                MediaPermissionChange::Grant { seconds: 0 },
                &control
            )
            .err()
            .unwrap(),
        "user_media_permission_lifetime_invalid"
    );
    change(
        &mut administrator,
        &mut owner,
        &id,
        &object,
        MediaPermissionChange::Grant { seconds: 1 },
        &control,
    );
    let user = parse_hex(id.strip_prefix("user:").unwrap()).unwrap();
    let issuer = administrator.policy_issuer();
    assert!(
        owner
            .media_permission_deadline(&user, &object, &issuer)
            .is_ok()
    );
    assert_eq!(
        owner
            .media_permission_deadline(&user, &object, &([3; 16], [4; 32]))
            .err(),
        Some("user_media_permission_issuer_changed")
    );
    std::thread::sleep(Duration::from_millis(1001));
    assert_eq!(
        owner
            .media_permission_deadline(&user, &object, &issuer)
            .err(),
        Some("user_media_permission_expired")
    );
    // Actual persistent capacity, no time bypass, eviction or history compression.
    for _ in 1..policy::CAPACITY {
        change(
            &mut administrator,
            &mut owner,
            &id,
            &object,
            MediaPermissionChange::Grant { seconds: 60 },
            &control,
        );
    }
    assert_eq!(
        administrator
            .prepare_media_permission(
                &mut owner,
                &id,
                &object,
                MediaPermissionChange::Revoke,
                &control
            )
            .err()
            .unwrap(),
        "user_media_permission_history_full"
    );
    let hash = owner.selection().unwrap().record_hash().to_owned();
    owner.close().unwrap();
    let mut owner = directory.open(&hash, &control);
    // Fully authenticated malformed extension must fail before making an owner.
    let ciphertext = fs::read_to_string(directory.path()).unwrap();
    let envelope: [u8; ENVELOPE_BYTES] = parse_hex(&ciphertext).unwrap();
    let mut plain = Zeroizing::new(vec![0; ENVELOPE_BYTES - 32]);
    let directory_key = key();
    let deployment = parse_hex(DEPLOYMENT).unwrap();
    let payload = directory_key
        .0
        .open_payload(DOMAIN, &deployment, &envelope, &mut plain)
        .unwrap();
    let plain = Zeroizing::new(payload.to_vec());
    for (offset, value) in [
        (0, 4),
        (10, 65),
        (11, 1),
        (USERS_END + 7, 0),
        (USERS_END + 152, 0),
        (USERS_END + 153, 1),
        (USERS_END + policy::ROW + 7, 1),
    ] {
        let mut malformed = plain.clone();
        malformed[offset] = value;
        let mut envelope = vec![0; ENVELOPE_BYTES];
        directory_key
            .0
            .seal_payload(DOMAIN, &deployment, &mut malformed, &mut envelope)
            .unwrap();
        let mut opened = Zeroizing::new(vec![0; ENVELOPE_BYTES - 32]);
        let authenticated = directory_key
            .0
            .open_payload(DOMAIN, &deployment, &envelope, &mut opened)
            .unwrap();
        assert_eq!(
            decode(authenticated).err(),
            Some("user_directory_invalid"),
            "{offset}"
        );
    }
    assert_eq!(owner.active().unwrap().permissions.len(), policy::CAPACITY);
    assert!(
        owner
            .media_permission_deadline(&user, &object, &issuer)
            .is_ok()
    );
    administrator = admin.login();
    let archive = Directory::new();
    let prepared = administrator
        .prepare_media_archive(&mut owner, &archive.path(), &control)
        .unwrap();
    let archive_hash = prepared.archive_hash();
    let candidate = prepared.candidate().record_hash().to_owned();
    prepared.commit(&candidate).unwrap();
    assert_eq!(
        owner.media_permission_deadline(&user, &object, &issuer),
        Err("user_media_permission_denied")
    );
    let mut report = Zeroizing::new(Vec::new());
    administrator
        .inspect_media_archive(
            &mut owner,
            &archive.path(),
            &archive_hash,
            &mut *report,
            &control,
        )
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&report).unwrap()["mediaPermissions"]
            .as_array()
            .unwrap()
            .len(),
        64
    );
    let prepared = administrator
        .prepare_media_permission(
            &mut owner,
            &id,
            &object,
            MediaPermissionChange::Grant { seconds: 900 },
            &control,
        )
        .unwrap();
    let hash = prepared.candidate().record_hash().to_owned();
    prepared.commit(&hash).unwrap();
    assert!(
        owner
            .media_permission_deadline(&user, &object, &issuer)
            .is_ok()
    );
    owner.close().unwrap();
    administrator.logout();
    store.close().unwrap();
}

#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
#[test]
#[ignore = "actual shared-object authorization, encrypted Store, TLS and Linux media isolation"]
fn actual_linux_shared_media_pixels_pcm_revocation_and_recovery() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "shared-linux@example.test",
        &control,
    );
    let admin = Admin::new(DEPLOYMENT);
    let mut administrator = admin.login();
    let mut host = host();
    let mut store = store(&directory, &host, "media:shared");
    let selected = owner.select_user(&id, &control).unwrap();
    let mut revision = None;
    for (file, profile) in [
        ("png.bin", protocol::Profile::Rgba),
        ("flac.bin", protocol::Profile::Pcm),
    ] {
        let input = fs::read(PathBuf::from("/fixtures").join(file)).unwrap();
        let next = write(&mut store, &host, revision, &input);
        revision = Some(next);
        let request = protocol::Request::new(RECORD, next, profile).unwrap();
        let object = SharedMediaObject::new(&package(), &store, request.clone()).unwrap();
        change(
            &mut administrator,
            &mut owner,
            &id,
            &object,
            MediaPermissionChange::Grant { seconds: 60 },
            &control,
        );
        let (server, client) = exchange_route(
            &mut owner,
            (&selected, &password),
            &mut store,
            &host,
            &request,
            &control,
            Some((&mut administrator, &object)),
        );
        server.unwrap();
        assert_eq!(
            &*client.unwrap().unwrap().into_bytes(),
            &fs::read(PathBuf::from("/expected").join(file)).unwrap()
        );
        change(
            &mut administrator,
            &mut owner,
            &id,
            &object,
            MediaPermissionChange::Revoke,
            &control,
        );
        let (server, client) = exchange_route(
            &mut owner,
            (&selected, &password),
            &mut store,
            &host,
            &request,
            &control,
            Some((&mut administrator, &object)),
        );
        assert_eq!(server.unwrap_err().code, "user_media_permission_revoked");
        assert_eq!(
            client.unwrap().err().unwrap().code,
            "user_media_permission_revoked"
        );
        change(
            &mut administrator,
            &mut owner,
            &id,
            &object,
            MediaPermissionChange::Grant { seconds: 60 },
            &control,
        );
        if profile == protocol::Profile::Pcm {
            allow(&mut host, Capability::MediaDecode, Consent::Deny);
            let (server, client) = exchange_route(
                &mut owner,
                (&selected, &password),
                &mut store,
                &host,
                &request,
                &control,
                Some((&mut administrator, &object)),
            );
            assert_eq!(server.unwrap_err().code, "permission_denied");
            assert_eq!(client.unwrap().err().unwrap().code, "permission_denied");
            allow(&mut host, Capability::MediaDecode, Consent::Allow);
        }
        let (server, client) = exchange_route(
            &mut owner,
            (&selected, &password),
            &mut store,
            &host,
            &request,
            &control,
            Some((&mut administrator, &object)),
        );
        server.unwrap();
        assert_eq!(
            &*client.unwrap().unwrap().into_bytes(),
            &fs::read(PathBuf::from("/expected").join(file)).unwrap()
        );
    }
    store.close().unwrap();
    owner.close().unwrap();
    administrator.logout();
}

#[test]
fn original_administrator_source_is_rechecked_after_account_authentication_and_recovers() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "issuer@example.test",
        &control,
    );
    let admin = Admin::new(DEPLOYMENT);
    let mut administrator = admin.login();
    let host = host();
    let mut store = store(&directory, &host, "media:shared");
    let request = protocol::Request::new(RECORD, 1, protocol::Profile::Rgba).unwrap();
    let object = SharedMediaObject::new(&package(), &store, request.clone()).unwrap();
    change(
        &mut administrator,
        &mut owner,
        &id,
        &object,
        MediaPermissionChange::Grant { seconds: 60 },
        &control,
    );
    let selected = owner.select_user(&id, &control).unwrap();
    let hash = owner.selection().unwrap().record_hash().to_owned();
    let pki = Pki::new();
    let stopped = || false;
    let network = Control::new(Instant::now(), &stopped);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::scope(|threads| {
        let client = threads.spawn(|| {
            let stopped = || false;
            let network = Control::new(Instant::now(), &stopped);
            pki.pair(0, 1, protocol::SCOPE)
                .converse(address, "peer.ekdys.test", &network, |c| {
                    c.send(&selected.to_bytes()?)?;
                    password::check_challenge(&c.receive()?, &selected, &c.account_binding()?)?;
                    c.send(password.as_bytes())?;
                    assert_eq!(&*c.receive()?, &password::identity(&selected)?);
                    fs::set_permissions(admin.directory.path(), fs::Permissions::from_mode(0o644))
                        .unwrap();
                    c.send(&request.bytes())?;
                    c.receive()
                })
        });
        let error = administrator
            .serve_shared_media_preview(
                &listener,
                pki.pair(1, 0, protocol::SCOPE),
                &selected,
                SharedMediaAccess {
                    directory: &mut owner,
                    object: &object,
                    media: MediaAccess {
                        runtime: &runtime(),
                        store: &mut store,
                        host: &host,
                    },
                },
                &network,
                &control,
            )
            .unwrap_err();
        assert_eq!(error.stage, "account_authorize");
        let original = error.prior.unwrap();
        assert_eq!(original.stage, "account_deliver");
        let received = client.join().unwrap().unwrap();
        assert_eq!(received[0], 0);
        let failure: protocol::Failure = serde_json::from_slice(&received[1..]).unwrap();
        assert_eq!(failure.code, original.code);
    });
    fs::set_permissions(admin.directory.path(), fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        administrator
            .inspect_users(&mut owner, std::io::sink(), &control)
            .err(),
        Some("account_session_closed")
    );
    // Inspection with a closed administrator retires its borrowed directory.
    owner.close().unwrap();
    let mut owner = directory.open(&hash, &control);
    let selected = owner.select_user(&id, &control).unwrap();
    let mut administrator = admin.login();
    let (server, client) = exchange_route(
        &mut owner,
        (&selected, &password),
        &mut store,
        &host,
        &request,
        &control,
        Some((&mut administrator, &object)),
    );
    assert_eq!(server.unwrap_err().code, "media_record_missing");
    assert_eq!(client.unwrap().err().unwrap().code, "media_record_missing");
    store.close().unwrap();
    owner.close().unwrap();
    administrator.logout();
}
