//! Local snapshot release with real signed/ready/encrypted current state.
//! The old recovery root is dropped after preparation, never needed for release.

use super::*;
use crate::{
    bootstrap::credentials::{
        BootstrapConfiguration, BootstrapTrust, seal_authorization_payload, sign_bootstrap,
    },
    bootstrap::publication::initialize_checkpoint,
};
use ring::{
    rand::{SecureRandom, SystemRandom},
    signature::{Ed25519KeyPair, KeyPair},
};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink},
    path::PathBuf,
};

const DEPLOYMENT: [u8; 16] = [0x36; 16];
const STATE_ID: [u8; 16] = [0x37; 16];
const WRAP: [u8; 32] = [0x72; 32];
const AUTHORIZATION: [u8; 32] = [0x73; 32];
const STORAGE: [u8; 32] = [0x74; 32];
const NEW_ROOT: [u8; 32] = [0x75; 32];
type FileIdentity = (u64, u64, i64, i64, Vec<u8>);

struct Fixture {
    directory: PathBuf,
    source: PathBuf,
    replacement: PathBuf,
    obsolete: PathBuf,
    state: PathBuf,
    configuration: PathBuf,
    checkpoint: PathBuf,
    source_hash: String,
    replacement_hash: String,
    obsolete_hash: String,
    state_hash: String,
    state_binding: [u8; 32],
}

fn key(bytes: [u8; 32]) -> AuthorizationKey {
    AuthorizationKey::new(Zeroizing::new(bytes))
}

fn write_private(path: &Path, bytes: &[u8]) {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(bytes).unwrap();
    file.set_permissions(fs::Permissions::from_mode(0o600))
        .unwrap();
}

fn identity(path: &Path) -> FileIdentity {
    let metadata = fs::metadata(path).unwrap();
    (
        metadata.dev(),
        metadata.ino(),
        metadata.mtime(),
        metadata.mtime_nsec(),
        fs::read(path).unwrap(),
    )
}

impl Fixture {
    fn new() -> Self {
        let random = SystemRandom::new();
        let mut identifier = [0; 16];
        random.fill(&mut identifier).unwrap();
        let directory = std::env::temp_dir().join(format!(
            "ekdys-startup-retirement-{:032x}",
            u128::from_ne_bytes(identifier)
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        for name in [
            "source",
            "replacement",
            "obsolete",
            "state",
            "configuration",
            "checkpoint",
            "other",
        ] {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(directory.join(name))
                .unwrap();
        }
        let source = directory.join("source/startup.enc");
        let replacement = directory.join("replacement/recovery.enc");
        let obsolete = directory.join("obsolete/recovery.enc");
        let state = directory.join("state/current.enc");
        let configuration = directory.join("configuration/config.json");
        let checkpoint = directory.join("checkpoint/ready.json");
        let signing = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let administrator = Ed25519KeyPair::from_seed_unchecked(&[9; 32]).unwrap();
        let public_root = encode_hex(signing.public_key().as_ref());
        let mut payload = serde_json::json!({
            "administrator":{"id":"administrator:owner","publicKey":encode_hex(administrator.public_key().as_ref())},
            "authorizationState":encode_hex(&STATE_ID),
            "authorization":[],
            "subjects":[
                {"id":"subject:alpha","credentialHash":"a".repeat(64)},
                {"id":"subject:beta","credentialHash":"b".repeat(64)},
            ],
        });
        let policy =
            seal_authorization_payload(&public_root, &payload.to_string(), &key(AUTHORIZATION), 1)
                .unwrap();
        payload["authorization"] = serde_json::json!({"sealed":policy});
        let payload = payload.to_string();
        let proof = sign_bootstrap(&[7; 32], &payload).unwrap();
        let configuration_hash = encode_hex(digest(&SHA256, payload.as_bytes()).as_ref());
        let raw = serde_json::json!({"payload":payload,"signature":proof.signature}).to_string();
        write_private(&configuration, raw.as_bytes());
        let trust = BootstrapTrust::from_hex(&public_root, &configuration_hash).unwrap();
        initialize_checkpoint(&configuration, &checkpoint, &trust).unwrap();
        let bootstrap = BootstrapConfiguration::from_json(&raw, &trust).unwrap();
        let state_binding = bootstrap.authorization_state_binding().unwrap();
        let state_hash =
            AuthorizationStateStore::initialize(&state, &key(AUTHORIZATION), &state_binding)
                .unwrap();
        let source_hash = StartupCredentialsPlan::from_hex(
            &public_root,
            &configuration_hash,
            &encode_hex(&STATE_ID),
            &state_hash,
            &encode_hex(&DEPLOYMENT),
        )
        .unwrap()
        .with_storage_reference(&encode_hex(&[0x76; 32]))
        .unwrap()
        .store(
            &source,
            &key(WRAP),
            Zeroizing::new(AUTHORIZATION),
            Some(Zeroizing::new(STORAGE)),
        )
        .unwrap();
        let mut old_root = Zeroizing::new([0; 32]);
        random.fill(old_root.as_mut()).unwrap();
        let obsolete_hash = super::super::prepare_recovery(
            &source,
            &source_hash,
            &encode_hex(&DEPLOYMENT),
            &obsolete,
            &key(WRAP),
            old_root,
        )
        .unwrap();
        let replacement_hash = super::super::prepare_recovery(
            &source,
            &source_hash,
            &encode_hex(&DEPLOYMENT),
            &replacement,
            &key(WRAP),
            Zeroizing::new(NEW_ROOT),
        )
        .unwrap();
        Self {
            directory,
            source,
            replacement,
            obsolete,
            state,
            configuration,
            checkpoint,
            source_hash,
            replacement_hash,
            obsolete_hash,
            state_hash,
            state_binding,
        }
    }

    fn plan(&self) -> StartupSnapshotRetirement<'_> {
        StartupSnapshotRetirement::new(
            (&self.source, &self.source_hash),
            (&self.replacement, &self.replacement_hash),
            (&self.obsolete, &self.obsolete_hash),
            &encode_hex(&DEPLOYMENT),
        )
        .unwrap()
    }

    fn retire_with(&self, root: [u8; 32]) -> Result<(), &'static str> {
        self.plan().retire(
            &self.state,
            &self.configuration,
            &self.checkpoint,
            &key(WRAP),
            Zeroizing::new(root),
        )
    }

