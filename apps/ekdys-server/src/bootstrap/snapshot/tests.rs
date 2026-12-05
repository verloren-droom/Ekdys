use super::*;
use crate::authorization::state::AuthorizationStateStore;
use std::{
    fs::{self, DirBuilder, OpenOptions, Permissions},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
use zeroize::Zeroize;

mod expectations;
mod publication;
mod recovery_rewrap;
#[cfg(all(feature = "sqlcipher", unix))]
mod storage;
mod verification;

const SIGNING_ROOT: [u8; 32] = [11; 32];
const CONFIGURATION: [u8; 32] = [12; 32];
const STORE_ID: [u8; 16] = [13; 16];
const DEPLOYMENT: [u8; 16] = [14; 16];
const DATA_KEY: [u8; 32] = [71; 32];
const REPLACEMENT_KEY: [u8; 32] = [74; 32];
const RECOVERY_ROOT: [u8; 32] = [79; 32];
const STATE_BINDING: [u8; 32] = [15; 32];
const STORAGE_PIN: [u8; 32] = [75; 32];
const STORAGE_KEY: [u8; 32] = [76; 32];

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "ekdys-startup-credentials-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("startup directory creation failed: {error}"),
            }
        }
    }

    fn path(&self) -> PathBuf {
        self.0.join("startup.enc")
    }

    fn write(&self, bytes: &[u8]) {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(self.path())
            .unwrap();
        file.write_all(bytes).unwrap();
        file.set_permissions(Permissions::from_mode(0o600)).unwrap();
    }

    fn assert_only_target(&self) {
        let entries: Vec<_> = fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, [std::ffi::OsString::from("startup.enc")]);
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let result = fs::remove_dir_all(&self.0);
        if !std::thread::panicking() {
            result.expect("startup directory cleanup failed");
        }
    }
}

fn file_identity(path: &Path) -> (u64, u64, i64, i64, u32, u64, Vec<u8>) {
    let metadata = fs::metadata(path).unwrap();
    (
        metadata.dev(),
        metadata.ino(),
        metadata.mtime(),
        metadata.mtime_nsec(),
        metadata.mode(),
        metadata.nlink(),
        fs::read(path).unwrap(),
    )
}

fn wrapping_key() -> AuthorizationKey {
    AuthorizationKey::new(Zeroizing::new([72; 32]))
}

fn plan(state_hash: &str) -> StartupCredentialsPlan {
    StartupCredentialsPlan::from_hex(
        &encode_hex(&SIGNING_ROOT),
        &encode_hex(&CONFIGURATION),
        &encode_hex(&STORE_ID),
        state_hash,
        &encode_hex(&DEPLOYMENT),
    )
    .unwrap()
}

fn store(directory: &Directory, state_hash: &str) -> String {
    plan(state_hash)
        .store(
            &directory.path(),
            &wrapping_key(),
            Zeroizing::new(DATA_KEY),
            None,
        )
        .unwrap()
}

fn load(directory: &Directory, hash: &str) -> Result<StartupCredentials, &'static str> {
    StartupCredentials::load(
        &directory.path(),
        hash,
        &encode_hex(&DEPLOYMENT),
        &wrapping_key(),
    )
}

fn rewrap_to(
    source: &Directory,
    hash: &str,
    destination: &Directory,
) -> Result<String, &'static str> {
    rewrap(
        &source.path(),
        hash,
        &encode_hex(&DEPLOYMENT),
        &destination.path(),
        &wrapping_key(),
        Zeroizing::new(REPLACEMENT_KEY),
    )
}

fn prepare_recovery_to(
    source: &Directory,
    hash: &str,
    destination: &Directory,
) -> Result<String, &'static str> {
    prepare_recovery(
        &source.path(),
        hash,
        &encode_hex(&DEPLOYMENT),
        &destination.path(),
        &wrapping_key(),
        Zeroizing::new(RECOVERY_ROOT),
    )
}

fn recover_to(
    source: &Directory,
    hash: &str,
    destination: &Directory,
) -> Result<String, &'static str> {
    recover(
        &source.path(),
        hash,
        &encode_hex(&DEPLOYMENT),
        &destination.path(),
        &AuthorizationKey::new(Zeroizing::new(RECOVERY_ROOT)),
        Zeroizing::new(REPLACEMENT_KEY),
    )
}

fn load_replacement(directory: &Directory, hash: &str) -> Result<StartupCredentials, &'static str> {
    StartupCredentials::load(
        &directory.path(),
        hash,
        &encode_hex(&DEPLOYMENT),
        &AuthorizationKey::new(Zeroizing::new(REPLACEMENT_KEY)),
    )
}

#[test]
fn immutable_credentials_selects_the_current_state_and_old_pins_stay_refused_after_an_explicit_update()
 {
    let credentials = Directory::new();
    let state = Directory::new();
    let fresh_credentials = Directory::new();
    let data_key = AuthorizationKey::new(Zeroizing::new(DATA_KEY));
    let state_hash =
        AuthorizationStateStore::initialize(&state.path(), &data_key, &STATE_BINDING).unwrap();
    let hash = store(&credentials, &state_hash);
    let saved = file_identity(&credentials.path());
    assert_eq!(saved.6.len(), CIPHERTEXT_CHARS);
    assert_eq!(saved.4 & 0o777, 0o600);
    assert_eq!(saved.5, 1);
    for secret in [
        encode_hex(&DATA_KEY),
        encode_hex(&[72; 32]),
        encode_hex(&SIGNING_ROOT),
        state_hash.clone(),
    ] {
        assert!(!std::str::from_utf8(&saved.6).unwrap().contains(&secret));
    }
    let (trust, store_id, selected_state, handed_key, storage) =
        load(&credentials, &hash).unwrap().into_parts();
    assert!(storage.is_none());
    assert_eq!(trust.root(), &SIGNING_ROOT);
    assert_eq!(trust.configuration_hash(), &CONFIGURATION);
    assert_eq!(store_id, STORE_ID);
    assert_eq!(selected_state, state_hash);
    let owner =
        AuthorizationStateStore::load(&state.path(), &selected_state, &handed_key, &STATE_BINDING)
            .unwrap();
    assert!(owner.state().locked());
    let candidate = owner.prepare(false, &handed_key).unwrap();
    let previous = file_identity(&state.path());
    let new_hash = update_expectations(
        &credentials.path(),
        &hash,
        &encode_hex(&DEPLOYMENT),
        &fresh_credentials.path(),
        StartupExpectations::from_hex(&encode_hex(&CONFIGURATION), candidate.hash()).unwrap(),
        &wrapping_key(),
    )
    .unwrap();
    let retained = file_identity(&fresh_credentials.path());
    assert_eq!(file_identity(&state.path()), previous);
    drop(owner);

    // Keeping a prospective pin never commits another owner's state. The
    // original recovery protocol must explicitly authenticate its candidate.
    let (_, _, prospective, recovery_key, _) =
        load(&fresh_credentials, &new_hash).unwrap().into_parts();
    assert_eq!(
        AuthorizationStateStore::load(&state.path(), &prospective, &recovery_key, &STATE_BINDING)
            .err(),
        Some("authorization_state_mismatch")
    );
    let recovered = AuthorizationStateStore::recover(
        &state.path(),
        &state_hash,
        candidate.hash(),
        candidate.ciphertext(),
        &recovery_key,
        &STATE_BINDING,
    )
    .unwrap();
    assert_eq!(recovered.state().revision(), 2);
    drop(recovered);
    let current = file_identity(&state.path());

    // A valid old handoff cannot discover or silently adopt today's state.
    let (_, _, old_state, old_key, _) = load(&credentials, &hash).unwrap().into_parts();
    assert_eq!(
        AuthorizationStateStore::load(&state.path(), &old_state, &old_key, &STATE_BINDING).err(),
        Some("authorization_state_mismatch")
    );
    assert_eq!(file_identity(&state.path()), current);
    assert_eq!(store(&credentials, &state_hash), hash);
    assert_eq!(file_identity(&credentials.path()), saved);
    assert_eq!(
        plan(candidate.hash())
            .store(
                &credentials.path(),
                &wrapping_key(),
                Zeroizing::new(DATA_KEY),
                None,
            )
            .err(),
        Some("startup_credentials_exists")
    );
    assert_eq!(file_identity(&credentials.path()), saved);
    assert_eq!(
        update_expectations(
            &credentials.path(),
            &hash,
            &encode_hex(&DEPLOYMENT),
            &fresh_credentials.path(),
            StartupExpectations::from_hex(&encode_hex(&CONFIGURATION), candidate.hash()).unwrap(),
            &wrapping_key(),
        )
        .unwrap(),
        new_hash
    );
    assert_eq!(file_identity(&fresh_credentials.path()), retained);
    let (_, _, selected, key, _) = load(&fresh_credentials, &new_hash).unwrap().into_parts();
    let reopened =
        AuthorizationStateStore::load(&state.path(), &selected, &key, &STATE_BINDING).unwrap();
    assert_eq!(reopened.state().revision(), 2);
    assert!(!reopened.state().locked());
    assert_eq!(file_identity(&state.path()), current);
    assert_eq!(file_identity(&credentials.path()), saved);
    credentials.assert_only_target();
    fresh_credentials.assert_only_target();
}

