//! Publish only an independently selected storage choice after the actual
//! authorization owner has stopped. No database or new current authority exists.

use super::*;
use crate::{
    bootstrap::credentials::{BootstrapTrust, sign_bootstrap},
    bootstrap::publication::{initialize_checkpoint, load_configuration},
};
use ring::signature::{Ed25519KeyPair, KeyPair};

const TARGET_PIN: [u8; 32] = [77; 32];
const TARGET_ROOT: [u8; 32] = [78; 32];
type FileIdentity = (u64, u64, i64, i64, u32, u64, Vec<u8>);

struct Publication {
    current: Directory,
    candidate: Directory,
    state: Directory,
    configuration: Directory,
    checkpoint: Directory,
    root: String,
    configuration_hash: String,
    state_hash: String,
    binding: [u8; 32],
    old_hash: String,
    new_hash: String,
}

impl Publication {
    fn new() -> Self {
        let current = Directory::new();
        let candidate = Directory::new();
        let state = Directory::new();
        let configuration = Directory::new();
        let checkpoint = Directory::new();
        let administrator = Ed25519KeyPair::from_seed_unchecked(&[9; 32]).unwrap();
        let payload = serde_json::json!({
            "administrator":{"id":"administrator:owner","publicKey":encode_hex(administrator.public_key().as_ref())},
            "authorizationState":encode_hex(&STORE_ID),
            "authorization":[],
            "subjects":[
                {"id":"subject:alpha","credentialHash":"a".repeat(64)},
                {"id":"subject:beta","credentialHash":"b".repeat(64)},
            ],
        }).to_string();
        let proof = sign_bootstrap(&[7; 32], &payload).unwrap();
        let configuration_hash =
            encode_hex(ring::digest::digest(&ring::digest::SHA256, payload.as_bytes()).as_ref());
        configuration.write(
            serde_json::json!({"payload":payload,"signature":proof.signature})
                .to_string()
                .as_bytes(),
        );
        let trust = BootstrapTrust::from_hex(&proof.public_key, &configuration_hash).unwrap();
        initialize_checkpoint(&configuration.path(), &checkpoint.path(), &trust).unwrap();
        let bootstrap =
            load_configuration(&configuration.path(), &checkpoint.path(), &trust).unwrap();
        let binding = bootstrap.authorization_state_binding().unwrap();
        let state_hash = AuthorizationStateStore::initialize(
            &state.path(),
            &AuthorizationKey::new(Zeroizing::new(DATA_KEY)),
            &binding,
        )
        .unwrap();
        let plan = StartupCredentialsPlan::from_hex(
            &proof.public_key,
            &configuration_hash,
            &encode_hex(&STORE_ID),
            &state_hash,
            &encode_hex(&DEPLOYMENT),
        )
        .unwrap();
        let old_hash = plan
            .with_storage_reference(&encode_hex(&STORAGE_PIN))
            .unwrap()
            .store(
                &current.path(),
                &wrapping_key(),
                Zeroizing::new(DATA_KEY),
                Some(Zeroizing::new(STORAGE_KEY)),
            )
            .unwrap();
        let new_hash = StartupCredentialsPlan::from_hex(
            &proof.public_key,
            &configuration_hash,
            &encode_hex(&STORE_ID),
            &state_hash,
            &encode_hex(&DEPLOYMENT),
        )
        .unwrap()
        .with_storage_reference(&encode_hex(&TARGET_PIN))
        .unwrap()
        .store(
            &candidate.path(),
            &wrapping_key(),
            Zeroizing::new(DATA_KEY),
            Some(Zeroizing::new(TARGET_ROOT)),
        )
        .unwrap();
        Self {
            current,
            candidate,
            state,
            configuration,
            checkpoint,
            root: proof.public_key,
            configuration_hash,
            state_hash,
            binding,
            old_hash,
            new_hash,
        }
    }

    fn plan(&self, state_id: &[u8; 16], state_hash: &str) -> StartupCredentialsPlan {
        StartupCredentialsPlan::from_hex(
            &self.root,
            &self.configuration_hash,
            &encode_hex(state_id),
            state_hash,
            &encode_hex(&DEPLOYMENT),
        )
        .unwrap()
        .with_storage_reference(&encode_hex(&TARGET_PIN))
        .unwrap()
    }

