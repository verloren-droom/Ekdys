use super::*;
mod current;
mod email;
#[cfg(feature = "sqlcipher")]
#[path = "../../../../../plugins/chat-ts/test/rust/account.rs"]
mod plugin_application;
mod remote_email;
use crate::accounts::{
    mail::{MailMessage, MailTransport, SubmissionError, VerificationMailer},
    verification::EmailChallenges,
};
use std::{
    fs::{self, DirBuilder},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const DEPLOYMENT: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const OTHER: &str = "2222222222222222222222222222222222222222222222222222222222222222";
fn key() -> UserDirectoryKey {
    UserDirectoryKey::new(Zeroizing::new([7; 32])).unwrap()
}
fn secret(value: &str) -> Zeroizing<String> {
    Zeroizing::new(value.into())
}
pub(super) struct Directory(PathBuf);
impl Directory {
    pub(super) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "ekdys-users-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
    fn path(&self) -> PathBuf {
        self.0.join("users.enc")
    }
    pub(super) fn init(&self, control: &MailControl<'_>) -> UserDirectory {
        UserDirectory::prepare_initialization(&self.path(), DEPLOYMENT, key(), control)
            .unwrap()
            .commit()
            .unwrap()
    }
    pub(super) fn open(&self, hash: &str, control: &MailControl<'_>) -> UserDirectory {
        UserDirectory::open(&self.path(), DEPLOYMENT, hash, key(), control).unwrap()
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let result = fs::remove_dir_all(&self.0);
        if !std::thread::panicking() {
            result.unwrap();
        }
    }
}
struct Transport(Arc<Mutex<Zeroizing<String>>>);
impl MailTransport for Transport {
    fn challenge_limits(
        &self,
    ) -> Result<crate::accounts::mail::configuration::MailLimits, &'static str> {
        Ok(crate::accounts::mail::configuration::MailLimits::default())
    }
    // This synthetic adapter opts into challenge tests only. Production uses
    // the selected configuration's encrypted ledger, tested separately.
    fn verification_mailbox(
        &self,
        _: &[u8; 32],
        _: &str,
        control: &MailControl<'_>,
    ) -> Result<Zeroizing<[u8; 32]>, &'static str> {
        control.check().map_err(|_| "synthetic_control")?;
        Ok(Zeroizing::new([1; 32]))
    }
    fn reserve_verification(
        &self,
        _: &[u8; 32],
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        control.check().map_err(|_| "synthetic_control")
    }

    fn submit(
        &self,
        message: MailMessage<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), SubmissionError> {
        control.check().unwrap();
        *self.0.lock().unwrap() = secret(
            message
                .text()
                .strip_prefix("邮箱注册验证码：")
                .unwrap()
                .split_once('\n')
                .unwrap()
                .0,
        );
        Ok(())
    }
}
pub(super) struct Mail {
    owner: EmailChallenges,
    mailer: VerificationMailer,
    code: Arc<Mutex<Zeroizing<String>>>,
}
impl Mail {
    pub(super) fn new() -> Self {
        let code = Arc::new(Mutex::new(secret("")));
        Self {
            owner: EmailChallenges::new(DEPLOYMENT).unwrap(),
            mailer: VerificationMailer::with_transport(Transport(code.clone())),
            code,
        }
    }
    fn proof(&mut self, email: &str, control: &MailControl<'_>) -> VerifiedRegistration {
        let challenge = self
            .owner
            .issue(secret(email), &self.mailer, control)
            .unwrap();
        assert!(challenge.submission.is_ok());
        self.owner
            .verify(
                challenge.id,
                secret(email),
                self.code.lock().unwrap().clone(),
                control,
            )
            .unwrap()
    }
}
pub(super) fn control(cancel: &AtomicBool) -> MailControl<'_> {
    MailControl::new(Instant::now() + Duration::from_secs(30), cancel)
}

