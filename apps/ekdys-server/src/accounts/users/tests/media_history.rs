use super::*;

#[test]
fn authenticated_noncanonical_archives_and_private_output_failure_preserve_current_then_recover() {
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let (directory, mut owner, _, _) = fixture(&control);
    fill(&mut owner, 1);
    let admin = Admin::new(DEPLOYMENT);
    let mut administrator = admin.login();
    let archive = Directory::new();
    let prepared = administrator
        .prepare_media_archive(&mut owner, &archive.path(), &control)
        .unwrap();
    let hash = prepared.archive_hash();
    prepared.abort().unwrap();
    let original = fs::read_to_string(archive.path()).unwrap();
    let source = fs::read(directory.path()).unwrap();
    let deployment = parse_hex(DEPLOYMENT).unwrap();
    let envelope = parse_hex::<10464>(&original).unwrap();
    let mut buffer = Zeroizing::new(vec![0; 10432]);
    let directory_key = key();
    let plain = directory_key
        .0
        .open_payload(
            b"Ekdys shared media history\0\x01",
            &deployment,
            &envelope,
            &mut buffer,
        )
        .unwrap();
    let plain = Zeroizing::new(plain.to_vec());
    for (offset, value) in [
        (0, 2),
        (1, 65),
        (2, 1),
        (120, 0),
        (176 + 152, 0),
        (176 + 153, 1),
    ] {
        let mut invalid = plain.clone();
        if offset == 120 {
            invalid[120..136].fill(0);
        } else {
            invalid[offset] = value;
        }
        let mut envelope = vec![0; invalid.len() + 48];
        key()
            .0
            .seal_payload(
                b"Ekdys shared media history\0\x01",
                &deployment,
                &mut invalid,
                &mut envelope,
            )
            .unwrap();
        let ciphertext = encode_hex(&envelope);
        fs::write(archive.path(), &ciphertext).unwrap();
        let expected = record_hash(&ciphertext);
        assert_eq!(
            administrator.inspect_media_archive(
                &mut owner,
                &archive.path(),
                &expected,
                Vec::new(),
                &control
            ),
            Err("user_media_archive_invalid")
        );
        administrator = admin.login();
        assert_eq!(fs::read(directory.path()).unwrap(), source);
    }
    fs::write(archive.path(), &original).unwrap();
    struct Reject;
    impl Write for Reject {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("synthetic"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    assert_eq!(
        administrator.inspect_media_archive(&mut owner, &archive.path(), &hash, Reject, &control),
        Err("user_media_archive_output_failed")
    );
    administrator = admin.login();
    assert_eq!(
        inspect(
            &mut administrator,
            &mut owner,
            &archive.path(),
            &hash,
            &control
        )["revision"],
        "2"
    );
    assert_eq!(fs::read(directory.path()).unwrap(), source);
    owner.close().unwrap();
    administrator.logout();
}

// Authenticated codec fixture only. The media-feature journey separately uses
// real grants and proves their runtime invalidation after archive/rotation.
fn fill(owner: &mut UserDirectory, count: usize) {
    let active = owner.active().unwrap();
    let user = &active.users[0];
    let issuer = [31; 16];
    let millis = active.budget.now().unwrap();
    let revision = active.revision;
    let entries: Vec<_> = (1..=count)
        .map(|i| permissions::Entry {
            revision: revision + i as u64,
            user: user.id,
            credential: Zeroizing::new(user.material[..32].try_into().unwrap()),
            issuer,
            issuer_hash: [32; 32],
            object: [33; 32],
            issued: millis,
            expires: millis + 900000,
            granted: true,
        })
        .collect();
    let next = revision + count as u64;
    let ciphertext = seal(
        &active.key,
        &active.deployment,
        &active.history,
        &active.users,
        &entries,
        Edit::None,
        next,
    )
    .unwrap();
    let selection = DirectorySelection {
        record_hash: record_hash(&ciphertext),
        revision: next,
    };
    owner.publish(&ciphertext, &selection, &|_| Ok(())).unwrap();
    owner.0.as_mut().unwrap().permissions = entries;
}

fn fixture(control: &MailControl<'_>) -> (Directory, UserDirectory, String, Zeroizing<String>) {
    let directory = Directory::new();
    let mut owner = directory.init(control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "history@example.test",
        control,
    );
    (directory, owner, id, password)
}

fn inspect(
    administrator: &mut crate::accounts::AdministratorSession,
    owner: &mut UserDirectory,
    path: &Path,
    hash: &str,
    control: &MailControl<'_>,
) -> serde_json::Value {
    let mut output = Zeroizing::new(Vec::new());
    administrator
        .inspect_media_archive(owner, path, hash, &mut *output, control)
        .unwrap();
    assert!(!output.windows(20).any(|w| w == b"history@example.test"));
    assert!(!output.windows(10).any(|w| w == b"credential"));
    serde_json::from_slice(&output).unwrap()
}

#[test]
fn full_archive_retains_exact_segment_abort_retry_rotation_chain_and_login_budget() {
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let (directory, mut owner, id, password) = fixture(&control);
    let admin = Admin::new(DEPLOYMENT);
    let mut administrator = admin.login();
    fill(&mut owner, 64);
    let mut session = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    let old = fs::read(directory.path()).unwrap();
    let budget = fs::read(directory.path().with_file_name("users.enc.attempts.enc")).unwrap();
    let archive = Directory::new();
    let prepared = administrator
        .prepare_media_archive(&mut owner, &archive.path(), &control)
        .unwrap();
    let hash = prepared.archive_hash();
    prepared.abort().unwrap();
    assert_eq!(fs::read(directory.path()).unwrap(), old);
    let retained = fs::read(archive.path()).unwrap();
    let prepared = administrator
        .prepare_media_archive(&mut owner, &archive.path(), &control)
        .unwrap();
    assert_eq!(prepared.archive_hash(), hash);
    assert_eq!(
        prepared.commit(&"0".repeat(64)).err(),
        Some("user_directory_confirmation")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), old);
    let prepared = administrator
        .prepare_media_archive(&mut owner, &archive.path(), &control)
        .unwrap();
    let candidate = prepared.candidate().record_hash().to_owned();
    let selected = prepared.commit(&candidate).unwrap();
    assert_eq!(selected.revision(), 66);
    assert!(owner.active().unwrap().permissions.is_empty());
    assert_eq!(whoami(&mut owner, &mut session, &control).unwrap(), id);
    assert_eq!(
        fs::read(directory.path().with_file_name("users.enc.attempts.enc")).unwrap(),
        budget
    );
    assert_eq!(fs::read(archive.path()).unwrap(), retained);
    let report = inspect(
        &mut administrator,
        &mut owner,
        &archive.path(),
        &hash,
        &control,
    );
    assert_eq!(report["mediaPermissions"].as_array().unwrap().len(), 64);
    assert_eq!(report["previousArchiveHash"], serde_json::Value::Null);
    assert_eq!(
        report["sourceHash"],
        record_hash(std::str::from_utf8(&old).unwrap())
    );
    assert_eq!(report["revision"], "65");
    session.logout();
    owner.close().unwrap();
    let mut owner = directory.open(&candidate, &control);
    fill(&mut owner, 1);
    let second = Directory::new();
    let prepared = administrator
        .prepare_media_archive(&mut owner, &second.path(), &control)
        .unwrap();
    let second_hash = prepared.archive_hash();
    let candidate = prepared.candidate().record_hash().to_owned();
    prepared.commit(&candidate).unwrap();
    assert_eq!(
        inspect(
            &mut administrator,
            &mut owner,
            &second.path(),
            &second_hash,
            &control
        )["previousArchiveHash"],
        hash
    );
    assert_eq!(
        inspect(
            &mut administrator,
            &mut owner,
            &archive.path(),
            &hash,
            &control
        ),
        report
    );
    assert_eq!(fs::read(archive.path()).unwrap(), retained);
    assert_eq!(
        administrator
            .prepare_media_archive(&mut owner, &Directory::new().path(), &control)
            .err()
            .map(|e| e.to_owned()),
        Some("user_media_archive_empty".into())
    );
    owner.close().unwrap();
    administrator.logout();
}

#[test]
fn archive_wrong_hash_key_directory_permissions_and_busy_reject_without_changing_source() {
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let (directory, mut owner, _, _) = fixture(&control);
    fill(&mut owner, 1);
    let admin = Admin::new(DEPLOYMENT);
    let mut administrator = admin.login();
    let archive = Directory::new();
    let prepared = administrator
        .prepare_media_archive(&mut owner, &archive.path(), &control)
        .unwrap();
    let hash = prepared.archive_hash();
    prepared.abort().unwrap();
    let before = fs::read(directory.path()).unwrap();
    let retained = fs::read(archive.path()).unwrap();
    assert_eq!(
        administrator.inspect_media_archive(
            &mut owner,
            &archive.path(),
            &"0".repeat(64),
            Vec::new(),
            &control
        ),
        Err("user_media_archive_mismatch")
    );
    administrator = admin.login();
    let leased = Target::open(&archive.path(), Role::MediaArchive).unwrap();
    leased.lock().unwrap();
    assert_eq!(
        administrator
            .prepare_media_archive(&mut owner, &archive.path(), &control)
            .err(),
        Some("user_media_archive_busy")
    );
    leased.release().unwrap();
    drop(leased);
    fs::set_permissions(archive.path(), fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        administrator.inspect_media_archive(
            &mut owner,
            &archive.path(),
            &hash,
            Vec::new(),
            &control
        ),
        Err("user_media_archive_permissions")
    );
    fs::set_permissions(archive.path(), fs::Permissions::from_mode(0o600)).unwrap();
    administrator = admin.login();
    let other = Directory::new();
    let mut foreign = other.init(&control);
    assert_eq!(
        administrator.inspect_media_archive(
            &mut foreign,
            &archive.path(),
            &hash,
            Vec::new(),
            &control
        ),
        Err("user_media_archive_mismatch")
    );
    foreign.close().unwrap();
    administrator = admin.login();
    let other = Directory::new();
    let mut foreign = UserDirectory::prepare_initialization(
        &other.path(),
        DEPLOYMENT,
        UserDirectoryKey::new(Zeroizing::new([8; 32])).unwrap(),
        &control,
    )
    .unwrap()
    .commit()
    .unwrap();
    assert_eq!(
        administrator.inspect_media_archive(
            &mut foreign,
            &archive.path(),
            &hash,
            Vec::new(),
            &control
        ),
        Err("user_media_archive_authentication")
    );
    foreign.close().unwrap();
    administrator = admin.login();
    assert_eq!(fs::read(directory.path()).unwrap(), before);
    assert_eq!(fs::read(archive.path()).unwrap(), retained);
    assert_eq!(
        inspect(
            &mut administrator,
            &mut owner,
            &archive.path(),
            &hash,
            &control
        )["revision"],
        "2"
    );
    owner.close().unwrap();
    administrator.logout();
}

#[test]
fn replacing_archive_before_commit_retires_owner_preserves_old_directory_and_allows_explicit_recovery()
 {
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let (directory, mut owner, _, _) = fixture(&control);
    fill(&mut owner, 1);
    let admin = Admin::new(DEPLOYMENT);
    let mut administrator = admin.login();
    let archive = Directory::new();
    let before = fs::read(directory.path()).unwrap();
    let old_hash = owner.selection().unwrap().record_hash().to_owned();
    let prepared = administrator
        .prepare_media_archive(&mut owner, &archive.path(), &control)
        .unwrap();
    let candidate = prepared.candidate().record_hash().to_owned();
    let retained = fs::read(archive.path()).unwrap();
    fs::rename(archive.path(), archive.0.join("retained.enc")).unwrap();
    fs::write(archive.path(), &retained).unwrap();
    fs::set_permissions(archive.path(), fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        prepared.commit(&candidate).err(),
        Some("user_media_archive_source_changed")
    );
    assert!(owner.0.is_none());
    assert_eq!(fs::read(directory.path()).unwrap(), before);
    administrator = admin.login();
    let mut owner = directory.open(&old_hash, &control);
    let prepared = administrator
        .prepare_media_archive(&mut owner, &archive.path(), &control)
        .unwrap();
    let hash = prepared.candidate().record_hash().to_owned();
    prepared.commit(&hash).unwrap();
    assert!(owner.active().unwrap().permissions.is_empty());
    owner.close().unwrap();
    administrator.logout();
}