#[test]
fn independent_credentials_hash_precedes_authentication_and_replaced_credentials_never_becomes_a_fallback()
 {
    let credentials = Directory::new();
    let alternative = Directory::new();
    let state_hash = encode_hex(&[16; 32]);
    let hash = store(&credentials, &state_hash);
    let saved = file_identity(&credentials.path());
    let wrong_key = AuthorizationKey::new(Zeroizing::new([73; 32]));
    assert_eq!(
        StartupCredentials::load(
            &credentials.path(),
            &"a".repeat(64),
            &encode_hex(&DEPLOYMENT),
            &wrong_key
        )
        .err(),
        Some("startup_credentials_mismatch")
    );
    assert_eq!(
        StartupCredentials::load(
            &credentials.path(),
            &hash,
            &encode_hex(&DEPLOYMENT),
            &wrong_key
        )
        .err(),
        Some("startup_credentials_integrity")
    );
    assert_eq!(
        plan(&state_hash)
            .store(
                &credentials.path(),
                &wrong_key,
                Zeroizing::new(DATA_KEY),
                None
            )
            .err(),
        Some("startup_credentials_integrity")
    );
    assert_eq!(file_identity(&credentials.path()), saved);
    assert_eq!(
        StartupCredentials::load(
            &credentials.path(),
            &hash,
            &encode_hex(&[17; 16]),
            &wrapping_key()
        )
        .err(),
        Some("startup_credentials_integrity")
    );
    let binding = deployment_binding(&encode_hex(&DEPLOYMENT)).unwrap();
    let mut other_purpose = open(
        std::str::from_utf8(&saved.6).unwrap(),
        &wrapping_key(),
        &binding,
        Purpose::Startup,
    )
    .unwrap();
    let mut other_envelope = [0; ENVELOPE_BYTES];
    wrapping_key()
        .seal_payload(
            b"Ekdys other authenticated purpose\0\x01",
            &binding,
            &mut *other_purpose,
            &mut other_envelope,
        )
        .unwrap();
    let ciphertext = encode_hex(&other_envelope);
    credentials.write(ciphertext.as_bytes());
    assert_eq!(
        load(&credentials, &encode_hex(&credentials_hash(&ciphertext))).err(),
        Some("startup_credentials_integrity")
    );
    for offset in [0, 32, 145, ENVELOPE_BYTES - 1] {
        let mut envelope: [u8; ENVELOPE_BYTES] =
            parse_hex(std::str::from_utf8(&saved.6).unwrap()).unwrap();
        envelope[offset] ^= 1;
        let ciphertext = encode_hex(&envelope);
        credentials.write(ciphertext.as_bytes());
        let changed = file_identity(&credentials.path());
        assert_eq!(
            load(&credentials, &hash).err(),
            Some("startup_credentials_mismatch")
        );
        assert_eq!(
            load(&credentials, &encode_hex(&credentials_hash(&ciphertext))).err(),
            Some("startup_credentials_integrity")
        );
        assert_eq!(file_identity(&credentials.path()), changed);
    }
    let other_hash = store(&alternative, &encode_hex(&[18; 32]));
    let other = fs::read(alternative.path()).unwrap();
    credentials.write(&other);
    assert_eq!(
        load(&credentials, &hash).err(),
        Some("startup_credentials_mismatch")
    );
    let (_, _, selected, _, _) = load(&credentials, &other_hash).unwrap().into_parts();
    assert_eq!(selected, encode_hex(&[18; 32]));
    credentials.write(&saved.6);
    assert_eq!(
        load(&credentials, &hash).unwrap().into_parts().2,
        state_hash
    );
    credentials.assert_only_target();
    alternative.assert_only_target();
}