#[test]
fn mail_to_activation_is_encrypted_fixed_role_unique_and_survives_reopen() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let initial = owner.selection().unwrap().record_hash;
    assert_eq!(
        UserDirectory::open(&directory.path(), DEPLOYMENT, &initial, key(), &control).err(),
        Some("account_busy")
    );
    let mut mail = Mail::new();
    let prepared = owner
        .prepare_activation(mail.proof("Case+tag@EXAMPLE.test", &control), &control)
        .unwrap();
    let expected = prepared.candidate().selection.record_hash.clone();
    let id = prepared.candidate().id.clone();
    assert_eq!(
        record_hash(&fs::read_to_string(directory.path()).unwrap()),
        initial
    );
    let activated = prepared.commit().unwrap();
    assert_eq!(activated.id(), id);
    assert_eq!(activated.role(), "user");
    assert_eq!(activated.selection().revision(), 1);
    let mut public = Vec::new();
    activated.deliver_credentials(&mut public).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&public).unwrap();
    assert_eq!(json["role"], "user");
    assert_eq!(json["id"], id);
    assert!(!String::from_utf8(public).unwrap().contains("Case+tag"));
    let ciphertext = fs::read_to_string(directory.path()).unwrap();
    assert_eq!(ciphertext.len(), CIPHERTEXT_CHARS);
    assert!(
        ciphertext
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
    assert_eq!(
        fs::metadata(directory.path()).unwrap().mode() & 0o777,
        0o600
    );
    assert!(!ciphertext.contains("Case+tag"));
    drop(owner);
    let mut owner = directory.open(&expected, &control);
    let state = owner.active().unwrap();
    assert_eq!(state.users[0].email.as_str(), "Case+tag@example.test");
    assert_eq!(format!("user:{}", encode_hex(&state.users[0].id)), id);
    // Another process lifecycle can prove the same mailbox; directory uniqueness still rejects it.
    let mut wrong_mail = Mail::new();
    wrong_mail.owner = EmailChallenges::new(OTHER).unwrap();
    assert_eq!(
        owner
            .prepare_activation(wrong_mail.proof("wrong@example.test", &control), &control)
            .err(),
        Some("user_directory_proof_rejected")
    );
    let mut later_mail = Mail::new();
    assert_eq!(
        owner
            .prepare_activation(
                later_mail.proof("Case+tag@example.TEST", &control),
                &control
            )
            .err(),
        Some("user_directory_duplicate")
    );
    owner
        .prepare_activation(mail.proof("case+tag@example.test", &control), &control)
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(owner.selection().unwrap().revision(), 2);
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 2);
}

#[test]
fn independent_root_deployment_selection_and_tampering_never_reinitialize() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let owner = directory.init(&control);
    let hash = owner.selection().unwrap().record_hash;
    drop(owner);
    let original = fs::read(directory.path()).unwrap();
    assert_eq!(
        UserDirectoryKey::new(Zeroizing::new([0; 32])).err(),
        Some("user_directory_key_invalid")
    );
    assert_eq!(
        UserDirectory::open(&directory.path(), OTHER, &hash, key(), &control).err(),
        Some("user_directory_authentication")
    );
    assert_eq!(
        UserDirectory::open(&directory.path(), DEPLOYMENT, OTHER, key(), &control).err(),
        Some("user_directory_hash_mismatch")
    );
    assert_eq!(
        UserDirectory::open(
            &directory.path(),
            DEPLOYMENT,
            &hash,
            UserDirectoryKey::new(Zeroizing::new([8; 32])).unwrap(),
            &control
        )
        .err(),
        Some("user_directory_authentication")
    );
    assert_eq!(
        UserDirectory::prepare_initialization(&directory.path(), DEPLOYMENT, key(), &control).err(),
        Some("account_exists")
    );
    let mut damaged = original.clone();
    damaged[80] = if damaged[80] == b'0' { b'1' } else { b'0' };
    fs::write(directory.path(), &damaged).unwrap();
    let selected = record_hash(std::str::from_utf8(&damaged).unwrap());
    assert_eq!(
        UserDirectory::open(&directory.path(), DEPLOYMENT, &selected, key(), &control).err(),
        Some("user_directory_authentication")
    );
    assert_eq!(fs::read(directory.path()).unwrap(), damaged);
    fs::write(directory.path(), &original).unwrap();
    directory.open(&hash, &control);
}

