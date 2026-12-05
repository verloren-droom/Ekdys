//! Actual encrypted files and the original authentication/recovery owners.
use super::*;

pub(super) fn budget_path(directory: &Directory) -> PathBuf {
    directory.path().with_file_name("users.enc.attempts.enc")
}

#[test]
fn candidate_guard_failure_keeps_durable_reservation_and_requires_explicit_reopen() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let hash = owner.selection().unwrap().record_hash;
    let before = fs::read(budget_path(&directory)).unwrap();
    let calls = std::cell::Cell::new(0);
    let active = owner.0.as_mut().unwrap();
    let guard = || {
        calls.set(calls.get() + 1);
        // Initial source checks run twice; refuse after candidate fsync and
        // before replacement. No production fault hook or skipped sync.
        if calls.get() >= 3 {
            Err("synthetic_current_revoked")
        } else {
            Ok(())
        }
    };
    let result = (|| {
        let (next, ciphertext) =
            active
                .budget
                .prepare_charge(&active.key, &active.deployment, &guard)?;
        active.budget.publish(next, ciphertext, &guard)
    })();
    assert_eq!(result, Err("user_login_budget_unknown"));
    assert_eq!(
        owner.retire_on_failure(result),
        Err("user_login_budget_unknown")
    );
    assert_eq!(owner.selection().err(), Some("user_directory_retired"));
    assert_eq!(fs::read(budget_path(&directory)).unwrap(), before);
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 2);
    let mut owner = directory.open(&hash, &control);
    assert_eq!(
        owner
            .login(
                "user:01010101010101010101010101010101",
                "invalid",
                Instant::now(),
                &control
            )
            .err(),
        Some("account_unauthorized")
    );
    assert_ne!(fs::read(budget_path(&directory)).unwrap(), before);
    owner.close().unwrap();
}

#[test]
fn old_v3_directory_is_rejected_without_creating_attempts() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut plaintext = Zeroizing::new(vec![0; 43_024]);
    plaintext[0] = 3;
    let mut envelope = vec![0; 43_072];
    key()
        .0
        .seal_payload(
            b"Ekdys ordinary account directory\0\x03",
            &parse_hex::<32>(DEPLOYMENT).unwrap(),
            &mut plaintext,
            &mut envelope,
        )
        .unwrap();
    let ciphertext = encode_hex(&envelope);
    Target::open(&directory.path(), Role::UserDirectory)
        .unwrap()
        .create_checked(ciphertext.as_bytes(), &|| Ok(()))
        .unwrap_err();
    // Direct fixture publication intentionally bypasses only the new length
    // policy, in order to verify rejection of an authentic old envelope.
    fs::write(directory.path(), &ciphertext).unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        UserDirectory::open(
            &directory.path(),
            DEPLOYMENT,
            &record_hash(&ciphertext),
            key(),
            &control
        )
        .err(),
        Some("user_directory_invalid")
    );
    assert_eq!(fs::read_to_string(directory.path()).unwrap(), ciphertext);
    assert!(!budget_path(&directory).exists());
}

#[test]
fn reopen_keeps_attempts_and_does_not_change_account_selection_or_live_session() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "persistent@example.test",
        &control,
    );
    let original = fs::read(directory.path()).unwrap();
    let hash = owner.selection().unwrap().record_hash;
    for _ in 0..7 {
        assert_eq!(
            owner.login(&id, "invalid", Instant::now(), &control).err(),
            Some("account_unauthorized")
        );
        owner.close().unwrap();
        owner = directory.open(&hash, &control);
    }
    let mut session = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    assert_eq!(
        owner.login(&id, &password, Instant::now(), &control).err(),
        Some("user_login_rate_limited")
    );
    assert_eq!(whoami(&mut owner, &mut session, &control).unwrap(), id);
    session.logout();
    owner.close().unwrap();
    let mut owner = directory.open(&hash, &control);
    assert_eq!(
        owner.login(&id, &password, Instant::now(), &control).err(),
        Some("user_login_rate_limited")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    let encrypted = fs::read(budget_path(&directory)).unwrap();
    assert_eq!(encrypted.len(), super::super::budget::CIPHERTEXT_CHARS);
    assert_eq!(
        fs::metadata(budget_path(&directory)).unwrap().mode() & 0o777,
        0o600
    );
    assert!(
        !encrypted
            .windows(password.len())
            .any(|v| v == password.as_bytes())
    );
    owner.close().unwrap();
}