    fn retire(&self) -> Result<(), &'static str> {
        self.retire_with(NEW_ROOT)
    }

    fn preserved(&self) -> Vec<(PathBuf, FileIdentity)> {
        [
            &self.source,
            &self.replacement,
            &self.state,
            &self.configuration,
            &self.checkpoint,
        ]
        .into_iter()
        .map(|path| (path.clone(), identity(path)))
        .collect()
    }

    fn assert_preserved(&self, files: Vec<(PathBuf, FileIdentity)>) {
        for (path, expected) in files {
            assert_eq!(identity(&path), expected);
        }
    }

    fn replace_recovery_payload(
        &mut self,
        mut plaintext: Zeroizing<[u8; PLAINTEXT_BYTES]>,
        purpose: Purpose,
    ) {
        let mut envelope = [0; ENVELOPE_BYTES];
        key(NEW_ROOT)
            .seal_payload(
                purpose.domain(),
                &deployment_binding(&encode_hex(&DEPLOYMENT)).unwrap(),
                &mut *plaintext,
                &mut envelope,
            )
            .unwrap();
        let ciphertext = encode_hex(&envelope);
        write_private(&self.replacement, ciphertext.as_bytes());
        self.replacement_hash = encode_hex(&credentials_hash(&ciphertext));
    }

    fn source_plaintext(&self) -> Zeroizing<[u8; PLAINTEXT_BYTES]> {
        open(
            &fs::read_to_string(&self.source).unwrap(),
            &key(WRAP),
            &deployment_binding(&encode_hex(&DEPLOYMENT)).unwrap(),
            Purpose::Startup,
        )
        .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.directory)
            .expect("remove only the owned startup-retirement fixture");
    }
}

#[test]
fn current_source_and_equivalent_recovery_allow_local_release_and_missing_name_confirmation_without_rewrite()
 {
    let fixture = Fixture::new();
    let preserved = fixture.preserved();
    assert_eq!(fixture.retire(), Ok(()));
    assert!(!fixture.obsolete.exists());
    fixture.assert_preserved(preserved);
    let preserved = fixture.preserved();
    assert_eq!(fixture.retire(), Ok(()));
    fixture.assert_preserved(preserved);
    let restored = fixture.directory.join("other/restored.enc");
    let hash = super::super::recover(
        &fixture.replacement,
        &fixture.replacement_hash,
        &encode_hex(&DEPLOYMENT),
        &restored,
        &key(NEW_ROOT),
        Zeroizing::new([0x77; 32]),
    )
    .unwrap();
    let credentials =
        StartupCredentials::load(&restored, &hash, &encode_hex(&DEPLOYMENT), &key([0x77; 32]))
            .unwrap();
    let (_, state_id, state_hash, authorization_key, storage) = credentials.into_parts();
    assert_eq!(state_id, STATE_ID);
    assert_eq!(state_hash, fixture.state_hash);
    assert!(storage.is_some());
    let owner = AuthorizationStateStore::load(
        &fixture.state,
        &state_hash,
        &authorization_key,
        &fixture.state_binding,
    )
    .unwrap();
    assert!(owner.state().locked());
}