#[test]
fn dropped_preparation_cancelled_commit_retirement_and_new_proof_recover() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let original = owner.selection().unwrap().record_hash;
    let mut mail = Mail::new();
    drop(
        owner
            .prepare_activation(mail.proof("dropped@example.test", &control), &control)
            .unwrap(),
    );
    assert_eq!(owner.selection().unwrap().record_hash(), original);
    let prepared = owner
        .prepare_activation(mail.proof("cancelled@example.test", &control), &control)
        .unwrap();
    cancel.store(true, Ordering::Release);
    assert_eq!(
        prepared.commit().err(),
        Some("user_directory_proof_rejected")
    );
    assert_eq!(owner.selection().err(), Some("user_directory_retired"));
    assert_eq!(
        record_hash(&fs::read_to_string(directory.path()).unwrap()),
        original
    );
    cancel.store(false, Ordering::Release);
    let mut reopened = directory.open(&original, &control);
    reopened
        .prepare_activation(mail.proof("fresh@example.test", &control), &control)
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 2);
}

#[test]
fn a_stale_registration_candidate_cannot_replace_a_newer_directory() {
    let directory = Directory::new();
    let cancelled = AtomicBool::new(false);
    let control = control(&cancelled);
    let mut owner = directory.init(&control);
    let mut mail = Mail::new();
    let older = owner
        .prepare_registration(mail.proof("older@example.test", &control), &control)
        .unwrap();
    let newer = owner
        .prepare_registration(mail.proof("newer@example.test", &control), &control)
        .unwrap()
        .commit(&mut owner, &control, &|| Ok(()), || {})
        .unwrap();
    assert_eq!(
        older
            .commit(&mut owner, &control, &|| Ok(()), || panic!(
                "stale submission"
            ))
            .err(),
        Some("user_directory_candidate_stale")
    );
    assert_eq!(
        owner.selection().unwrap().record_hash(),
        newer.selection().record_hash()
    );
    assert_eq!(owner.active().unwrap().users.len(), 1);
    owner.close().unwrap();
}

#[test]
fn final_source_identity_and_permissions_are_rechecked_then_lease_recovers() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let original = owner.selection().unwrap().record_hash;
    let mut mail = Mail::new();
    let prepared = owner
        .prepare_activation(mail.proof("changed@example.test", &control), &control)
        .unwrap();
    let replacement = directory.0.join("replacement.enc");
    fs::copy(directory.path(), &replacement).unwrap();
    fs::rename(&replacement, directory.path()).unwrap();
    assert_eq!(prepared.commit().err(), Some("account_source_changed"));
    assert!(owner.0.is_none());
    assert_eq!(
        record_hash(&fs::read_to_string(directory.path()).unwrap()),
        original
    );
    let mut owner = directory.open(&original, &control);
    let prepared = owner
        .prepare_activation(mail.proof("permissions@example.test", &control), &control)
        .unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(prepared.commit().err(), Some("account_permissions"));
    assert!(owner.0.is_none());
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o600)).unwrap();
    let mut owner = directory.open(&original, &control);
    owner
        .prepare_activation(mail.proof("recovered@example.test", &control), &control)
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 2);
}

#[test]
fn activation_output_loss_reconciles_candidate_and_cannot_replay_or_elevate() {
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
    }
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let mut mail = Mail::new();
    let prepared = owner
        .prepare_activation(mail.proof("lost@example.test", &control), &control)
        .unwrap();
    let candidate = prepared.candidate().selection.record_hash.clone();
    assert_eq!(
        prepared.commit().unwrap().deliver_credentials(Broken),
        Err("user_activation_unknown")
    );
    drop(owner);
    let mut owner = directory.open(&candidate, &control);
    let mut new_mail = Mail::new();
    assert_eq!(
        owner
            .prepare_activation(new_mail.proof("lost@example.test", &control), &control)
            .err(),
        Some("user_directory_duplicate")
    );
    assert_eq!(
        owner
            .prepare_activation(new_mail.proof("legal@example.test", &control), &control)
            .unwrap()
            .commit()
            .unwrap()
            .role(),
        "user"
    );
}