    fn publish(&self) -> Result<String, &'static str> {
        StartupStoragePublication::new(&self.old_hash, &self.new_hash, &encode_hex(&DEPLOYMENT))?
            .publish(
                &self.current.path(),
                &self.candidate.path(),
                &self.state.path(),
                &self.configuration.path(),
                &self.checkpoint.path(),
                &wrapping_key(),
            )
    }

    fn identities(&self) -> Vec<(PathBuf, FileIdentity)> {
        [
            &self.current,
            &self.candidate,
            &self.state,
            &self.configuration,
            &self.checkpoint,
        ]
        .into_iter()
        .map(|directory| {
            let path = directory.path();
            let identity = file_identity(&path);
            (path, identity)
        })
        .collect()
    }

    fn refuse(&self, error: &str) {
        let identities = self.identities();
        assert_eq!(self.publish(), Err(error));
        for (path, expected) in identities {
            assert_eq!(file_identity(&path), expected);
        }
    }
}

#[test]
fn publication_waits_for_the_real_state_owner_then_retains_exact_ciphertext_and_confirms_without_rewriting()
 {
    let fixture = Publication::new();
    let key = AuthorizationKey::new(Zeroizing::new(DATA_KEY));
    let owner = AuthorizationStateStore::load(
        &fixture.state.path(),
        &fixture.state_hash,
        &key,
        &fixture.binding,
    )
    .unwrap();
    fixture.refuse("authorization_state_busy");
    drop(owner);
    let candidate = file_identity(&fixture.candidate.path());
    let state = file_identity(&fixture.state.path());
    assert_eq!(fixture.publish().unwrap(), fixture.new_hash);
    let installed = file_identity(&fixture.current.path());
    assert_eq!(installed.6, candidate.6);
    assert_eq!(installed.4 & 0o777, 0o600);
    assert_eq!(installed.5, 1);
    assert_eq!(file_identity(&fixture.candidate.path()), candidate);
    assert_eq!(file_identity(&fixture.state.path()), state);
    assert_eq!(
        load(&fixture.current, &fixture.old_hash).err(),
        Some("startup_credentials_mismatch")
    );
    assert_eq!(
        storage_unlock(&fixture.current, &fixture.new_hash).reference_hash(),
        encode_hex(&TARGET_PIN)
    );
    assert_eq!(fixture.publish().unwrap(), fixture.new_hash);
    assert_eq!(file_identity(&fixture.current.path()), installed);
    assert_eq!(
        StartupStoragePublication::new(
            &fixture.new_hash,
            &fixture.new_hash,
            &encode_hex(&DEPLOYMENT)
        )
        .unwrap()
        .publish(
            &fixture.current.path(),
            &fixture.candidate.path(),
            &fixture.state.path(),
            &fixture.configuration.path(),
            &fixture.checkpoint.path(),
            &wrapping_key(),
        )
        .unwrap(),
        fixture.new_hash
    );
    assert_eq!(file_identity(&fixture.current.path()), installed);
    // Confirmation still authenticates the actual state. A later committed
    // administrator choice cannot be waived because NEW is already installed.
    let mut owner = AuthorizationStateStore::load(
        &fixture.state.path(),
        &fixture.state_hash,
        &key,
        &fixture.binding,
    )
    .unwrap();
    let next = owner.prepare(false, &key).unwrap();
    owner.commit(&next, &key).unwrap();
    drop(owner);
    fixture.refuse("authorization_state_mismatch");
    assert_eq!(file_identity(&fixture.current.path()), installed);
    fs::remove_file(fixture.candidate.path()).unwrap();
    assert_eq!(fixture.publish(), Err("startup_credentials_unavailable"));
    assert_eq!(file_identity(&fixture.current.path()), installed);
}