#[test]
fn authenticated_noncanonical_credentials_and_different_payloads_are_refused_before_a_fresh_valid_load()
 {
    let credentials = Directory::new();
    let state_hash = encode_hex(&[16; 32]);
    // Public reference syntax is rejected before missing-file discovery or any
    // key-dependent operation; correcting it never initializes a missing file.
    assert_eq!(
        StartupCredentials::load(
            &credentials.path(),
            "malformed",
            &encode_hex(&DEPLOYMENT),
            &wrapping_key()
        )
        .err(),
        Some("invalid_startup_credentials_hash")
    );
    assert_eq!(
        StartupCredentials::load(
            &credentials.path(),
            &"a".repeat(64),
            &encode_hex(&[0; 16]),
            &wrapping_key()
        )
        .err(),
        Some("invalid_startup_credentials_deployment")
    );
    assert!(!credentials.path().exists());
    let hash = store(&credentials, &state_hash);
    let original = fs::read(credentials.path()).unwrap();
    let binding = deployment_binding(&encode_hex(&DEPLOYMENT)).unwrap();
    let valid = open(
        std::str::from_utf8(&original).unwrap(),
        &wrapping_key(),
        &binding,
        Purpose::Startup,
    )
    .unwrap();
    for (offset, value) in [(0, 0), (0, 2), (PADDING.start, 1), (PLAINTEXT_BYTES - 1, 1)] {
        let mut malformed = Zeroizing::new(*valid);
        malformed[offset] = value;
        let mut envelope = [0; ENVELOPE_BYTES];
        wrapping_key()
            .seal_payload(STARTUP_DOMAIN, &binding, &mut *malformed, &mut envelope)
            .unwrap();
        let ciphertext = encode_hex(&envelope);
        credentials.write(ciphertext.as_bytes());
        let saved = file_identity(&credentials.path());
        assert_eq!(
            load(&credentials, &encode_hex(&credentials_hash(&ciphertext))).err(),
            Some("invalid_startup_credentials")
        );
        assert_eq!(
            plan(&state_hash)
                .store(
                    &credentials.path(),
                    &wrapping_key(),
                    Zeroizing::new(DATA_KEY),
                    None,
                )
                .err(),
            Some("invalid_startup_credentials")
        );
        assert_eq!(file_identity(&credentials.path()), saved);
    }
    let mut malformed = Zeroizing::new(*valid);
    malformed[STATE_ID].fill(0);
    let mut envelope = [0; ENVELOPE_BYTES];
    wrapping_key()
        .seal_payload(STARTUP_DOMAIN, &binding, &mut *malformed, &mut envelope)
        .unwrap();
    let ciphertext = encode_hex(&envelope);
    credentials.write(ciphertext.as_bytes());
    assert_eq!(
        load(&credentials, &encode_hex(&credentials_hash(&ciphertext))).err(),
        Some("invalid_startup_credentials")
    );
    for bytes in [
        b"not hex".as_slice(),
        &[b'a'; CIPHERTEXT_CHARS - 2],
        &[b'a'; CIPHERTEXT_CHARS + 1],
    ] {
        credentials.write(bytes);
        let expected = encode_hex(digest(&SHA256, bytes).as_ref());
        assert_eq!(
            load(&credentials, &expected).err(),
            Some("invalid_startup_credentials")
        );
    }
    credentials.write(&original);
    let saved = file_identity(&credentials.path());
    for different in [
        StartupCredentialsPlan::from_hex(
            &encode_hex(&[20; 32]),
            &encode_hex(&CONFIGURATION),
            &encode_hex(&STORE_ID),
            &state_hash,
            &encode_hex(&DEPLOYMENT),
        )
        .unwrap(),
        StartupCredentialsPlan::from_hex(
            &encode_hex(&SIGNING_ROOT),
            &encode_hex(&[21; 32]),
            &encode_hex(&STORE_ID),
            &state_hash,
            &encode_hex(&DEPLOYMENT),
        )
        .unwrap(),
        StartupCredentialsPlan::from_hex(
            &encode_hex(&SIGNING_ROOT),
            &encode_hex(&CONFIGURATION),
            &encode_hex(&[22; 16]),
            &state_hash,
            &encode_hex(&DEPLOYMENT),
        )
        .unwrap(),
        plan(&encode_hex(&[23; 32])),
    ] {
        assert_eq!(
            different
                .store(
                    &credentials.path(),
                    &wrapping_key(),
                    Zeroizing::new(DATA_KEY),
                    None,
                )
                .err(),
            Some("startup_credentials_exists")
        );
        assert_eq!(file_identity(&credentials.path()), saved);
    }
    assert_eq!(
        plan(&state_hash)
            .store(
                &credentials.path(),
                &wrapping_key(),
                Zeroizing::new([24; 32]),
                None,
            )
            .err(),
        Some("startup_credentials_exists")
    );
    assert_eq!(file_identity(&credentials.path()), saved);
    assert_eq!(
        load(&credentials, &hash).unwrap().into_parts().2,
        state_hash
    );
    credentials.assert_only_target();
}

#[test]
fn directory_file_identity_and_busy_refusals_leave_credentials_available_for_explicit_fresh_loading()
 {
    let credentials = Directory::new();
    let configuration = Directory::new();
    let checkpoint = Directory::new();
    let state = Directory::new();
    let state_hash = encode_hex(&[16; 32]);
    let hash = store(&credentials, &state_hash);
    let original = file_identity(&credentials.path());
    validate_location(
        &credentials.path(),
        &configuration.path(),
        &checkpoint.path(),
        &state.path(),
    )
    .unwrap();
    for other in [&configuration, &checkpoint, &state] {
        assert_eq!(
            validate_location(
                &other.path(),
                &configuration.path(),
                &checkpoint.path(),
                &state.path()
            ),
            Err("startup_credentials_invalid_target")
        );
    }
    let alias = credentials.0.join("alias");
    symlink(&credentials.0, &alias).unwrap();
    assert_eq!(
        validate_location(
            &alias.join("startup.enc"),
            &configuration.path(),
            &checkpoint.path(),
            &state.path()
        ),
        Err("startup_credentials_invalid_target")
    );
    fs::remove_file(alias).unwrap();
    let owner = Target::open(&credentials.path(), Role::StartupCredentials).unwrap();
    owner.lock().unwrap();
    assert_eq!(
        load(&credentials, &hash).err(),
        Some("startup_credentials_busy")
    );
    assert_eq!(
        plan(&state_hash)
            .store(
                &credentials.path(),
                &wrapping_key(),
                Zeroizing::new(DATA_KEY),
                None,
            )
            .err(),
        Some("startup_credentials_busy")
    );
    assert_eq!(file_identity(&credentials.path()), original);
    drop(owner);
    fs::set_permissions(credentials.path(), Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        load(&credentials, &hash).err(),
        Some("startup_credentials_permissions")
    );
    fs::set_permissions(credentials.path(), Permissions::from_mode(0o600)).unwrap();
    let link = credentials.0.join("second-link");
    fs::hard_link(credentials.path(), &link).unwrap();
    assert_eq!(
        load(&credentials, &hash).err(),
        Some("startup_credentials_invalid_target")
    );
    fs::remove_file(link).unwrap();
    let moved = credentials.0.join("retained.enc");
    fs::rename(credentials.path(), &moved).unwrap();
    symlink(&moved, credentials.path()).unwrap();
    assert_eq!(
        load(&credentials, &hash).err(),
        Some("startup_credentials_invalid_target")
    );
    fs::remove_file(credentials.path()).unwrap();
    fs::rename(&moved, credentials.path()).unwrap();
    assert_eq!(file_identity(&credentials.path()), original);
    assert_eq!(
        load(&credentials, &hash).unwrap().into_parts().2,
        state_hash
    );
    fs::remove_file(credentials.path()).unwrap();
    assert_eq!(
        load(&credentials, &hash).err(),
        Some("startup_credentials_unavailable")
    );
    credentials.write(&original.6);
    assert_eq!(
        load(&credentials, &hash).unwrap().into_parts().2,
        state_hash
    );
    credentials.assert_only_target();
}

#[test]
fn wrapping_key_reuse_is_refused_before_file_io_and_after_authenticating_external_credentials() {
    let credentials = Directory::new();
    let state_hash = encode_hex(&[16; 32]);
    let plan = plan(&state_hash);
    let wrapping_key = wrapping_key();
    for path in [
        credentials.path(),
        credentials.0.join("absent").join("startup.enc"),
    ] {
        assert_eq!(
            plan.store(&path, &wrapping_key, Zeroizing::new([72; 32]), None)
                .err(),
            Some("startup_credentials_key_reuse")
        );
        assert!(!path.exists());
    }
    assert_eq!(fs::read_dir(&credentials.0).unwrap().count(), 0);
    let hash = plan
        .store(
            &credentials.path(),
            &wrapping_key,
            Zeroizing::new(DATA_KEY),
            None,
        )
        .unwrap();
    let saved = file_identity(&credentials.path());
    assert_eq!(
        plan.store(
            &credentials.path(),
            &wrapping_key,
            Zeroizing::new([72; 32]),
            None
        )
        .err(),
        Some("startup_credentials_key_reuse")
    );
    assert_eq!(file_identity(&credentials.path()), saved);
    assert_eq!(
        load(&credentials, &hash).unwrap().into_parts().2,
        state_hash
    );

    // An independently constructed, fully authenticated envelope must not
    // bypass the same separation rule by avoiding this module's store method.
    let binding = deployment_binding(&encode_hex(&DEPLOYMENT)).unwrap();
    let mut self_wrapped = open(
        std::str::from_utf8(&saved.6).unwrap(),
        &wrapping_key,
        &binding,
        Purpose::Startup,
    )
    .unwrap();
    self_wrapped[AUTHORIZATION_KEY].copy_from_slice(&[72; 32]);
    let mut envelope = [0; ENVELOPE_BYTES];
    wrapping_key
        .seal_payload(STARTUP_DOMAIN, &binding, &mut *self_wrapped, &mut envelope)
        .unwrap();
    let ciphertext = encode_hex(&envelope);
    credentials.write(ciphertext.as_bytes());
    let external = file_identity(&credentials.path());
    assert_eq!(
        load(&credentials, &encode_hex(&credentials_hash(&ciphertext))).err(),
        Some("startup_credentials_key_reuse")
    );
    assert_eq!(file_identity(&credentials.path()), external);
    credentials.write(&saved.6);
    assert_eq!(
        load(&credentials, &hash).unwrap().into_parts().2,
        state_hash
    );
    assert_eq!(
        plan.store(
            &credentials.path(),
            &wrapping_key,
            Zeroizing::new(DATA_KEY),
            None
        )
        .unwrap(),
        hash
    );
    credentials.assert_only_target();
}