#[test]
fn full_authenticated_directory_and_invalid_authenticated_structures_are_bounded() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let users = (1..=CAPACITY)
        .map(|n| User {
            id: [n as u8; 16],
            email: secret(&format!("user{n}@example.test")),
            enabled: true,
            device_generation: 0,
            devices: Vec::new(),
            material: Zeroizing::new([3; 64]),
        })
        .collect::<Vec<_>>();
    let deployment = parse_hex(DEPLOYMENT).unwrap();
    let ciphertext = seal(
        &key(),
        &deployment,
        &DirectoryHistory::new([3; 32]),
        &users,
        &[],
        Edit::None,
        CAPACITY as u64,
    )
    .unwrap();
    let target = Target::open(&directory.path(), Role::UserDirectory).unwrap();
    target.create(ciphertext.as_bytes()).unwrap();
    super::budget::Budget::create(
        &directory.path(),
        &target,
        &key(),
        &deployment,
        &[3; 32],
        &|| Ok(()),
    )
    .unwrap();
    drop(target);
    let mut owner = directory.open(&record_hash(&ciphertext), &control);
    let mut mail = Mail::new();
    assert_eq!(
        owner
            .prepare_activation(mail.proof("overflow@example.test", &control), &control)
            .err(),
        Some("user_directory_full")
    );
    assert_eq!(owner.selection().unwrap().revision(), CAPACITY as u64);
    drop(owner);
    // Independently authenticate malformed version/count/revision/padding/row data.
    let envelope: [u8; ENVELOPE_BYTES] = parse_hex(&ciphertext).unwrap();
    let mut buffer = Zeroizing::new(vec![0; ENVELOPE_BYTES - 32]);
    let directory_key = key();
    let decoded = directory_key
        .0
        .open_payload(DOMAIN, &deployment, &envelope, &mut buffer)
        .unwrap();
    let plaintext = Zeroizing::new(decoded.to_vec());
    for (offset, byte) in [
        (0, 0),
        (0, 5),
        (48, 1),
        (87, 1),
        (1, 65),
        (9, 0),
        (10, 1),
        (HEADER + 16, 1),
        (HEADER + ROW - 1, 1),
        (HEADER + 272, 0),
        (HEADER + 273, 2),
        (HEADER + 18 + 6, b'E'),
    ] {
        let mut invalid = plaintext.clone();
        invalid[offset] = byte;
        let mut envelope = vec![0; ENVELOPE_BYTES];
        directory_key
            .0
            .seal_payload(DOMAIN, &deployment, &mut invalid, &mut envelope)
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
            Some("user_directory_invalid"),
            "offset {offset}"
        );
    }
    fs::write(directory.path(), &ciphertext).unwrap();
    directory.open(&record_hash(&ciphertext), &control);
}

#[test]
fn initialization_retains_original_control_and_never_overwrites_or_publishes_on_cancel() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let prepared =
        UserDirectory::prepare_initialization(&directory.path(), DEPLOYMENT, key(), &control)
            .unwrap();
    let hash = prepared.selection().record_hash.clone();
    cancel.store(true, Ordering::Release);
    assert_eq!(
        prepared.commit().err(),
        Some("user_directory_cancelled_or_expired")
    );
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 0);
    cancel.store(false, Ordering::Release);
    let prepared =
        UserDirectory::prepare_initialization(&directory.path(), DEPLOYMENT, key(), &control)
            .unwrap();
    assert_ne!(prepared.selection().record_hash(), hash);
    let owner = prepared.commit().unwrap();
    let original = owner.selection().unwrap().record_hash;
    drop(owner);
    directory.open(&original, &control);
}