#[test]
fn missing_corrupt_replaced_or_foreign_budget_never_reinitializes_or_revives_owner() {
    let directory = Directory::new();
    let foreign = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let hash = owner.selection().unwrap().record_hash;
    foreign.init(&control).close().unwrap();
    let path = budget_path(&directory);
    let original = fs::read(&path).unwrap();
    let saved = directory.0.join("saved.enc");
    fs::rename(&path, &saved).unwrap();
    assert!(owner.require_current(&control).is_err());
    fs::rename(&saved, &path).unwrap();
    assert_eq!(
        owner.require_current(&control),
        Err("user_directory_retired")
    );
    owner.close().unwrap();
    for bytes in [
        vec![],
        vec![b'0'; 352],
        fs::read(budget_path(&foreign)).unwrap(),
    ] {
        fs::write(&path, &bytes).unwrap();
        assert!(
            UserDirectory::open(&directory.path(), DEPLOYMENT, &hash, key(), &control).is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    fs::write(&path, &original).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        UserDirectory::open(&directory.path(), DEPLOYMENT, &hash, key(), &control).err(),
        Some("account_permissions")
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::rename(&path, &saved).unwrap();
    assert!(UserDirectory::open(&directory.path(), DEPLOYMENT, &hash, key(), &control).is_err());
    assert!(!path.exists());
    std::os::unix::fs::symlink(&saved, &path).unwrap();
    assert!(UserDirectory::open(&directory.path(), DEPLOYMENT, &hash, key(), &control).is_err());
    fs::remove_file(&path).unwrap();
    fs::rename(&saved, &path).unwrap();
    directory.open(&hash, &control).close().unwrap();
}

#[test]
fn only_current_same_deployment_administrator_can_finish_selected_empty_directory() {
    let directory = Directory::new();
    let admin = Admin::new(DEPLOYMENT);
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let owner = directory.init(&control);
    let hash = owner.selection().unwrap().record_hash;
    owner.close().unwrap();
    fs::remove_file(budget_path(&directory)).unwrap();
    let wrong_admin = Admin::new(OTHER);
    let mut wrong = wrong_admin.login();
    assert!(
        wrong
            .finish_user_initialization(&directory.path(), &hash, key(), &control)
            .is_err()
    );
    assert!(!budget_path(&directory).exists());
    wrong.logout();
    let mut session = admin.login();
    assert_eq!(
        session
            .finish_user_initialization(&directory.path(), OTHER, key(), &control)
            .err(),
        Some("user_directory_hash_mismatch")
    );
    session.logout();
    let mut session = admin.login();
    let owner = session
        .finish_user_initialization(&directory.path(), &hash, key(), &control)
        .unwrap();
    owner.close().unwrap();
    let initial_budget = fs::read(budget_path(&directory)).unwrap();
    let mut owner = session
        .finish_user_initialization(&directory.path(), &hash, key(), &control)
        .unwrap();
    assert_eq!(fs::read(budget_path(&directory)).unwrap(), initial_budget);
    assert_eq!(
        owner
            .login(
                "user:01010101010101010101010101010101",
                "invalid",
                Instant::now(),
                &control
            )
            .err(),
        Some("account_unauthorized")
    );
    owner.close().unwrap();
    assert_eq!(
        session
            .finish_user_initialization(&directory.path(), &hash, key(), &control)
            .err(),
        Some("user_login_budget_not_initial")
    );
    session.logout();
    let mut session = admin.login();
    let mut owner = directory.open(&hash, &control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "resumed@example.test",
        &control,
    );
    let active_hash = owner.selection().unwrap().record_hash;
    owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap()
        .logout();
    owner.close().unwrap();
    fs::remove_file(budget_path(&directory)).unwrap();
    assert_eq!(
        session
            .finish_user_initialization(&directory.path(), &active_hash, key(), &control)
            .err(),
        Some("user_directory_not_initial")
    );
    assert!(!budget_path(&directory).exists());
    session.logout();
}

#[test]
#[ignore = "real 60s clock window; mandatory explicit account supplement after original native plan"]
fn real_window_expiry_retains_eight_reservations_across_reopen_then_allows_new_login() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "real-window@example.test",
        &control,
    );
    let original = fs::read(directory.path()).unwrap();
    let hash = owner.selection().unwrap().record_hash;
    for _ in 0..8 {
        owner
            .login(&id, &password, Instant::now(), &control)
            .unwrap()
            .logout();
    }
    owner.close().unwrap();
    let mut owner = directory.open(&hash, &control);
    assert_eq!(
        owner.login(&id, &password, Instant::now(), &control).err(),
        Some("user_login_rate_limited")
    );
    owner.close().unwrap();
    std::thread::sleep(Duration::from_secs(60));
    // A new operation, not a refreshed login deadline or cleared ledger.
    let control = MailControl::new(Instant::now() + Duration::from_secs(15), &cancel);
    let mut owner = directory.open(&hash, &control);
    let mut session = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    assert_eq!(whoami(&mut owner, &mut session, &control).unwrap(), id);
    session.logout();
    owner.close().unwrap();
    assert_eq!(fs::read(directory.path()).unwrap(), original);
}