#[test]
fn rewrapping_preserves_the_handoff_and_source_while_only_the_new_key_opens_the_new_package() {
    let source = Directory::new();
    let destination = Directory::new();
    let state = Directory::new();
    let data_key = AuthorizationKey::new(Zeroizing::new(DATA_KEY));
    let state_hash =
        AuthorizationStateStore::initialize(&state.path(), &data_key, &STATE_BINDING).unwrap();
    let old_hash = store(&source, &state_hash);
    let original = file_identity(&source.path());
    let new_hash = rewrap_to(&source, &old_hash, &destination).unwrap();
    let installed = file_identity(&destination.path());
    assert_eq!(installed.6.len(), CIPHERTEXT_CHARS);
    assert_eq!(installed.4 & 0o777, 0o600);
    assert_eq!(installed.5, 1);
    assert_ne!(new_hash, old_hash);
    assert_ne!(installed.6, original.6);
    assert_eq!(file_identity(&source.path()), original);

    let (trust, state_id, selected, handed_key, storage) =
        load_replacement(&destination, &new_hash)
            .unwrap()
            .into_parts();
    assert!(storage.is_none());
    assert_eq!(trust.root(), &SIGNING_ROOT);
    assert_eq!(trust.configuration_hash(), &CONFIGURATION);
    assert_eq!(state_id, STORE_ID);
    assert_eq!(selected, state_hash);
    let owner =
        AuthorizationStateStore::load(&state.path(), &selected, &handed_key, &STATE_BINDING)
            .unwrap();
    assert!(owner.state().locked());
    drop(owner);
    assert_eq!(
        load(&destination, &new_hash).err(),
        Some("startup_credentials_integrity")
    );
    assert_eq!(
        load_replacement(&source, &old_hash).err(),
        Some("startup_credentials_integrity")
    );
    // Explicit confirmation after a lost response must retain the first salt,
    // ciphertext and file identity, rather than manufacture another candidate.
    assert_eq!(
        rewrap_to(&source, &old_hash, &destination).unwrap(),
        new_hash
    );
    assert_eq!(file_identity(&destination.path()), installed);
    assert_eq!(file_identity(&source.path()), original);
    let (_, _, selected, original_key, _) = load(&source, &old_hash).unwrap().into_parts();
    let reopened =
        AuthorizationStateStore::load(&state.path(), &selected, &original_key, &STATE_BINDING)
            .unwrap();
    assert!(reopened.state().locked());
    // Rewrapping cannot revoke the old package or rotate its data key.
    source.assert_only_target();
    destination.assert_only_target();
}

#[test]
fn rewrapping_refuses_wrong_sources_and_self_wrapping_without_installing_a_destination() {
    let source = Directory::new();
    let destination = Directory::new();
    let state_hash = encode_hex(&[16; 32]);
    let hash = store(&source, &state_hash);
    let original = file_identity(&source.path());
    // An unchanged key is rejected before even opening either parent path.
    assert_eq!(
        rewrap(
            &source.0.join("absent/source.enc"),
            &hash,
            &encode_hex(&DEPLOYMENT),
            &destination.0.join("absent/destination.enc"),
            &wrapping_key(),
            Zeroizing::new([72; 32]),
        ),
        Err("startup_credentials_key_unchanged")
    );
    assert!(!source.0.join("absent").exists());
    assert!(!destination.0.join("absent").exists());
    for (expected, deployment, key, error) in [
        (
            "malformed".to_owned(),
            encode_hex(&DEPLOYMENT),
            [73; 32],
            "invalid_startup_credentials_hash",
        ),
        (
            hash.clone(),
            encode_hex(&[0; 16]),
            [72; 32],
            "invalid_startup_credentials_deployment",
        ),
        (
            "a".repeat(64),
            encode_hex(&DEPLOYMENT),
            [73; 32],
            "startup_credentials_mismatch",
        ),
        (
            hash.clone(),
            encode_hex(&DEPLOYMENT),
            [73; 32],
            "startup_credentials_integrity",
        ),
        (
            hash.clone(),
            encode_hex(&[17; 16]),
            [72; 32],
            "startup_credentials_integrity",
        ),
    ] {
        assert_eq!(
            rewrap(
                &source.path(),
                &expected,
                &deployment,
                &destination.path(),
                &AuthorizationKey::new(Zeroizing::new(key)),
                Zeroizing::new(REPLACEMENT_KEY),
            ),
            Err(error)
        );
        assert!(!destination.path().exists());
        assert_eq!(file_identity(&source.path()), original);
    }
    assert_eq!(
        rewrap(
            &source.path(),
            &hash,
            &encode_hex(&DEPLOYMENT),
            &destination.path(),
            &wrapping_key(),
            Zeroizing::new(DATA_KEY),
        ),
        Err("startup_credentials_key_reuse")
    );
    assert!(!destination.path().exists());

    let binding = deployment_binding(&encode_hex(&DEPLOYMENT)).unwrap();
    let plaintext = open(
        std::str::from_utf8(&original.6).unwrap(),
        &wrapping_key(),
        &binding,
        Purpose::Startup,
    )
    .unwrap();
    for self_wrapped in [false, true] {
        let mut changed = Zeroizing::new(*plaintext);
        if self_wrapped {
            changed[AUTHORIZATION_KEY].fill(72);
        } else {
            changed[PADDING.start] = 1;
        }
        let mut envelope = [0; ENVELOPE_BYTES];
        wrapping_key()
            .seal_payload(STARTUP_DOMAIN, &binding, &mut *changed, &mut envelope)
            .unwrap();
        let ciphertext = encode_hex(&envelope);
        source.write(ciphertext.as_bytes());
        let refused = file_identity(&source.path());
        let expected = encode_hex(&credentials_hash(&ciphertext));
        assert_eq!(
            rewrap_to(&source, &expected, &destination),
            Err(if self_wrapped {
                "startup_credentials_key_reuse"
            } else {
                "invalid_startup_credentials"
            })
        );
        assert!(!destination.path().exists());
        assert_eq!(file_identity(&source.path()), refused);
    }
    fs::remove_file(source.path()).unwrap();
    assert_eq!(
        rewrap_to(&source, &hash, &destination),
        Err("startup_credentials_unavailable")
    );
    assert!(!destination.path().exists());
    source.write(&original.6);
    let fresh_hash = rewrap_to(&source, &hash, &destination).unwrap();
    assert_eq!(
        load_replacement(&destination, &fresh_hash)
            .unwrap()
            .into_parts()
            .2,
        state_hash
    );
    assert_eq!(load(&source, &hash).unwrap().into_parts().2, state_hash);
    source.assert_only_target();
    destination.assert_only_target();
}