pub(super) fn activate(
    owner: &mut UserDirectory,
    mail: &mut Mail,
    email: &str,
    control: &MailControl<'_>,
) -> (String, Zeroizing<String>) {
    let activated = owner
        .prepare_activation(mail.proof(email, control), control)
        .unwrap()
        .commit()
        .unwrap();
    let id = activated.id().to_string();
    let mut secret = Zeroizing::new(Vec::new());
    activated.deliver_credentials(&mut *secret).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&secret).unwrap();
    (
        id,
        Zeroizing::new(json["password"].as_str().unwrap().into()),
    )
}
struct Admin {
    directory: Directory,
    hash: String,
    password: Zeroizing<String>,
    deployment: String,
}
impl Admin {
    fn new(deployment: &str) -> Self {
        use crate::accounts::{AccountKey, AdministratorPlan, ENROLLMENT_DOMAIN, RecoveryKey};
        use ring::signature::{Ed25519KeyPair, KeyPair};
        let directory = Directory::new();
        let pair = Ed25519KeyPair::from_seed_unchecked(&[17; 32]).unwrap();
        let mut message = ENROLLMENT_DOMAIN.to_vec();
        message.extend_from_slice(&parse_hex::<32>(deployment).unwrap());
        message.extend_from_slice(pair.public_key().as_ref());
        let mut encoded = Zeroizing::new(Vec::new());
        let admin = AdministratorPlan::new(deployment, None)
            .unwrap()
            .initialize(
                &directory.path(),
                AccountKey::new(Zeroizing::new([13; 32])).unwrap(),
                RecoveryKey::new(&encode_hex(pair.public_key().as_ref())).unwrap(),
                &pair.sign(&message).as_ref().try_into().unwrap(),
                &|| Ok(()),
            )
            .unwrap()
            .deliver(&mut *encoded)
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
        Self {
            directory,
            hash: admin.record_hash().into(),
            password: Zeroizing::new(json["password"].as_str().unwrap().into()),
            deployment: deployment.into(),
        }
    }
    fn login(&self) -> crate::accounts::AdministratorSession {
        use crate::accounts::{AccountKey, AdministratorPlan};
        AdministratorPlan::new(&self.deployment, Some(&self.hash))
            .unwrap()
            .login(
                &self.directory.path(),
                AccountKey::new(Zeroizing::new([13; 32])).unwrap(),
                &self.password,
                Instant::now(),
                &|| Ok(()),
            )
            .unwrap()
    }
}
fn whoami(
    owner: &mut UserDirectory,
    session: &mut UserSession,
    control: &MailControl<'_>,
) -> Result<String, &'static str> {
    owner.with_session(session, control, |identity, current| {
        current()?;
        assert_eq!(identity.role(), "user");
        Ok(identity.id().into())
    })
}