#[test]
fn publication_refuses_identity_changes_and_unauthenticated_deployment_state_or_configuration_before_correction()
 {
    let mut fixture = Publication::new();
    let original = file_identity(&fixture.current.path());
    let candidate = file_identity(&fixture.candidate.path());
    for (state_id, state_hash, data_key, error) in [
        (
            STORE_ID,
            encode_hex(&[91; 32]),
            DATA_KEY,
            "authorization_state_mismatch",
        ),
        (
            [92; 16],
            fixture.state_hash.clone(),
            DATA_KEY,
            "startup_credentials_state_mismatch",
        ),
        (
            STORE_ID,
            fixture.state_hash.clone(),
            [93; 32],
            "authorization_state_integrity",
        ),
    ] {
        let invalid = Directory::new();
        let hash = fixture
            .plan(&state_id, &state_hash)
            .store(
                &invalid.path(),
                &wrapping_key(),
                Zeroizing::new(data_key),
                Some(Zeroizing::new(TARGET_ROOT)),
            )
            .unwrap();
        let before = fixture.identities();
        assert_eq!(
            StartupStoragePublication::new(&fixture.old_hash, &hash, &encode_hex(&DEPLOYMENT))
                .unwrap()
                .publish(
                    &fixture.current.path(),
                    &invalid.path(),
                    &fixture.state.path(),
                    &fixture.configuration.path(),
                    &fixture.checkpoint.path(),
                    &wrapping_key(),
                ),
            Err(error)
        );
        for (path, expected) in before {
            assert_eq!(file_identity(&path), expected);
        }
    }
    let retained_old = fixture.old_hash.clone();
    for (root, state_id, data_key) in [
        (encode_hex(&[94; 32]), STORE_ID, DATA_KEY),
        (fixture.root.clone(), [95; 16], DATA_KEY),
        (fixture.root.clone(), STORE_ID, [96; 32]),
    ] {
        let changed = Directory::new();
        let changed_hash = StartupCredentialsPlan::from_hex(
            &root,
            &fixture.configuration_hash,
            &encode_hex(&state_id),
            &fixture.state_hash,
            &encode_hex(&DEPLOYMENT),
        )
        .unwrap()
        .with_storage_reference(&encode_hex(&STORAGE_PIN))
        .unwrap()
        .store(
            &changed.path(),
            &wrapping_key(),
            Zeroizing::new(data_key),
            Some(Zeroizing::new(STORAGE_KEY)),
        )
        .unwrap();
        fixture.current.write(&fs::read(changed.path()).unwrap());
        fixture.old_hash = changed_hash;
        fixture.refuse("startup_credentials_transition_invalid");
    }
    fixture.current.write(&original.6);
    fixture.old_hash = retained_old;
    let wrong = AuthorizationKey::new(Zeroizing::new([95; 32]));
    assert_eq!(
        StartupStoragePublication::new(
            &fixture.old_hash,
            &fixture.new_hash,
            &encode_hex(&DEPLOYMENT)
        )
        .unwrap()
        .publish(
            &fixture.current.path(),
            &fixture.candidate.path(),
            &fixture.state.path(),
            &fixture.configuration.path(),
            &fixture.checkpoint.path(),
            &wrong,
        ),
        Err("startup_credentials_integrity")
    );
    assert_eq!(
        StartupStoragePublication::new(
            &fixture.old_hash,
            &fixture.new_hash,
            &encode_hex(&[96; 16])
        )
        .unwrap()
        .publish(
            &fixture.current.path(),
            &fixture.candidate.path(),
            &fixture.state.path(),
            &fixture.configuration.path(),
            &fixture.checkpoint.path(),
            &wrapping_key(),
        ),
        Err("startup_credentials_integrity")
    );
    let configuration = fs::read(fixture.configuration.path()).unwrap();
    let mut invalid: serde_json::Value = serde_json::from_slice(&configuration).unwrap();
    invalid["signature"] = "0".repeat(128).into();
    fixture.configuration.write(invalid.to_string().as_bytes());
    fixture.refuse("bootstrap_verification_failed");
    fixture.configuration.write(&configuration);
    // The fixed entry may still carry old configuration/state expectations.
    // NEW is independently selected and authenticated against the real files.
    let stale = Directory::new();
    fixture.old_hash = StartupCredentialsPlan::from_hex(
        &fixture.root,
        &encode_hex(&[97; 32]),
        &encode_hex(&STORE_ID),
        &encode_hex(&[98; 32]),
        &encode_hex(&DEPLOYMENT),
    )
    .unwrap()
    .with_storage_reference(&encode_hex(&STORAGE_PIN))
    .unwrap()
    .store(
        &stale.path(),
        &wrapping_key(),
        Zeroizing::new(DATA_KEY),
        Some(Zeroizing::new(STORAGE_KEY)),
    )
    .unwrap();
    fixture.current.write(&fs::read(stale.path()).unwrap());
    assert_eq!(fixture.publish().unwrap(), fixture.new_hash);
    assert_eq!(file_identity(&fixture.candidate.path()), candidate);
}