#[test]
fn rewrapping_keeps_both_file_owners_intact_across_busy_alias_and_third_destination_refusals() {
    let source = Directory::new();
    let destination = Directory::new();
    let state_hash = encode_hex(&[16; 32]);
    let hash = store(&source, &state_hash);
    let original = file_identity(&source.path());
    for directory in [&source, &destination] {
        let owner = Target::open(&directory.path(), Role::StartupCredentials).unwrap();
        owner.lock().unwrap();
        assert_eq!(
            rewrap_to(&source, &hash, &destination),
            Err("startup_credentials_busy")
        );
        assert_eq!(file_identity(&source.path()), original);
        assert!(!destination.path().exists());
        drop(owner);
    }
    for path in [source.path(), source.0.join("different.enc")] {
        assert_eq!(
            rewrap(
                &source.path(),
                &hash,
                &encode_hex(&DEPLOYMENT),
                &path,
                &wrapping_key(),
                Zeroizing::new(REPLACEMENT_KEY),
            ),
            Err("startup_credentials_invalid_target")
        );
    }
    let alias = destination.0.join("source-alias");
    symlink(&source.0, &alias).unwrap();
    assert_eq!(
        rewrap(
            &source.path(),
            &hash,
            &encode_hex(&DEPLOYMENT),
            &alias.join("startup.enc"),
            &wrapping_key(),
            Zeroizing::new(REPLACEMENT_KEY),
        ),
        Err("startup_credentials_invalid_target")
    );
    fs::remove_file(alias).unwrap();
    let third_hash = plan(&encode_hex(&[19; 32]))
        .store(
            &destination.path(),
            &AuthorizationKey::new(Zeroizing::new(REPLACEMENT_KEY)),
            Zeroizing::new(DATA_KEY),
            None,
        )
        .unwrap();
    let third = file_identity(&destination.path());
    assert_eq!(
        rewrap_to(&source, &hash, &destination),
        Err("startup_credentials_exists")
    );
    assert_eq!(file_identity(&source.path()), original);
    assert_eq!(file_identity(&destination.path()), third);
    assert_eq!(
        load_replacement(&destination, &third_hash)
            .unwrap()
            .into_parts()
            .2,
        encode_hex(&[19; 32])
    );
    fs::set_permissions(destination.path(), Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        rewrap_to(&source, &hash, &destination),
        Err("startup_credentials_permissions")
    );
    fs::set_permissions(destination.path(), Permissions::from_mode(0o600)).unwrap();
    let extra = destination.0.join("extra-link");
    fs::hard_link(destination.path(), &extra).unwrap();
    assert_eq!(
        rewrap_to(&source, &hash, &destination),
        Err("startup_credentials_invalid_target")
    );
    fs::remove_file(extra).unwrap();
    let retained = destination.0.join("retained.enc");
    fs::rename(destination.path(), &retained).unwrap();
    symlink(&retained, destination.path()).unwrap();
    assert_eq!(
        rewrap_to(&source, &hash, &destination),
        Err("startup_credentials_invalid_target")
    );
    fs::remove_file(destination.path()).unwrap();
    fs::rename(&retained, destination.path()).unwrap();
    assert_eq!(file_identity(&destination.path()), third);
    // Removing a third target is the fixture owner's explicit action, never
    // an automatic compensation or overwrite performed by rewrapping.
    fs::remove_file(destination.path()).unwrap();
    let new_hash = rewrap_to(&source, &hash, &destination).unwrap();
    assert_eq!(
        load_replacement(&destination, &new_hash)
            .unwrap()
            .into_parts()
            .2,
        state_hash
    );
    assert_eq!(file_identity(&source.path()), original);
    assert_eq!(load(&source, &hash).unwrap().into_parts().2, state_hash);
    source.assert_only_target();
    destination.assert_only_target();
}

fn storage_plan(state_hash: &str) -> StartupCredentialsPlan {
    plan(state_hash)
        .with_storage_reference(&encode_hex(&STORAGE_PIN))
        .unwrap()
}

fn store_with_storage(directory: &Directory, state_hash: &str) -> String {
    storage_plan(state_hash)
        .store(
            &directory.path(),
            &wrapping_key(),
            Zeroizing::new(DATA_KEY),
            Some(Zeroizing::new(STORAGE_KEY)),
        )
        .unwrap()
}

fn storage_unlock(directory: &Directory, hash: &str) -> StorageUnlock {
    load(directory, hash).unwrap().into_parts().4.unwrap()
}

#[test]
fn selected_storage_requires_a_fresh_wrapping_key_and_rechecks_the_entire_startup_snapshot() {
    let credentials = Directory::new();
    let replacement = Directory::new();
    let state_hash = encode_hex(&[16; 32]);
    let hash = store_with_storage(&credentials, &state_hash);
    let original = file_identity(&credentials.path());
    let (trust, state_id, selected, authorization, unlock) =
        load(&credentials, &hash).unwrap().into_parts();
    assert_eq!(trust.root(), &SIGNING_ROOT);
    assert_eq!(state_id, STORE_ID);
    assert_eq!(selected, state_hash);
    assert!(authorization.matches_key(&DATA_KEY));
    let unlock = unlock.unwrap();
    assert_eq!(unlock.reference_hash(), encode_hex(&STORAGE_PIN));
    let wrong_key = AuthorizationKey::new(Zeroizing::new([73; 32]));
    assert_eq!(
        unlock.root(&wrong_key).err(),
        Some("startup_credentials_integrity")
    );
    assert!(unlock.root(&wrapping_key()).unwrap().as_ref() == STORAGE_KEY.as_slice());
    assert_eq!(file_identity(&credentials.path()), original);

    let text = std::str::from_utf8(&original.6).unwrap();
    for secret in [&STORAGE_KEY, &STORAGE_PIN, &DATA_KEY, &[72; 32]] {
        assert!(
            !text.contains(&encode_hex(secret)),
            "startup_storage_plaintext_visible"
        );
    }
    let owner = Target::open(&credentials.path(), Role::StartupCredentials).unwrap();
    owner.lock().unwrap();
    assert_eq!(
        unlock.root(&wrapping_key()).err(),
        Some("startup_credentials_busy")
    );
    drop(owner);

    // Even a valid differently selected snapshot under the same wrapping key
    // cannot replace this running owner's authenticated authorization and pin.
    let replacement_hash = storage_plan(&encode_hex(&[17; 32]))
        .store(
            &replacement.path(),
            &wrapping_key(),
            Zeroizing::new(DATA_KEY),
            Some(Zeroizing::new(STORAGE_KEY)),
        )
        .unwrap();
    credentials.write(&fs::read(replacement.path()).unwrap());
    assert_eq!(
        unlock.root(&wrapping_key()).err(),
        Some("startup_credentials_mismatch")
    );
    let fresh = storage_unlock(&credentials, &replacement_hash);
    assert!(fresh.root(&wrapping_key()).unwrap().as_ref() == STORAGE_KEY.as_slice());
    credentials.write(&original.6);
    assert!(unlock.root(&wrapping_key()).unwrap().as_ref() == STORAGE_KEY.as_slice());
    assert_eq!(file_identity(&credentials.path()).6, original.6);
    credentials.assert_only_target();
    replacement.assert_only_target();
}