#[test]
fn verified_credentials_login_targeted_disablement_and_new_owner_recovery() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let mut mail = Mail::new();
    let (alice, password) = activate(&mut owner, &mut mail, "alice@example.test", &control);
    let mut first = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    let mut second = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    assert_eq!(
        owner
            .login(&alice, &"0".repeat(64), Instant::now(), &control)
            .err(),
        Some("account_unauthorized")
    );
    assert_eq!(
        owner
            .login(
                &format!("user:{}", "0".repeat(32)),
                &password,
                Instant::now(),
                &control
            )
            .err(),
        Some("account_unauthorized")
    );
    assert_eq!(whoami(&mut owner, &mut first, &control).unwrap(), alice);
    let (bob, bob_password) = activate(&mut owner, &mut mail, "bob@example.test", &control);
    let mut bob_session = owner
        .login(&bob, &bob_password, Instant::now(), &control)
        .unwrap();
    assert_eq!(whoami(&mut owner, &mut first, &control).unwrap(), alice);
    let admin = Admin::new(DEPLOYMENT);
    let mut administrator = admin.login();
    drop(
        administrator
            .prepare_user_disablement(&mut owner, &alice, &control)
            .unwrap(),
    );
    assert_eq!(whoami(&mut owner, &mut second, &control).unwrap(), alice);
    let prepared = administrator
        .prepare_user_disablement(&mut owner, &alice, &control)
        .unwrap();
    let hash = prepared.candidate().record_hash().to_string();
    assert_eq!(prepared.commit(&hash).unwrap().revision(), 3);
    assert_eq!(
        whoami(&mut owner, &mut first, &control).err(),
        Some("account_session_revoked")
    );
    assert_eq!(
        whoami(&mut owner, &mut first, &control).err(),
        Some("account_session_closed")
    );
    assert_eq!(
        whoami(&mut owner, &mut second, &control).err(),
        Some("account_session_revoked")
    );
    assert_eq!(
        owner
            .login(&alice, &password, Instant::now(), &control)
            .err(),
        Some("account_unauthorized")
    );
    assert_eq!(whoami(&mut owner, &mut bob_session, &control).unwrap(), bob);
    assert_eq!(
        administrator
            .prepare_user_disablement(&mut owner, &alice, &control)
            .err(),
        Some("user_directory_user_disabled")
    );
    drop(owner);
    let mut owner = directory.open(&hash, &control);
    assert_eq!(
        whoami(&mut owner, &mut bob_session, &control).err(),
        Some("account_session_revoked")
    );
    assert_eq!(
        owner
            .login(&alice, &password, Instant::now(), &control)
            .err(),
        Some("account_unauthorized")
    );
    let mut fresh = owner
        .login(&bob, &bob_password, Instant::now(), &control)
        .unwrap();
    assert_eq!(whoami(&mut owner, &mut fresh, &control).unwrap(), bob);
    fresh.logout();
    administrator.logout();
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 2);
}

#[test]
fn session_final_source_and_cancel_checks_retire_authority_without_resurrection() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let mut mail = Mail::new();
    let (id, password) = activate(&mut owner, &mut mail, "current@example.test", &control);
    let hash = owner.selection().unwrap().record_hash;
    let mut old = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    assert_eq!(
        owner.with_session(&mut old, &control, |_, current| {
            fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o644)).unwrap();
            current()
        }),
        Err("account_permissions")
    );
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o600)).unwrap();
    assert!(owner.0.is_none());
    assert_eq!(
        whoami(&mut owner, &mut old, &control).err(),
        Some("account_session_closed")
    );
    let mut owner = directory.open(&hash, &control);
    let mut fresh = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    assert_eq!(whoami(&mut owner, &mut fresh, &control).unwrap(), id);
    assert_eq!(
        owner.with_session(&mut fresh, &control, |_, _| {
            cancel.store(true, Ordering::Release);
            Ok(())
        }),
        Err("user_directory_cancelled_or_expired")
    );
    cancel.store(false, Ordering::Release);
    assert!(owner.0.is_none());
    let mut owner = directory.open(&hash, &control);
    let mut valid = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    // An expired channel closes itself; it does not retire other live sessions.
    valid.expires = Instant::now();
    assert_eq!(
        whoami(&mut owner, &mut valid, &control).err(),
        Some("account_session_expired")
    );
    let mut valid = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    assert_eq!(whoami(&mut owner, &mut valid, &control).unwrap(), id);
    // A later authority failure must not rewrite an already-unknown commit as
    // an ordinary refusal. Still perform the final check and retire both.
    assert_eq!(
        owner.with_session(&mut valid, &control, |_, _| {
            fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o644)).unwrap();
            Err::<(), _>("synthetic_commit_unknown")
        }),
        Err("synthetic_commit_unknown")
    );
    assert!(owner.0.is_none());
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o600)).unwrap();
    let mut owner = directory.open(&hash, &control);
    assert_eq!(
        whoami(&mut owner, &mut valid, &control).err(),
        Some("account_session_closed")
    );
    let mut recovered = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    assert_eq!(whoami(&mut owner, &mut recovered, &control).unwrap(), id);
}