#[test]
fn wrong_recovery_pin_key_domain_and_full_payload_never_release_the_selected_old_file() {
    let mut fixture = Fixture::new();
    let old = identity(&fixture.obsolete);
    let good = identity(&fixture.replacement);
    let good_pin = fixture.replacement_hash.clone();
    for root in [WRAP, AUTHORIZATION, STORAGE, [0x78; 32]] {
        let expected = if root == WRAP {
            "startup_credentials_key_reuse"
        } else {
            "startup_credentials_integrity"
        };
        assert_eq!(fixture.retire_with(root), Err(expected));
        assert_eq!(identity(&fixture.obsolete), old);
    }
    fixture.replacement_hash = "a".repeat(64);
    assert_eq!(fixture.retire(), Err("startup_credentials_mismatch"));
    fixture.replacement_hash = good_pin.clone();
    for purpose in [Purpose::Startup, Purpose::Recovery] {
        let mut plaintext = fixture.source_plaintext();
        if matches!(purpose, Purpose::Recovery) {
            plaintext[STORAGE_REFERENCE.start] ^= 1;
        }
        fixture.replace_recovery_payload(plaintext, purpose);
        assert_eq!(
            fixture.retire(),
            Err(if matches!(purpose, Purpose::Startup) {
                "startup_credentials_integrity"
            } else {
                "startup_credentials_transition_invalid"
            })
        );
        assert_eq!(identity(&fixture.obsolete), old);
    }
    for offset in [AUTHORIZATION_KEY.start, STORAGE_ROOT.start] {
        let mut plaintext = fixture.source_plaintext();
        plaintext[offset..offset + 32].copy_from_slice(&NEW_ROOT);
        fixture.replace_recovery_payload(plaintext, Purpose::Recovery);
        assert_eq!(fixture.retire(), Err("startup_credentials_key_reuse"));
        assert_eq!(identity(&fixture.obsolete), old);
    }
    write_private(&fixture.replacement, &good.4);
    fixture.replacement_hash = good_pin;
    fs::remove_file(&fixture.replacement).unwrap();
    assert_eq!(fixture.retire(), Err("startup_credentials_unavailable"));
    assert_eq!(identity(&fixture.obsolete), old);
    write_private(&fixture.replacement, &good.4);
    assert_eq!(fixture.retire(), Ok(()));
}

#[test]
fn obsolete_third_content_and_invalid_selected_encoding_are_never_deleted_before_exact_release() {
    let mut fixture = Fixture::new();
    let old = identity(&fixture.obsolete);
    write_private(&fixture.obsolete, b"third content");
    assert_eq!(fixture.retire(), Err("startup_credentials_mismatch"));
    assert_eq!(fs::read(&fixture.obsolete).unwrap(), b"third content");
    let invalid = "z".repeat(CIPHERTEXT_CHARS);
    write_private(&fixture.obsolete, invalid.as_bytes());
    let selected = fixture.obsolete_hash.clone();
    fixture.obsolete_hash = encode_hex(&credentials_hash(&invalid));
    assert_eq!(fixture.retire(), Err("invalid_startup_credentials"));
    assert_eq!(fs::read_to_string(&fixture.obsolete).unwrap(), invalid);
    write_private(&fixture.obsolete, &old.4);
    fixture.obsolete_hash = selected;
    assert_eq!(fixture.retire(), Ok(()));
}