#[test]
fn storage_reference_root_and_three_key_roles_are_checked_before_installation() {
    let credentials = Directory::new();
    let state_hash = encode_hex(&[16; 32]);
    for reference in ["bad".to_owned(), encode_hex(&[0; 32])] {
        assert_eq!(
            plan(&state_hash).with_storage_reference(&reference).err(),
            Some("invalid_startup_credentials_storage")
        );
    }
    let selected = storage_plan(&state_hash);
    assert_eq!(
        selected.store(
            &credentials.path(),
            &wrapping_key(),
            Zeroizing::new(DATA_KEY),
            None
        ),
        Err("startup_credentials_storage_required"),
    );
    assert_eq!(
        plan(&state_hash).store(
            &credentials.path(),
            &wrapping_key(),
            Zeroizing::new(DATA_KEY),
            Some(Zeroizing::new(STORAGE_KEY))
        ),
        Err("unexpected_startup_credentials_storage"),
    );
    for (authorization, root, expected) in [
        (DATA_KEY, [0; 32], "invalid_startup_credentials_storage"),
        (DATA_KEY, [72; 32], "startup_credentials_key_reuse"),
        (DATA_KEY, DATA_KEY, "startup_credentials_key_reuse"),
        ([72; 32], STORAGE_KEY, "startup_credentials_key_reuse"),
    ] {
        for path in [credentials.path(), credentials.0.join("absent/startup.enc")] {
            assert_eq!(
                selected.store(
                    &path,
                    &wrapping_key(),
                    Zeroizing::new(authorization),
                    Some(Zeroizing::new(root))
                ),
                Err(expected)
            );
            assert!(!path.exists());
        }
    }
    assert_eq!(fs::read_dir(&credentials.0).unwrap().count(), 0);
    let hash = store_with_storage(&credentials, &state_hash);
    let original = file_identity(&credentials.path());
    assert_eq!(store_with_storage(&credentials, &state_hash), hash);
    assert_eq!(file_identity(&credentials.path()), original);
    for (reference, root) in [(STORAGE_PIN, [77; 32]), ([78; 32], STORAGE_KEY)] {
        assert_eq!(
            plan(&state_hash)
                .with_storage_reference(&encode_hex(&reference))
                .unwrap()
                .store(
                    &credentials.path(),
                    &wrapping_key(),
                    Zeroizing::new(DATA_KEY),
                    Some(Zeroizing::new(root))
                ),
            Err("startup_credentials_exists")
        );
        assert_eq!(file_identity(&credentials.path()), original);
    }
    credentials.assert_only_target();
}

#[test]
fn authenticated_storage_tags_pins_roots_padding_and_key_reuse_never_bypass_canonical_loading() {
    let credentials = Directory::new();
    let state_hash = encode_hex(&[16; 32]);
    let hash = store_with_storage(&credentials, &state_hash);
    let original = file_identity(&credentials.path());
    let binding = deployment_binding(&encode_hex(&DEPLOYMENT)).unwrap();
    let valid = open(
        std::str::from_utf8(&original.6).unwrap(),
        &wrapping_key(),
        &binding,
        Purpose::Startup,
    )
    .unwrap();
    for scenario in 0..8 {
        let mut malformed = Zeroizing::new(*valid);
        let expected = match scenario {
            0 => {
                malformed[STORAGE_TAG] = 2;
                "invalid_startup_credentials"
            }
            1 => {
                malformed[STORAGE_TAG] = 0;
                "invalid_startup_credentials"
            }
            2 => {
                malformed[STORAGE_REFERENCE].fill(0);
                "invalid_startup_credentials_storage"
            }
            3 => {
                malformed[STORAGE_ROOT].fill(0);
                "invalid_startup_credentials_storage"
            }
            4 => {
                malformed[PADDING.start] = 1;
                "invalid_startup_credentials"
            }
            5 => {
                malformed[STORAGE_ROOT].fill(72);
                "startup_credentials_key_reuse"
            }
            6 => {
                malformed[STORAGE_ROOT].copy_from_slice(&DATA_KEY);
                "startup_credentials_key_reuse"
            }
            _ => {
                malformed[AUTHORIZATION_KEY].fill(72);
                "startup_credentials_key_reuse"
            }
        };
        let mut envelope = [0; ENVELOPE_BYTES];
        wrapping_key()
            .seal_payload(STARTUP_DOMAIN, &binding, &mut *malformed, &mut envelope)
            .unwrap();
        let ciphertext = encode_hex(&envelope);
        credentials.write(ciphertext.as_bytes());
        assert_eq!(
            load(&credentials, &encode_hex(&credentials_hash(&ciphertext))).err(),
            Some(expected)
        );
        assert_eq!(
            load(&credentials, &hash).err(),
            Some("startup_credentials_mismatch")
        );
    }
    credentials.write(&original.6);
    assert!(
        storage_unlock(&credentials, &hash)
            .root(&wrapping_key())
            .unwrap()
            .as_ref()
            == STORAGE_KEY.as_slice()
    );
    credentials.assert_only_target();
}

#[test]
fn rewrap_preserves_storage_selection_and_root_and_refuses_a_storage_root_as_the_new_wrap_key() {
    let source = Directory::new();
    let destination = Directory::new();
    let state_hash = encode_hex(&[16; 32]);
    let old_hash = store_with_storage(&source, &state_hash);
    let original = file_identity(&source.path());
    assert_eq!(
        rewrap(
            &source.path(),
            &old_hash,
            &encode_hex(&DEPLOYMENT),
            &destination.path(),
            &wrapping_key(),
            Zeroizing::new(STORAGE_KEY)
        ),
        Err("startup_credentials_key_reuse")
    );
    assert!(!destination.path().exists());
    let new_hash = rewrap_to(&source, &old_hash, &destination).unwrap();
    let installed = file_identity(&destination.path());
    let (trust, id, selected, key, storage) = load_replacement(&destination, &new_hash)
        .unwrap()
        .into_parts();
    assert_eq!(trust.root(), &SIGNING_ROOT);
    assert_eq!(id, STORE_ID);
    assert_eq!(selected, state_hash);
    assert!(key.matches_key(&DATA_KEY));
    let storage = storage.unwrap();
    assert_eq!(storage.reference_hash(), encode_hex(&STORAGE_PIN));
    assert_eq!(
        storage.root(&wrapping_key()).err(),
        Some("startup_credentials_integrity")
    );
    assert!(
        storage
            .root(&AuthorizationKey::new(Zeroizing::new(REPLACEMENT_KEY)))
            .unwrap()
            .as_ref()
            == STORAGE_KEY.as_slice()
    );
    assert_eq!(
        rewrap_to(&source, &old_hash, &destination).unwrap(),
        new_hash
    );
    assert_eq!(file_identity(&source.path()), original);
    assert_eq!(file_identity(&destination.path()), installed);
    assert!(
        storage_unlock(&source, &old_hash)
            .root(&wrapping_key())
            .unwrap()
            .as_ref()
            == STORAGE_KEY.as_slice()
    );
    source.assert_only_target();
    destination.assert_only_target();
}