#[test]
fn administrator_revocation_wrong_deployment_and_confirmation_cannot_disable_user() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let mut mail = Mail::new();
    let (id, password) = activate(&mut owner, &mut mail, "managed@example.test", &control);
    let hash = owner.selection().unwrap().record_hash;
    let other = Admin::new(OTHER);
    let mut wrong = other.login();
    assert_eq!(
        wrong
            .prepare_user_disablement(&mut owner, &id, &control)
            .err(),
        Some("user_directory_deployment_invalid")
    );
    let admin = Admin::new(DEPLOYMENT);
    let mut administrator = admin.login();
    let prepared = administrator
        .prepare_user_disablement(&mut owner, &id, &control)
        .unwrap();
    fs::set_permissions(admin.directory.path(), fs::Permissions::from_mode(0o644)).unwrap();
    let candidate = prepared.candidate().record_hash().to_string();
    assert_eq!(
        prepared.commit(&candidate).err(),
        Some("account_permissions")
    );
    assert!(owner.0.is_none());
    assert_eq!(
        record_hash(&fs::read_to_string(directory.path()).unwrap()),
        hash
    );
    fs::set_permissions(admin.directory.path(), fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        administrator.whoami(std::io::sink(), &|| Ok(())),
        Err("account_session_closed")
    );
    let mut owner = directory.open(&hash, &control);
    let mut administrator = admin.login();
    let prepared = administrator
        .prepare_user_disablement(&mut owner, &id, &control)
        .unwrap();
    assert_eq!(
        prepared.commit(OTHER).err(),
        Some("user_directory_confirmation")
    );
    assert!(owner.0.is_none());
    let mut owner = directory.open(&hash, &control);
    let mut session = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    assert_eq!(whoami(&mut owner, &mut session, &control).unwrap(), id);
    let prepared = administrator
        .prepare_user_disablement(&mut owner, &id, &control)
        .unwrap();
    let candidate = prepared.candidate().record_hash().to_string();
    prepared.commit(&candidate).unwrap();
    assert_eq!(
        whoami(&mut owner, &mut session, &control).err(),
        Some("account_session_revoked")
    );
}

#[test]
fn login_limits_release_on_logout_and_expired_entry_never_creates_session() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let mut mail = Mail::new();
    let (id, password) = activate(&mut owner, &mut mail, "bounded@example.test", &control);
    assert_eq!(
        owner
            .login(
                &id,
                &password,
                Instant::now() - Duration::from_secs(900),
                &control
            )
            .err(),
        Some("account_session_expired")
    );
    let mut session = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    for _ in 0..7 {
        assert_eq!(
            owner.login(&id, "invalid", Instant::now(), &control).err(),
            Some("account_unauthorized")
        );
    }
    assert_eq!(
        owner.login(&id, &password, Instant::now(), &control).err(),
        Some("user_login_rate_limited")
    );
    assert_eq!(whoami(&mut owner, &mut session, &control).unwrap(), id);
    session.logout();
    owner.close().unwrap();
}

#[test]
fn session_slots_release_without_refunding_persistent_attempts() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(&mut owner, &mut Mail::new(), "slots@example.test", &control);
    let mut session = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    // Synthetic outstanding holders exercise the exact 64-slot boundary without
    // running 64 duplicate password KDFs. The final login/logout are real.
    let mut holders = (0..63)
        .map(|_| owner.active().unwrap().instance.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        owner.login(&id, &password, Instant::now(), &control).err(),
        Some("user_sessions_full")
    );
    holders.pop();
    let replacement = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    replacement.logout();
    assert_eq!(whoami(&mut owner, &mut session, &control).unwrap(), id);
    session.logout();
    drop(holders);
}

mod budget;
mod devices;
mod inspection;
mod management;
mod media_history;
mod password;
mod recovery;
mod remote;
mod remote_devices;
mod remote_rotation;
mod rotation;

#[cfg(feature = "media")]
mod media;