#[test]
fn publication_advances_acknowledged_expectations_at_the_original_entry_without_changing_storage() {
    let mut fixture = Publication::new();
    let key = AuthorizationKey::new(Zeroizing::new(DATA_KEY));
    let mut owner = AuthorizationStateStore::load(
        &fixture.state.path(),
        &fixture.state_hash,
        &key,
        &fixture.binding,
    )
    .unwrap();
    let next = owner.prepare(false, &key).unwrap();
    owner.commit(&next, &key).unwrap();
    drop(owner);
    let candidate = Directory::new();
    let hash = update_expectations(
        &fixture.current.path(),
        &fixture.old_hash,
        &encode_hex(&DEPLOYMENT),
        &candidate.path(),
        StartupExpectations::from_hex(&fixture.configuration_hash, next.hash()).unwrap(),
        &wrapping_key(),
    )
    .unwrap();
    fixture.candidate = candidate;
    fixture.new_hash = hash;
    assert_eq!(fixture.publish().unwrap(), fixture.new_hash);
    assert_eq!(
        storage_unlock(&fixture.current, &fixture.new_hash).reference_hash(),
        encode_hex(&STORAGE_PIN)
    );
    let installed = file_identity(&fixture.current.path());
    assert_eq!(fixture.publish().unwrap(), fixture.new_hash);
    assert_eq!(file_identity(&fixture.current.path()), installed);
}

#[test]
fn publication_refuses_third_current_directory_aliases_leases_and_insecure_files_without_overwriting()
 {
    let mut fixture = Publication::new();
    let current = file_identity(&fixture.current.path());
    let candidate = file_identity(&fixture.candidate.path());
    let third = Directory::new();
    fixture
        .plan(&STORE_ID, &fixture.state_hash)
        .store(
            &third.path(),
            &wrapping_key(),
            Zeroizing::new(DATA_KEY),
            Some(Zeroizing::new([97; 32])),
        )
        .unwrap();
    fixture.current.write(&fs::read(third.path()).unwrap());
    fixture.refuse("startup_credentials_mismatch");
    fixture.current.write(&current.6);
    for directory in [&fixture.current, &fixture.candidate] {
        let lease = File::open(&directory.0).unwrap();
        lease.try_lock().unwrap();
        fixture.refuse("startup_credentials_busy");
        drop(lease);
    }
    fs::set_permissions(fixture.candidate.path(), Permissions::from_mode(0o644)).unwrap();
    fixture.refuse("startup_credentials_permissions");
    fs::set_permissions(fixture.candidate.path(), Permissions::from_mode(0o600)).unwrap();
    let publication = StartupStoragePublication::new(
        &fixture.old_hash,
        &fixture.new_hash,
        &encode_hex(&DEPLOYMENT),
    )
    .unwrap();
    for alias in [
        &fixture.current.path(),
        &fixture.state.path(),
        &fixture.configuration.path(),
        &fixture.checkpoint.path(),
    ] {
        assert_eq!(
            publication.publish(
                &fixture.current.path(),
                alias,
                &fixture.state.path(),
                &fixture.configuration.path(),
                &fixture.checkpoint.path(),
                &wrapping_key()
            ),
            Err("startup_credentials_invalid_target")
        );
    }
    let unselected = Directory::new();
    let hash = StartupCredentialsPlan::from_hex(
        &fixture.root,
        &fixture.configuration_hash,
        &encode_hex(&STORE_ID),
        &fixture.state_hash,
        &encode_hex(&DEPLOYMENT),
    )
    .unwrap()
    .store(
        &unselected.path(),
        &wrapping_key(),
        Zeroizing::new(DATA_KEY),
        None,
    )
    .unwrap();
    fixture.new_hash = hash.clone();
    assert_eq!(fixture.publish(), Err("startup_credentials_mismatch"));
    assert_eq!(
        StartupStoragePublication::new(
            &fixture.old_hash,
            &fixture.new_hash,
            &encode_hex(&DEPLOYMENT)
        )
        .unwrap()
        .publish(
            &fixture.current.path(),
            &unselected.path(),
            &fixture.state.path(),
            &fixture.configuration.path(),
            &fixture.checkpoint.path(),
            &wrapping_key(),
        ),
        Err("startup_credentials_storage_required")
    );
    fixture.new_hash =
        encode_hex(ring::digest::digest(&ring::digest::SHA256, &candidate.6).as_ref());
    fixture.current.write(&fs::read(unselected.path()).unwrap());
    let old_hash = std::mem::replace(&mut fixture.old_hash, hash);
    fixture.refuse("startup_credentials_storage_required");
    fixture.current.write(&current.6);
    fixture.old_hash = old_hash;
    assert_eq!(fixture.publish().unwrap(), fixture.new_hash);
    assert_eq!(file_identity(&fixture.candidate.path()), candidate);
}