#[test]
fn recovery_snapshot_survives_original_key_and_file_loss_without_becoming_startup_credentials() {
    let source = Directory::new();
    let recovery = Directory::new();
    let destination = Directory::new();
    let refused = Directory::new();
    let state = Directory::new();
    let data_key = AuthorizationKey::new(Zeroizing::new(DATA_KEY));
    let state_hash =
        AuthorizationStateStore::initialize(&state.path(), &data_key, &STATE_BINDING).unwrap();
    let state_before = file_identity(&state.path());
    let mut original_key = Zeroizing::new([72; 32]);
    let original_owner = AuthorizationKey::new(Zeroizing::new(*original_key));
    let source_hash = storage_plan(&state_hash)
        .store(
            &source.path(),
            &original_owner,
            Zeroizing::new(DATA_KEY),
            Some(Zeroizing::new(STORAGE_KEY)),
        )
        .unwrap();
    let source_before = file_identity(&source.path());
    let recovery_hash = prepare_recovery(
        &source.path(),
        &source_hash,
        &encode_hex(&DEPLOYMENT),
        &recovery.path(),
        &original_owner,
        Zeroizing::new(RECOVERY_ROOT),
    )
    .unwrap();
    let retained = file_identity(&recovery.path());
    assert_eq!(retained.6.len(), CIPHERTEXT_CHARS);
    assert_eq!(retained.4 & 0o777, 0o600);
    assert_eq!(retained.5, 1);
    assert_ne!(recovery_hash, source_hash);
    assert_eq!(file_identity(&source.path()), source_before);
    assert_eq!(
        prepare_recovery(
            &source.path(),
            &source_hash,
            &encode_hex(&DEPLOYMENT),
            &recovery.path(),
            &original_owner,
            Zeroizing::new(RECOVERY_ROOT),
        )
        .unwrap(),
        recovery_hash
    );
    assert_eq!(file_identity(&recovery.path()), retained);

    let recovery_owner = AuthorizationKey::new(Zeroizing::new(RECOVERY_ROOT));
    assert_eq!(
        StartupCredentials::load(
            &recovery.path(),
            &recovery_hash,
            &encode_hex(&DEPLOYMENT),
            &recovery_owner,
        )
        .err(),
        Some("startup_credentials_integrity")
    );
    let recovery_as_storage = StorageUnlock {
        path: recovery.path(),
        expected_hash: parse_hex(&recovery_hash).unwrap(),
        binding: deployment_binding(&encode_hex(&DEPLOYMENT)).unwrap(),
        reference_hash: STORAGE_PIN,
    };
    assert_eq!(
        recovery_as_storage.root(&recovery_owner).err(),
        Some("startup_credentials_integrity")
    );
    assert_eq!(
        rewrap(
            &recovery.path(),
            &recovery_hash,
            &encode_hex(&DEPLOYMENT),
            &refused.path(),
            &recovery_owner,
            Zeroizing::new(REPLACEMENT_KEY),
        ),
        Err("startup_credentials_integrity")
    );
    assert_eq!(
        prepare_recovery(
            &recovery.path(),
            &recovery_hash,
            &encode_hex(&DEPLOYMENT),
            &refused.path(),
            &recovery_owner,
            Zeroizing::new([80; 32]),
        ),
        Err("startup_credentials_integrity")
    );
    assert_eq!(
        recover(
            &source.path(),
            &source_hash,
            &encode_hex(&DEPLOYMENT),
            &refused.path(),
            &original_owner,
            Zeroizing::new(REPLACEMENT_KEY),
        ),
        Err("startup_credentials_integrity")
    );
    assert!(!refused.path().exists());

    // The fixture owner deliberately destroys its original key and file after
    // retaining recovery. Recovery receives neither of them, even by path.
    drop(original_owner);
    original_key.zeroize();
    assert!(original_key.iter().all(|byte| *byte == 0));
    drop(original_key);
    fs::remove_file(source.path()).unwrap();
    let recovered_hash = recover_to(&recovery, &recovery_hash, &destination).unwrap();
    let installed = file_identity(&destination.path());
    assert_ne!(recovered_hash, recovery_hash);
    assert_eq!(installed.6.len(), CIPHERTEXT_CHARS);
    let (trust, id, selected, authorization, storage) =
        load_replacement(&destination, &recovered_hash)
            .unwrap()
            .into_parts();
    assert_eq!(trust.root(), &SIGNING_ROOT);
    assert_eq!(trust.configuration_hash(), &CONFIGURATION);
    assert_eq!(id, STORE_ID);
    assert_eq!(selected, state_hash);
    assert!(authorization.matches_key(&DATA_KEY));
    let storage = storage.unwrap();
    assert_eq!(storage.reference_hash(), encode_hex(&STORAGE_PIN));
    assert_eq!(
        storage.root(&recovery_owner).err(),
        Some("startup_credentials_integrity")
    );
    assert!(
        storage
            .root(&AuthorizationKey::new(Zeroizing::new(REPLACEMENT_KEY)))
            .unwrap()
            .as_ref()
            == STORAGE_KEY.as_slice()
    );
    let owner =
        AuthorizationStateStore::load(&state.path(), &selected, &authorization, &STATE_BINDING)
            .unwrap();
    assert!(owner.state().locked());
    drop(owner);
    assert_eq!(file_identity(&state.path()), state_before);
    assert_eq!(
        recover_to(&recovery, &recovery_hash, &destination).unwrap(),
        recovered_hash
    );
    assert_eq!(file_identity(&destination.path()), installed);
    assert_eq!(file_identity(&recovery.path()), retained);
    assert!(!source.path().exists());
    for bytes in [&retained.6, &installed.6] {
        let text = std::str::from_utf8(bytes).unwrap();
        for secret in [
            &DATA_KEY,
            &STORAGE_KEY,
            &RECOVERY_ROOT,
            &REPLACEMENT_KEY,
            &[72; 32],
        ] {
            assert!(
                !text.contains(&encode_hex(secret)),
                "recovery_secret_visible"
            );
        }
    }
    recovery.assert_only_target();
    destination.assert_only_target();
}

