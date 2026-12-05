//! Same owners from authenticated administrator through email proof to removal.
use super::*;

#[test]
fn administrator_initialization_requires_exact_confirmation_and_current_source() {
    let directory = Directory::new();
    let admin = Admin::new(DEPLOYMENT);
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut session = admin.login();
    let prepared = session
        .prepare_user_directory(&directory.path(), key(), &control)
        .unwrap();
    assert_eq!(prepared.selection().revision(), 0);
    assert_eq!(
        prepared.commit(OTHER).err(),
        Some("user_directory_confirmation")
    );
    assert!(!directory.path().exists());
    let prepared = session
        .prepare_user_directory(&directory.path(), key(), &control)
        .unwrap();
    let hash = prepared.selection().record_hash().to_string();
    fs::set_permissions(admin.directory.path(), fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(prepared.commit(&hash).err(), Some("account_permissions"));
    assert!(!directory.path().exists());
    fs::set_permissions(admin.directory.path(), fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        session
            .prepare_user_directory(&directory.path(), key(), &control)
            .err()
            .unwrap(),
        "account_session_closed"
    );
    session.logout();
    let mut session = admin.login();
    let prepared = session
        .prepare_user_directory(&directory.path(), key(), &control)
        .unwrap();
    let hash = prepared.selection().record_hash().to_string();
    let owner = prepared.commit(&hash).unwrap();
    assert_eq!(owner.selection().unwrap().record_hash(), hash);
    owner.close().unwrap();
    let owner = directory.open(&hash, &control);
    owner.close().unwrap();
    session.logout();
}

#[test]
fn administrator_email_activation_disablement_and_reopen_preserve_each_authority() {
    let directory = Directory::new();
    let admin = Admin::new(DEPLOYMENT);
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut session = admin.login();
    let prepared = session
        .prepare_user_directory(&directory.path(), key(), &control)
        .unwrap();
    let initial = prepared.selection().record_hash().to_string();
    let mut owner = prepared.commit(&initial).unwrap();
    let mut mail = Mail::new();
    let recipient = secret("managed@example.test");
    let issued = session
        .issue_registration(&mut mail.owner, recipient.clone(), &mail.mailer, &control)
        .unwrap();
    assert!(issued.submission.is_ok());
    let proof = mail
        .owner
        .verify(
            issued.id,
            recipient,
            mail.code.lock().unwrap().clone(),
            &control,
        )
        .unwrap();
    let prepared = session
        .prepare_user_activation(&mut owner, proof, &control)
        .unwrap();
    assert_eq!(prepared.candidate().role(), "user");
    let hash = prepared.candidate().selection().record_hash().to_string();
    let user = prepared.commit(&hash).unwrap();
    let id = user.id().to_string();
    let mut delivery = Zeroizing::new(Vec::new());
    session
        .deliver_user_credentials(&mut owner, user, &mut *delivery, &control)
        .unwrap();
    let delivered: serde_json::Value = serde_json::from_slice(&delivery).unwrap();
    let mut login = owner
        .login(
            &id,
            delivered["password"].as_str().unwrap(),
            Instant::now(),
            &control,
        )
        .unwrap();
    assert_eq!(whoami(&mut owner, &mut login, &control).unwrap(), id);
    let prepared = session
        .prepare_user_disablement(&mut owner, &id, &control)
        .unwrap();
    let hash = prepared.candidate().record_hash().to_string();
    assert_eq!(prepared.commit(&hash).unwrap().revision(), 2);
    assert_eq!(
        whoami(&mut owner, &mut login, &control).err(),
        Some("account_session_revoked")
    );
    owner.close().unwrap();
    let mut owner = directory.open(&hash, &control);
    assert_eq!(
        owner
            .login(
                &id,
                delivered["password"].as_str().unwrap(),
                Instant::now(),
                &control
            )
            .err(),
        Some("account_unauthorized")
    );
    let fresh = session
        .prepare_user_activation(
            &mut owner,
            mail.proof("next@example.test", &control),
            &control,
        )
        .unwrap();
    let hash = fresh.candidate().selection().record_hash().to_string();
    fresh.commit(&hash).unwrap();
    assert_eq!(owner.selection().unwrap().revision(), 3);
    owner.close().unwrap();
    session.logout();
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 2);
}

#[test]
fn revocation_during_credential_delivery_is_unknown_and_retires_the_original_owner() {
    struct Revoke<'a> {
        admin: &'a Path,
        bytes: Vec<u8>,
    }
    impl Write for Revoke<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.bytes.extend_from_slice(bytes);
            fs::set_permissions(self.admin, fs::Permissions::from_mode(0o644))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let admin = Admin::new(DEPLOYMENT);
    let mut session = admin.login();
    let mut mail = Mail::new();
    let prepared = session
        .prepare_user_activation(
            &mut owner,
            mail.proof("delivery@example.test", &control),
            &control,
        )
        .unwrap();
    let hash = prepared.candidate().selection().record_hash().to_string();
    let activated = prepared.commit(&hash).unwrap();
    let mut output = Revoke {
        admin: &admin.directory.path(),
        bytes: Vec::new(),
    };
    assert_eq!(
        session.deliver_user_credentials(&mut owner, activated, &mut output, &control),
        Err("user_activation_unknown")
    );
    assert!(owner.selection().is_err());
    owner.close().unwrap();
    let mut owner = directory.open(&hash, &control);
    let delivered: serde_json::Value = serde_json::from_slice(&output.bytes).unwrap();
    let mut login = owner
        .login(
            delivered["id"].as_str().unwrap(),
            delivered["password"].as_str().unwrap(),
            Instant::now(),
            &control,
        )
        .unwrap();
    assert!(whoami(&mut owner, &mut login, &control).is_ok());
    login.logout();
    owner.close().unwrap();
    session.logout();
}