#[test]
fn real_state_ownership_and_newer_current_state_refuse_release_until_explicit_snapshot_update() {
    let mut fixture = Fixture::new();
    let authorization = key(AUTHORIZATION);
    let mut owner = AuthorizationStateStore::load(
        &fixture.state,
        &fixture.state_hash,
        &authorization,
        &fixture.state_binding,
    )
    .unwrap();
    let old = identity(&fixture.obsolete);
    assert_eq!(fixture.retire(), Err("authorization_state_busy"));
    let candidate = owner.prepare(false, &authorization).unwrap();
    owner.commit(&candidate, &authorization).unwrap();
    drop(owner);
    assert_eq!(fixture.retire(), Err("authorization_state_mismatch"));
    assert_eq!(identity(&fixture.obsolete), old);
    let state_hash = candidate.hash().to_owned();
    let updated_path = fixture.directory.join("other/updated.enc");
    let source = fixture.source_plaintext();
    let configuration_hash = encode_hex(&source[CONFIGURATION_HASH]);
    let hash = super::super::update_expectations(
        &fixture.source,
        &fixture.source_hash,
        &encode_hex(&DEPLOYMENT),
        &updated_path,
        StartupExpectations::from_hex(&configuration_hash, &state_hash).unwrap(),
        &key(WRAP),
    )
    .unwrap();
    fs::remove_file(&fixture.source).unwrap();
    fs::rename(&updated_path, &fixture.source).unwrap();
    fixture.source_hash = hash;
    assert_eq!(
        fixture.retire(),
        Err("startup_credentials_transition_invalid")
    );
    fs::remove_file(&fixture.replacement).unwrap();
    fixture.replacement_hash = super::super::prepare_recovery(
        &fixture.source,
        &fixture.source_hash,
        &encode_hex(&DEPLOYMENT),
        &fixture.replacement,
        &key(WRAP),
        Zeroizing::new(NEW_ROOT),
    )
    .unwrap();
    assert_eq!(fixture.retire(), Ok(()));
}

#[test]
fn directory_busy_links_and_replaced_file_identity_refuse_then_fresh_release_recovers() {
    let fixture = Fixture::new();
    let old = identity(&fixture.obsolete);
    for path in [&fixture.source, &fixture.replacement, &fixture.obsolete] {
        let owner = Target::open(path, Role::StartupCredentials).unwrap();
        owner.lock().unwrap();
        assert_eq!(fixture.retire(), Err("startup_credentials_busy"));
        drop(owner);
        assert_eq!(identity(&fixture.obsolete), old);
    }
    let alias = fixture.directory.join("other/alias.enc");
    fs::hard_link(&fixture.obsolete, &alias).unwrap();
    assert_eq!(fixture.retire(), Err("startup_credentials_invalid_target"));
    fs::remove_file(&alias).unwrap();
    fs::rename(&fixture.obsolete, &alias).unwrap();
    symlink(&alias, &fixture.obsolete).unwrap();
    assert_eq!(fixture.retire(), Err("startup_credentials_invalid_target"));
    fs::remove_file(&fixture.obsolete).unwrap();
    fs::rename(&alias, &fixture.obsolete).unwrap();
    let selected = Target::open(&fixture.obsolete, Role::StartupCredentials).unwrap();
    selected.lock().unwrap();
    let (old_fd, _) = selected.read().unwrap();
    fs::rename(&fixture.obsolete, &alias).unwrap();
    write_private(&fixture.obsolete, &old.4);
    assert_eq!(
        selected.remove_verified(&old_fd),
        Err("startup_credentials_invalid_target")
    );
    assert!(fixture.obsolete.is_file());
    drop(selected);
    assert_eq!(fixture.retire(), Ok(()));
    assert!(alias.is_file());
}

#[test]
fn public_selections_reject_equal_pins_directory_aliases_and_other_owner_deletion_roles() {
    let fixture = Fixture::new();
    for pin in [&fixture.source_hash, &fixture.replacement_hash] {
        assert_eq!(
            StartupSnapshotRetirement::new(
                (&fixture.source, &fixture.source_hash),
                (&fixture.replacement, &fixture.replacement_hash),
                (&fixture.obsolete, pin),
                &encode_hex(&DEPLOYMENT)
            )
            .err(),
            Some("startup_credentials_invalid_target")
        );
    }
    let alias = fixture.directory.join("replacement/./other.enc");
    let plan = StartupSnapshotRetirement::new(
        (&fixture.source, &fixture.source_hash),
        (&fixture.replacement, &fixture.replacement_hash),
        (&alias, &fixture.obsolete_hash),
        &encode_hex(&DEPLOYMENT),
    )
    .unwrap();
    assert_eq!(
        plan.validate_location(&fixture.state, &fixture.configuration, &fixture.checkpoint),
        Err("startup_credentials_invalid_target")
    );
    for (path, role, error) in [
        (
            &fixture.state,
            Role::AuthorizationState,
            "authorization_state_invalid_target",
        ),
        (
            &fixture.configuration,
            Role::Configuration,
            "credential_publication_invalid_target",
        ),
        (
            &fixture.checkpoint,
            Role::Checkpoint,
            "credential_checkpoint_invalid_target",
        ),
    ] {
        let target = Target::open(path, role).unwrap();
        let (file, _) = target.read().unwrap();
        assert_eq!(target.remove_verified(&file), Err(error));
        assert!(path.is_file());
    }
    assert_eq!(fixture.retire(), Ok(()));
}