#[test]
fn recovery_refuses_mismatched_roots_roles_and_authenticated_bad_snapshots_then_recovers() {
    let source = Directory::new();
    let recovery = Directory::new();
    let destination = Directory::new();
    let state_hash = encode_hex(&[16; 32]);
    let source_hash = store_with_storage(&source, &state_hash);
    let source_before = file_identity(&source.path());
    // Both recovery operations reject a reused outer key before any path I/O.
    assert_eq!(
        prepare_recovery(
            &source.0.join("absent/startup.enc"),
            &source_hash,
            &encode_hex(&DEPLOYMENT),
            &recovery.0.join("absent/recovery.enc"),
            &wrapping_key(),
            Zeroizing::new([72; 32]),
        ),
        Err("startup_credentials_key_reuse")
    );
    assert_eq!(
        recover(
            &recovery.0.join("absent/recovery.enc"),
            &source_hash,
            &encode_hex(&DEPLOYMENT),
            &destination.0.join("absent/startup.enc"),
            &AuthorizationKey::new(Zeroizing::new(RECOVERY_ROOT)),
            Zeroizing::new(RECOVERY_ROOT),
        ),
        Err("startup_credentials_key_reuse")
    );
    for path in [&source.0, &recovery.0, &destination.0] {
        assert!(!path.join("absent").exists());
    }
    for root in [DATA_KEY, STORAGE_KEY] {
        assert_eq!(
            prepare_recovery(
                &source.path(),
                &source_hash,
                &encode_hex(&DEPLOYMENT),
                &recovery.path(),
                &wrapping_key(),
                Zeroizing::new(root),
            ),
            Err("startup_credentials_key_reuse")
        );
        assert!(!recovery.path().exists());
        assert_eq!(file_identity(&source.path()), source_before);
    }
    let recovery_hash = prepare_recovery_to(&source, &source_hash, &recovery).unwrap();
    let retained = file_identity(&recovery.path());
    for (hash, deployment, root, error) in [
        (
            "invalid".to_owned(),
            encode_hex(&DEPLOYMENT),
            RECOVERY_ROOT,
            "invalid_startup_credentials_hash",
        ),
        (
            recovery_hash.clone(),
            encode_hex(&[0; 16]),
            RECOVERY_ROOT,
            "invalid_startup_credentials_deployment",
        ),
        (
            "a".repeat(64),
            encode_hex(&DEPLOYMENT),
            RECOVERY_ROOT,
            "startup_credentials_mismatch",
        ),
        (
            recovery_hash.clone(),
            encode_hex(&DEPLOYMENT),
            [73; 32],
            "startup_credentials_integrity",
        ),
        (
            recovery_hash.clone(),
            encode_hex(&[17; 16]),
            RECOVERY_ROOT,
            "startup_credentials_integrity",
        ),
    ] {
        assert_eq!(
            recover(
                &recovery.path(),
                &hash,
                &deployment,
                &destination.path(),
                &AuthorizationKey::new(Zeroizing::new(root)),
                Zeroizing::new(REPLACEMENT_KEY),
            ),
            Err(error)
        );
        assert!(!destination.path().exists());
        assert_eq!(file_identity(&recovery.path()), retained);
    }
    for new_key in [DATA_KEY, STORAGE_KEY] {
        assert_eq!(
            recover(
                &recovery.path(),
                &recovery_hash,
                &encode_hex(&DEPLOYMENT),
                &destination.path(),
                &AuthorizationKey::new(Zeroizing::new(RECOVERY_ROOT)),
                Zeroizing::new(new_key),
            ),
            Err("startup_credentials_key_reuse")
        );
        assert!(!destination.path().exists());
        assert_eq!(file_identity(&recovery.path()), retained);
    }

    let binding = deployment_binding(&encode_hex(&DEPLOYMENT)).unwrap();
    let recovery_owner = AuthorizationKey::new(Zeroizing::new(RECOVERY_ROOT));
    let valid = open(
        std::str::from_utf8(&retained.6).unwrap(),
        &recovery_owner,
        &binding,
        Purpose::Recovery,
    )
    .unwrap();
    for scenario in 0..6 {
        let mut changed = Zeroizing::new(*valid);
        let expected = match scenario {
            0 => {
                changed[PADDING.start] = 1;
                "invalid_startup_credentials"
            }
            1 => {
                changed[STORAGE_TAG] = 2;
                "invalid_startup_credentials"
            }
            2 => {
                changed[STORAGE_REFERENCE].fill(0);
                "invalid_startup_credentials_storage"
            }
            3 => {
                changed[AUTHORIZATION_KEY].copy_from_slice(&RECOVERY_ROOT);
                "startup_credentials_key_reuse"
            }
            4 => {
                changed[STORAGE_ROOT].copy_from_slice(&RECOVERY_ROOT);
                "startup_credentials_key_reuse"
            }
            _ => {
                changed[STORAGE_ROOT].copy_from_slice(&DATA_KEY);
                "startup_credentials_key_reuse"
            }
        };
        let mut envelope = [0; ENVELOPE_BYTES];
        recovery_owner
            .seal_payload(RECOVERY_DOMAIN, &binding, &mut *changed, &mut envelope)
            .unwrap();
        let ciphertext = encode_hex(&envelope);
        recovery.write(ciphertext.as_bytes());
        let malformed = file_identity(&recovery.path());
        assert_eq!(
            recover_to(
                &recovery,
                &encode_hex(&credentials_hash(&ciphertext)),
                &destination,
            ),
            Err(expected)
        );
        assert!(!destination.path().exists());
        assert_eq!(file_identity(&recovery.path()), malformed);
    }
    recovery.write(&retained.6);
    let recovered_hash = recover_to(&recovery, &recovery_hash, &destination).unwrap();
    assert_eq!(
        load_replacement(&destination, &recovered_hash)
            .unwrap()
            .into_parts()
            .2,
        state_hash
    );
    assert_eq!(file_identity(&source.path()), source_before);
    source.assert_only_target();
    recovery.assert_only_target();
    destination.assert_only_target();
}

#[test]
fn recovery_owners_keep_sources_and_third_targets_intact_across_refusals_and_explicit_retry() {
    let source = Directory::new();
    let recovery = Directory::new();
    let state_hash = encode_hex(&[16; 32]);
    let source_hash = store_with_storage(&source, &state_hash);
    let recovery_hash = prepare_recovery_to(&source, &source_hash, &recovery).unwrap();
    for recovering in [false, true] {
        let destination = Directory::new();
        let (selected, hash) = if recovering {
            (&recovery, recovery_hash.as_str())
        } else {
            (&source, source_hash.as_str())
        };
        let operation: fn(&Directory, &str, &Directory) -> Result<String, &'static str> =
            if recovering {
                recover_to
            } else {
                prepare_recovery_to
            };
        let original = file_identity(&selected.path());
        for directory in [selected, &destination] {
            let owner = Target::open(&directory.path(), Role::StartupCredentials).unwrap();
            owner.lock().unwrap();
            assert_eq!(
                operation(selected, hash, &destination),
                Err("startup_credentials_busy")
            );
            assert!(!destination.path().exists());
            assert_eq!(file_identity(&selected.path()), original);
            drop(owner);
        }
        assert_eq!(
            operation(selected, hash, selected),
            Err("startup_credentials_invalid_target")
        );
        let alias = destination.0.join("source-alias");
        symlink(&selected.0, &alias).unwrap();
        let alias_result = if recovering {
            recover(
                &selected.path(),
                hash,
                &encode_hex(&DEPLOYMENT),
                &alias.join("startup.enc"),
                &AuthorizationKey::new(Zeroizing::new(RECOVERY_ROOT)),
                Zeroizing::new(REPLACEMENT_KEY),
            )
        } else {
            prepare_recovery(
                &selected.path(),
                hash,
                &encode_hex(&DEPLOYMENT),
                &alias.join("startup.enc"),
                &wrapping_key(),
                Zeroizing::new(RECOVERY_ROOT),
            )
        };
        assert_eq!(alias_result, Err("startup_credentials_invalid_target"));
        fs::remove_file(alias).unwrap();

        let different = Directory::new();
        let different_hash = store_with_storage(&different, &encode_hex(&[19; 32]));
        if recovering {
            let other_recovery = Directory::new();
            let other_hash =
                prepare_recovery_to(&different, &different_hash, &other_recovery).unwrap();
            recover_to(&other_recovery, &other_hash, &destination).unwrap();
        } else {
            prepare_recovery_to(&different, &different_hash, &destination).unwrap();
        }
        let third = file_identity(&destination.path());
        assert_eq!(
            operation(selected, hash, &destination),
            Err("startup_credentials_exists")
        );
        assert_eq!(file_identity(&selected.path()), original);
        assert_eq!(file_identity(&destination.path()), third);
        fs::set_permissions(destination.path(), Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            operation(selected, hash, &destination),
            Err("startup_credentials_permissions")
        );
        fs::set_permissions(destination.path(), Permissions::from_mode(0o600)).unwrap();
        assert_eq!(file_identity(&destination.path()), third);
        // Only the fixture owner removes the conflicting destination.
        fs::remove_file(destination.path()).unwrap();
        let accepted = operation(selected, hash, &destination).unwrap();
        if recovering {
            assert_eq!(
                load_replacement(&destination, &accepted)
                    .unwrap()
                    .into_parts()
                    .2,
                state_hash
            );
        } else {
            let fresh = Directory::new();
            let recovered = recover_to(&destination, &accepted, &fresh).unwrap();
            assert_eq!(
                load_replacement(&fresh, &recovered).unwrap().into_parts().2,
                state_hash
            );
            fresh.assert_only_target();
        }
        assert_eq!(file_identity(&selected.path()), original);
        selected.assert_only_target();
        destination.assert_only_target();
    }
    source.assert_only_target();
    recovery.assert_only_target();
}