#[test]
fn activation_rejects_wrong_confirmation_deployment_and_revoked_administrator() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let initial = owner.selection().unwrap().record_hash().to_string();
    let original = fs::read(directory.path()).unwrap();
    let mut mail = Mail::new();
    let other = Admin::new(OTHER);
    let mut wrong = other.login();
    assert_eq!(
        wrong
            .prepare_user_activation(
                &mut owner,
                mail.proof("cross@example.test", &control),
                &control
            )
            .err()
            .unwrap(),
        "user_directory_deployment_invalid"
    );
    wrong.logout();
    let admin = Admin::new(DEPLOYMENT);
    let mut session = admin.login();
    let prepared = session
        .prepare_user_activation(
            &mut owner,
            mail.proof("unconfirmed@example.test", &control),
            &control,
        )
        .unwrap();
    assert_eq!(
        prepared.commit(OTHER).err(),
        Some("user_directory_confirmation")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    let prepared = session
        .prepare_user_activation(
            &mut owner,
            mail.proof("revoked@example.test", &control),
            &control,
        )
        .unwrap();
    let hash = prepared.candidate().selection().record_hash().to_string();
    fs::set_permissions(admin.directory.path(), fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(prepared.commit(&hash).err(), Some("account_permissions"));
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    assert!(owner.selection().is_err());
    // Explicit retirement released the original lease; a fresh owner recovers
    // with the independently retained original selection, never the disk hash.
    owner.close().unwrap();
    let owner = directory.open(&initial, &control);
    owner.close().unwrap();
    session.logout();
}

#[test]
fn administrator_limits_keep_attempts_revoke_old_sessions_and_survive_reopen() {
    let directory = Directory::new();
    let admin = Admin::new(DEPLOYMENT);
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "limits@example.test",
        &control,
    );
    let hash = owner.selection().unwrap().record_hash;
    let mut old_session = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    let mut session = admin.login();
    let limits = UserLimits {
        login_attempts: 1,
        login_window_seconds: 300,
        session_lifetime_seconds: 60,
    };
    let before = fs::read(super::budget::budget_path(&directory)).unwrap();
    let candidate = session
        .prepare_user_limits(&mut owner, limits, &control)
        .unwrap();
    assert_eq!(candidate.commit(OTHER), Err("user_limits_confirmation"));
    assert_eq!(
        fs::read(super::budget::budget_path(&directory)).unwrap(),
        before
    );
    let candidate = session
        .prepare_user_limits(&mut owner, limits, &control)
        .unwrap();
    let candidate_hash = candidate.record_hash().to_owned();
    candidate.commit(&candidate_hash).unwrap();
    assert_eq!(session.user_limits(&mut owner, &control).unwrap(), limits);
    assert_eq!(
        owner.login(&id, &password, Instant::now(), &control).err(),
        Some("user_login_rate_limited")
    );
    assert_eq!(
        whoami(&mut owner, &mut old_session, &control).err(),
        Some("account_session_revoked")
    );
    owner.close().unwrap();
    let mut owner = directory.open(&hash, &control);
    assert_eq!(session.user_limits(&mut owner, &control).unwrap(), limits);
    assert_eq!(
        owner.login(&id, &password, Instant::now(), &control).err(),
        Some("user_login_rate_limited")
    );
    let limits = UserLimits {
        login_attempts: 8,
        ..limits
    };
    let candidate = session
        .prepare_user_limits(&mut owner, limits, &control)
        .unwrap();
    let confirmed = candidate.record_hash().to_owned();
    candidate.commit(&confirmed).unwrap();
    let started = Instant::now();
    let logged_in = owner.login(&id, &password, started, &control).unwrap();
    assert_eq!(logged_in.expires(), started + Duration::from_secs(60));
    logged_in.logout();
    owner.close().unwrap();
    session.logout();
}

#[test]
fn limits_candidate_cannot_publish_after_administrator_revocation_or_for_another_deployment() {
    let directory = Directory::new();
    let admin = Admin::new(DEPLOYMENT);
    let foreign = Admin::new(OTHER);
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let hash = owner.selection().unwrap().record_hash;
    let original = fs::read(super::budget::budget_path(&directory)).unwrap();
    let mut administrator = foreign.login();
    assert_eq!(
        administrator
            .prepare_user_limits(&mut owner, UserLimits::default(), &control)
            .err(),
        Some("user_directory_deployment_invalid")
    );
    let mut owner = directory.open(&hash, &control);
    let mut administrator = admin.login();
    let candidate = administrator
        .prepare_user_limits(
            &mut owner,
            UserLimits {
                login_attempts: 1,
                ..UserLimits::default()
            },
            &control,
        )
        .unwrap();
    let candidate_hash = candidate.record_hash().to_owned();
    fs::set_permissions(admin.directory.path(), fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        candidate.commit(&candidate_hash),
        Err("account_permissions")
    );
    assert_eq!(
        fs::read(super::budget::budget_path(&directory)).unwrap(),
        original
    );
    fs::set_permissions(admin.directory.path(), fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(owner.selection().err(), Some("user_directory_retired"));
}
