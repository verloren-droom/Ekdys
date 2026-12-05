use super::*;
use crate::bootstrap::provider::{StartupKeyPurpose, StartupKeyRequest, StartupProviderTrust};
use std::{
    fs::{self, DirBuilder, OpenOptions, Permissions},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

const DEPLOYMENT_ID: [u8; 16] = [19; 16];
const SNAPSHOT_HASH: [u8; 32] = [31; 32];
const MASTER: [u8; 32] = [43; 32];
const NEW_MASTER: [u8; 32] = [83; 32];
const SIGNING_SEED: [u8; 32] = [59; 32];
const SUPPLIED_ROOT: [u8; 32] = [71; 32];
const CALLER_SEED: [u8; 32] = [101; 32];
const NORMAL: &str = "startup,storage,state-recovery,maintenance";

#[path = "call_tests.rs"]
mod call_tests;
#[path = "identity_tests.rs"]
mod identity_tests;
#[path = "refusal_tests.rs"]
mod refusal_tests;
#[path = "root_tests.rs"]
mod root_tests;
#[path = "snapshot_tests.rs"]
mod snapshot_tests;

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "ekdys-provider-record-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("provider directory creation failed: {error}"),
            }
        }
    }

    fn path(&self) -> PathBuf {
        self.0.join("provider.enc")
    }

    fn write_ciphertext(&self, ciphertext: &[u8]) {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(self.path())
            .unwrap();
        file.write_all(ciphertext).unwrap();
        file.set_permissions(Permissions::from_mode(0o600)).unwrap();
    }

    fn assert_only_record(&self) {
        let entries: Vec<_> = fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, [std::ffi::OsString::from("provider.enc")]);
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let result = fs::remove_dir_all(&self.0);
        if !std::thread::panicking() {
            result.expect("provider directory cleanup failed");
        }
    }
}

fn master() -> AuthorizationKey {
    AuthorizationKey::new(Zeroizing::new(MASTER))
}

fn plan(purposes: &str) -> ProviderRecordPlan {
    ProviderRecordPlan::from_hex(
        &encode_hex(&DEPLOYMENT_ID),
        &encode_hex(&SNAPSHOT_HASH),
        purposes,
        &caller_public_key(),
    )
    .unwrap()
}

fn store(directory: &Directory, purposes: &str) -> ProviderRecordReceipt {
    plan(purposes)
        .store(
            &directory.path(),
            &master(),
            Zeroizing::new(SIGNING_SEED),
            Zeroizing::new(SUPPLIED_ROOT),
        )
        .unwrap()
}

fn request(receipt: &ProviderRecordReceipt, purpose: StartupKeyPurpose) -> StartupKeyRequest {
    StartupKeyRequest::from_hex(
        purpose,
        &encode_hex(&SNAPSHOT_HASH),
        &encode_hex(&DEPLOYMENT_ID),
        StartupProviderTrust::from_hex(&receipt.provider_public_key).unwrap(),
    )
    .unwrap()
}

fn caller_public_key() -> String {
    public_key(&CALLER_SEED).unwrap()
}

// This privileged test-only signer deliberately approves adverse selections so
// the record owner still exercises its own independent pin and purpose checks.
// Production callers must use ProviderCallPolicy with independent expectations.
fn respond_selected(
    path: &Path,
    record_hash: &str,
    deployment: &str,
    master: &AuthorizationKey,
    request: &[u8; provider::REQUEST_BYTES],
) -> Result<Zeroizing<[u8; provider::RESPONSE_BYTES]>, &'static str> {
    let pending = ProviderCallPlan::from_hex(record_hash, deployment, &caller_public_key())?
        .challenge(request)?;
    let pair = Ed25519KeyPair::from_seed_unchecked(&CALLER_SEED).unwrap();
    let mut message = b"Ekdys provider caller proof\0\x01".to_vec();
    message.extend_from_slice(pending.challenge());
    let proof = pair.sign(&message);
    let proof: &[u8; 64] = proof.as_ref().try_into().unwrap();
    super::respond(path, master, pending.authorize(proof)?)
}

fn response(
    directory: &Directory,
    receipt: &ProviderRecordReceipt,
    request: &StartupKeyRequest,
) -> Result<Zeroizing<[u8; provider::RESPONSE_BYTES]>, &'static str> {
    respond_selected(
        &directory.path(),
        &receipt.record_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &master(),
        &request.encode(),
    )
}

fn identity(path: &Path) -> (u64, u64, i64, i64, u32, u64, Vec<u8>) {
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

fn accepts_root(request: StartupKeyRequest, response: Zeroizing<[u8; 192]>) {
    let key = request.accept(response).unwrap();
    assert!(key.matches_key(&SUPPLIED_ROOT));
}

fn rewrap_record(
    source: &Directory,
    receipt: &ProviderRecordReceipt,
    destination: &Directory,
) -> Result<ProviderRecordReceipt, &'static str> {
    rewrap(
        &source.path(),
        &receipt.record_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &master(),
        &destination.path(),
        Zeroizing::new(NEW_MASTER),
    )
}

fn authenticated_refusal(
    directory: &Directory,
    request: &StartupKeyRequest,
    mut plaintext: Zeroizing<[u8; PLAINTEXT_BYTES]>,
    expected: &'static str,
) {
    let mut envelope = [0; ENVELOPE_BYTES];
    master()
        .seal_payload(
            DOMAIN,
            &bind_deployment(&DEPLOYMENT_ID),
            &mut *plaintext,
            &mut envelope,
        )
        .unwrap();
    let ciphertext = encode_hex(&envelope);
    directory.write_ciphertext(ciphertext.as_bytes());
    assert_eq!(
        respond_selected(
            &directory.path(),
            &encode_hex(&record_hash(&ciphertext)),
            &encode_hex(&DEPLOYMENT_ID),
            &master(),
            &request.encode()
        )
        .err(),
        Some(expected)
    );
    assert_eq!(fs::read(directory.path()).unwrap(), ciphertext.as_bytes());
}

#[test]
fn encrypted_record_supplies_explicit_normal_purposes_without_rewriting_and_new_requests_reject_replay()
 {
    let directory = Directory::new();
    let receipt = store(&directory, NORMAL);
    assert_eq!(fs::read(directory.path()).unwrap().len(), CIPHERTEXT_CHARS);
    let retained = identity(&directory.path());
    let same = store(&directory, "maintenance,startup,state-recovery,storage");
    assert_eq!(same.record_hash, receipt.record_hash);
    assert_eq!(same.provider_public_key, receipt.provider_public_key);
    assert_eq!(identity(&directory.path()), retained);

    for purpose in [
        StartupKeyPurpose::Startup,
        StartupKeyPurpose::Storage,
        StartupKeyPurpose::StateRecovery,
        StartupKeyPurpose::Maintenance,
    ] {
        let first = request(&receipt, purpose);
        let signed = response(&directory, &receipt, &first).unwrap();
        let fresh = request(&receipt, purpose);
        assert_eq!(
            fresh.accept(Zeroizing::new(*signed)).err(),
            Some("startup_provider_challenge")
        );
        accepts_root(first, signed);
        let fresh = request(&receipt, purpose);
        let signed = response(&directory, &receipt, &fresh).unwrap();
        accepts_root(fresh, signed);
        assert_eq!(identity(&directory.path()), retained);
    }
    let recovery = request(&receipt, StartupKeyPurpose::Recovery);
    assert_eq!(
        response(&directory, &receipt, &recovery).err(),
        Some("provider_record_request")
    );
    let ciphertext = fs::read(directory.path()).unwrap();
    for secret in [MASTER, SIGNING_SEED, SUPPLIED_ROOT] {
        assert!(
            !ciphertext
                .windows(secret.len())
                .any(|value| value == secret)
        );
        for encoded in [encode_hex(&secret), encode_hex(&secret).to_uppercase()] {
            assert!(
                !ciphertext
                    .windows(encoded.len())
                    .any(|value| value == encoded.as_bytes())
            );
        }
    }
    directory.assert_only_record();
}

#[test]
fn wrong_master_selection_purpose_and_deployment_preserve_the_record_then_fresh_supply_recovers() {
    let directory = Directory::new();
    let receipt = store(&directory, "storage");
    let retained = identity(&directory.path());
    let original = request(&receipt, StartupKeyPurpose::Storage);
    assert_eq!(
        respond_selected(
            &directory.path(),
            &receipt.record_hash,
            &encode_hex(&DEPLOYMENT_ID),
            &AuthorizationKey::new(Zeroizing::new([44; 32])),
            &original.encode()
        )
        .err(),
        Some("provider_record_integrity")
    );
    assert_eq!(
        respond_selected(
            &directory.path(),
            &encode_hex(&[11; 32]),
            &encode_hex(&DEPLOYMENT_ID),
            &master(),
            &original.encode()
        )
        .err(),
        Some("provider_record_mismatch")
    );
    let wrong_pin = StartupKeyRequest::from_hex(
        StartupKeyPurpose::Storage,
        &encode_hex(&[32; 32]),
        &encode_hex(&DEPLOYMENT_ID),
        StartupProviderTrust::from_hex(&receipt.provider_public_key).unwrap(),
    )
    .unwrap();
    assert_eq!(
        response(&directory, &receipt, &wrong_pin).err(),
        Some("provider_record_request")
    );
    let other_deployment = [20; 16];
    let wrong_deployment = StartupKeyRequest::from_hex(
        StartupKeyPurpose::Storage,
        &encode_hex(&SNAPSHOT_HASH),
        &encode_hex(&other_deployment),
        StartupProviderTrust::from_hex(&receipt.provider_public_key).unwrap(),
    )
    .unwrap();
    assert_eq!(
        response(&directory, &receipt, &wrong_deployment).err(),
        Some("provider_record_request")
    );
    assert_eq!(
        respond_selected(
            &directory.path(),
            &receipt.record_hash,
            &encode_hex(&other_deployment),
            &master(),
            &wrong_deployment.encode()
        )
        .err(),
        Some("provider_record_integrity")
    );
    let wrong_purpose = request(&receipt, StartupKeyPurpose::Maintenance);
    assert_eq!(
        response(&directory, &receipt, &wrong_purpose).err(),
        Some("provider_record_request")
    );
    assert_eq!(identity(&directory.path()), retained);
    let supplied = response(&directory, &receipt, &original).unwrap();
    accepts_root(original, supplied);
}

#[test]
fn third_content_cannot_replace_an_existing_record_and_original_selection_remains_usable() {
    let directory = Directory::new();
    let receipt = store(&directory, NORMAL);
    let retained = identity(&directory.path());
    for (seed, root) in [(SIGNING_SEED, [72; 32]), ([60; 32], SUPPLIED_ROOT)] {
        assert_eq!(
            plan(NORMAL)
                .store(
                    &directory.path(),
                    &master(),
                    Zeroizing::new(seed),
                    Zeroizing::new(root)
                )
                .err(),
            Some("provider_record_exists")
        );
    }
    assert_eq!(
        plan("startup")
            .store(
                &directory.path(),
                &master(),
                Zeroizing::new(SIGNING_SEED),
                Zeroizing::new(SUPPLIED_ROOT)
            )
            .err(),
        Some("provider_record_exists")
    );
    assert_eq!(identity(&directory.path()), retained);
    let fresh = request(&receipt, StartupKeyPurpose::Startup);
    let supplied = response(&directory, &receipt, &fresh).unwrap();
    accepts_root(fresh, supplied);
    directory.assert_only_record();
}

#[test]
fn key_roles_and_public_policy_are_rejected_before_creating_any_record() {
    let directory = Directory::new();
    for purposes in [
        "",
        ",",
        "startup,",
        ",storage",
        "startup,startup",
        "Startup",
        " startup",
        "startup, storage",
        "all",
        "recovery,startup",
        "recovery,maintenance",
    ] {
        assert!(
            ProviderRecordPlan::from_hex(
                &encode_hex(&DEPLOYMENT_ID),
                &encode_hex(&SNAPSHOT_HASH),
                purposes,
                &caller_public_key(),
            )
            .is_err()
        );
    }
    assert!(
        ProviderRecordPlan::from_hex(
            &encode_hex(&[0; 16]),
            &encode_hex(&SNAPSHOT_HASH),
            "startup",
            &caller_public_key(),
        )
        .is_err()
    );
    assert!(
        ProviderRecordPlan::from_hex(
            &encode_hex(&DEPLOYMENT_ID),
            &encode_hex(&[0; 32]),
            "startup",
            &caller_public_key(),
        )
        .is_err()
    );
    for (master_bytes, seed, root, expected) in [
        (
            [0; 32],
            SIGNING_SEED,
            SUPPLIED_ROOT,
            "provider_record_key_invalid",
        ),
        (
            MASTER,
            [0; 32],
            SUPPLIED_ROOT,
            "provider_record_key_invalid",
        ),
        (MASTER, SIGNING_SEED, [0; 32], "provider_record_key_invalid"),
        (MASTER, MASTER, SUPPLIED_ROOT, "provider_record_key_reuse"),
        (MASTER, SIGNING_SEED, MASTER, "provider_record_key_reuse"),
        (
            MASTER,
            SIGNING_SEED,
            SIGNING_SEED,
            "provider_record_key_reuse",
        ),
    ] {
        assert_eq!(
            plan(NORMAL)
                .store(
                    &directory.path(),
                    &AuthorizationKey::new(Zeroizing::new(master_bytes)),
                    Zeroizing::new(seed),
                    Zeroizing::new(root)
                )
                .err(),
            Some(expected)
        );
        assert!(!directory.path().exists());
    }
    let receipt = store(&directory, "recovery");
    let normal = request(&receipt, StartupKeyPurpose::Startup);
    assert_eq!(
        response(&directory, &receipt, &normal).err(),
        Some("provider_record_request")
    );
    let recovery = request(&receipt, StartupKeyPurpose::Recovery);
    let supplied = response(&directory, &receipt, &recovery).unwrap();
    accepts_root(recovery, supplied);
    directory.assert_only_record();
}

#[test]
fn actual_directory_lease_permissions_and_link_refusals_preserve_files_then_recover() {
    let directory = Directory::new();
    let receipt = store(&directory, NORMAL);
    let retained = identity(&directory.path());
    let original = request(&receipt, StartupKeyPurpose::Startup);
    let owner = Target::open(&directory.path(), Role::ProviderRecord).unwrap();
    owner.lock().unwrap();
    assert_eq!(
        response(&directory, &receipt, &original).err(),
        Some("provider_record_busy")
    );
    assert_eq!(
        plan(NORMAL)
            .store(
                &directory.path(),
                &master(),
                Zeroizing::new(SIGNING_SEED),
                Zeroizing::new(SUPPLIED_ROOT)
            )
            .err(),
        Some("provider_record_busy")
    );
    drop(owner);
    for (path, unsafe_mode, safe_mode, expected) in [
        (
            &directory.path(),
            0o644,
            0o600,
            "provider_record_permissions",
        ),
        (&directory.0, 0o755, 0o700, "provider_record_invalid_target"),
    ] {
        fs::set_permissions(path, Permissions::from_mode(unsafe_mode)).unwrap();
        assert_eq!(
            response(&directory, &receipt, &original).err(),
            Some(expected)
        );
        fs::set_permissions(path, Permissions::from_mode(safe_mode)).unwrap();
    }
    let linked = directory.0.join("alias.enc");
    fs::hard_link(directory.path(), &linked).unwrap();
    assert_eq!(
        response(&directory, &receipt, &original).err(),
        Some("provider_record_invalid_target")
    );
    fs::remove_file(&linked).unwrap();
    let another = Directory::new();
    let path = another.path();
    symlink(directory.path(), &path).unwrap();
    assert_eq!(
        respond_selected(
            &path,
            &receipt.record_hash,
            &encode_hex(&DEPLOYMENT_ID),
            &master(),
            &original.encode()
        )
        .err(),
        Some("provider_record_invalid_target")
    );
    assert_eq!(identity(&directory.path()), retained);
    let supplied = response(&directory, &receipt, &original).unwrap();
    accepts_root(original, supplied);
    directory.assert_only_record();
}

#[test]
fn selected_corruption_and_authenticated_noncanonical_records_are_refused_before_any_response() {
    let directory = Directory::new();
    let receipt = store(&directory, NORMAL);
    let original = fs::read(directory.path()).unwrap();
    let envelope: [u8; ENVELOPE_BYTES] =
        parse_hex(std::str::from_utf8(&original).unwrap()).unwrap();
    let query = request(&receipt, StartupKeyPurpose::Startup);
    for malformed in [
        original[..original.len() - 1].to_vec(),
        [original.as_slice(), b"0"].concat(),
    ] {
        directory.write_ciphertext(&malformed);
        let selected = encode_hex(&record_hash(std::str::from_utf8(&malformed).unwrap()));
        assert_eq!(
            respond_selected(
                &directory.path(),
                &selected,
                &encode_hex(&DEPLOYMENT_ID),
                &master(),
                &query.encode()
            )
            .err(),
            Some("invalid_provider_record")
        );
        assert_eq!(fs::read(directory.path()).unwrap(), malformed);
    }
    for offset in [0, 31, 32, 79, 127, 159, 160, 191, 192, 207] {
        let mut changed = envelope;
        changed[offset] ^= 1;
        let ciphertext = encode_hex(&changed);
        directory.write_ciphertext(ciphertext.as_bytes());
        assert_eq!(
            respond_selected(
                &directory.path(),
                &encode_hex(&record_hash(&ciphertext)),
                &encode_hex(&DEPLOYMENT_ID),
                &master(),
                &query.encode()
            )
            .err(),
            Some("provider_record_integrity")
        );
        assert_eq!(fs::read(directory.path()).unwrap(), ciphertext.as_bytes());
    }
    directory.write_ciphertext(&original);
    let plaintext = open(
        std::str::from_utf8(&original).unwrap(),
        &master(),
        &bind_deployment(&DEPLOYMENT_ID),
    )
    .unwrap();
    for (offset, value, expected) in [
        (PURPOSES, 0, "invalid_provider_record"),
        (PURPOSES, 0x20, "invalid_provider_record"),
        (PURPOSES, RECOVERY | 1, "invalid_provider_record"),
        (STATUS, 0, "invalid_provider_record"),
        (STATUS, 5, "invalid_provider_record"),
        (RESERVED.start, 1, "invalid_provider_record"),
    ] {
        let mut changed = Zeroizing::new([0; PLAINTEXT_BYTES]);
        changed.copy_from_slice(&plaintext[..PLAINTEXT_BYTES]);
        changed[offset] = value;
        authenticated_refusal(&directory, &query, changed, expected);
    }
    for (range, replacement, expected) in [
        (SNAPSHOT, [0; 32], "invalid_provider_record"),
        (CALLER, [0; 32], "invalid_provider_record"),
        (CALLER, [102; 32], "provider_record_caller_denied"),
        (SEED, [0; 32], "provider_record_key_invalid"),
        (ROOT, [0; 32], "provider_record_key_invalid"),
        (SEED, MASTER, "provider_record_key_reuse"),
        (ROOT, MASTER, "provider_record_key_reuse"),
        (ROOT, SIGNING_SEED, "provider_record_key_reuse"),
    ] {
        let mut changed = Zeroizing::new([0; PLAINTEXT_BYTES]);
        changed.copy_from_slice(&plaintext[..PLAINTEXT_BYTES]);
        changed[range].copy_from_slice(&replacement);
        authenticated_refusal(&directory, &query, changed, expected);
    }
    for deployment in [[0; 16], [20; 16]] {
        let mut changed = Zeroizing::new([0; PLAINTEXT_BYTES]);
        changed.copy_from_slice(&plaintext[..PLAINTEXT_BYTES]);
        changed[DEPLOYMENT].copy_from_slice(&deployment);
        authenticated_refusal(&directory, &query, changed, "invalid_provider_record");
    }
    directory.write_ciphertext(&original);
    let supplied = response(&directory, &receipt, &query).unwrap();
    accepts_root(query, supplied);
    directory.assert_only_record();
}

#[test]
fn rewrapping_preserves_normal_and_recovery_supply_and_confirms_without_rewriting_either_record() {
    for (purposes, allowed, denied) in [
        (
            NORMAL,
            vec![
                StartupKeyPurpose::Startup,
                StartupKeyPurpose::Storage,
                StartupKeyPurpose::StateRecovery,
                StartupKeyPurpose::Maintenance,
            ],
            StartupKeyPurpose::Recovery,
        ),
        (
            "recovery",
            vec![StartupKeyPurpose::Recovery],
            StartupKeyPurpose::Startup,
        ),
    ] {
        let source = Directory::new();
        let original = store(&source, purposes);
        let source_identity = identity(&source.path());
        let destination = Directory::new();
        let wrapped = rewrap_record(&source, &original, &destination).unwrap();
        assert_eq!(wrapped.provider_public_key, original.provider_public_key);
        assert_ne!(wrapped.record_hash, original.record_hash);
        assert_eq!(identity(&source.path()), source_identity);
        let destination_identity = identity(&destination.path());
        let new_master = AuthorizationKey::new(Zeroizing::new(NEW_MASTER));

        for purpose in allowed {
            // Keep the original independently selected public trust. A new
            // encrypted record cannot silently change the signer or supplied root.
            let query = request(&original, purpose);
            let signed = respond_selected(
                &destination.path(),
                &wrapped.record_hash,
                &encode_hex(&DEPLOYMENT_ID),
                &new_master,
                &query.encode(),
            )
            .unwrap();
            accepts_root(query, signed);

            let old_query = request(&original, purpose);
            assert_eq!(
                respond_selected(
                    &destination.path(),
                    &wrapped.record_hash,
                    &encode_hex(&DEPLOYMENT_ID),
                    &master(),
                    &old_query.encode(),
                )
                .err(),
                Some("provider_record_integrity")
            );
            let signed = response(&source, &original, &old_query).unwrap();
            accepts_root(old_query, signed);
        }
        let denied_query = request(&original, denied);
        assert_eq!(
            respond_selected(
                &destination.path(),
                &wrapped.record_hash,
                &encode_hex(&DEPLOYMENT_ID),
                &new_master,
                &denied_query.encode(),
            )
            .err(),
            Some("provider_record_request")
        );
        let confirmed = rewrap_record(&source, &original, &destination).unwrap();
        assert_eq!(confirmed.record_hash, wrapped.record_hash);
        assert_eq!(confirmed.provider_public_key, wrapped.provider_public_key);
        assert_eq!(identity(&source.path()), source_identity);
        assert_eq!(identity(&destination.path()), destination_identity);
        source.assert_only_record();
        destination.assert_only_record();
    }
}

#[test]
fn rewrapping_rejects_wrong_source_and_key_roles_then_preserves_a_fresh_authenticated_supply() {
    let source = Directory::new();
    let original = store(&source, NORMAL);
    let retained = identity(&source.path());
    let destination = Directory::new();
    let nonexistent = source.0.join("missing").join("source.enc");
    for (old, new, expected) in [
        (MASTER, MASTER, "provider_record_key_unchanged"),
        ([0; 32], NEW_MASTER, "provider_record_key_invalid"),
        (MASTER, [0; 32], "provider_record_key_invalid"),
    ] {
        assert_eq!(
            rewrap(
                &nonexistent,
                &original.record_hash,
                &encode_hex(&DEPLOYMENT_ID),
                &AuthorizationKey::new(Zeroizing::new(old)),
                &destination.path(),
                Zeroizing::new(new),
            )
            .err(),
            Some(expected)
        );
        assert!(!destination.path().exists());
    }
    for (selected_hash, deployment, old, new, expected) in [
        (
            original.record_hash.clone(),
            DEPLOYMENT_ID,
            [44; 32],
            NEW_MASTER,
            "provider_record_integrity",
        ),
        (
            encode_hex(&[11; 32]),
            DEPLOYMENT_ID,
            MASTER,
            NEW_MASTER,
            "provider_record_mismatch",
        ),
        (
            original.record_hash.clone(),
            [20; 16],
            MASTER,
            NEW_MASTER,
            "provider_record_integrity",
        ),
        (
            original.record_hash.clone(),
            DEPLOYMENT_ID,
            MASTER,
            SIGNING_SEED,
            "provider_record_key_reuse",
        ),
        (
            original.record_hash.clone(),
            DEPLOYMENT_ID,
            MASTER,
            SUPPLIED_ROOT,
            "provider_record_key_reuse",
        ),
    ] {
        assert_eq!(
            rewrap(
                &source.path(),
                &selected_hash,
                &encode_hex(&deployment),
                &AuthorizationKey::new(Zeroizing::new(old)),
                &destination.path(),
                Zeroizing::new(new),
            )
            .err(),
            Some(expected)
        );
        assert_eq!(identity(&source.path()), retained);
        assert!(!destination.path().exists());
    }
    let mut corrupted = retained.6.clone();
    corrupted[64] = if corrupted[64] == b'0' { b'1' } else { b'0' };
    source.write_ciphertext(&corrupted);
    let corrupted_hash = encode_hex(&record_hash(std::str::from_utf8(&corrupted).unwrap()));
    assert_eq!(
        rewrap(
            &source.path(),
            &corrupted_hash,
            &encode_hex(&DEPLOYMENT_ID),
            &master(),
            &destination.path(),
            Zeroizing::new(NEW_MASTER),
        )
        .err(),
        Some("provider_record_integrity")
    );
    assert_eq!(fs::read(source.path()).unwrap(), corrupted);
    assert!(!destination.path().exists());

    // Only the test owner restores its deliberately damaged source. The
    // operation itself must never compensate by installing a replacement.
    source.write_ciphertext(&retained.6);
    let restored = identity(&source.path());
    let wrapped = rewrap_record(&source, &original, &destination).unwrap();
    let query = request(&original, StartupKeyPurpose::Storage);
    let signed = respond_selected(
        &destination.path(),
        &wrapped.record_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &AuthorizationKey::new(Zeroizing::new(NEW_MASTER)),
        &query.encode(),
    )
    .unwrap();
    accepts_root(query, signed);
    assert_eq!(identity(&source.path()), restored);
    source.assert_only_record();
    destination.assert_only_record();
}

#[test]
fn rewrapping_keeps_directory_owners_and_third_content_intact_then_recovers_with_a_new_target() {
    let source = Directory::new();
    let original = store(&source, NORMAL);
    let retained = identity(&source.path());
    let destination = Directory::new();
    for path in [source.path(), destination.path()] {
        let owner = Target::open(&path, Role::ProviderRecord).unwrap();
        owner.lock().unwrap();
        assert_eq!(
            rewrap_record(&source, &original, &destination).err(),
            Some("provider_record_busy")
        );
        assert_eq!(identity(&source.path()), retained);
        assert!(!destination.path().exists());
        drop(owner);
    }
    let alias = source
        .0
        .join("..")
        .join(source.0.file_name().unwrap())
        .join("other.enc");
    assert_eq!(
        rewrap(
            &source.path(),
            &original.record_hash,
            &encode_hex(&DEPLOYMENT_ID),
            &master(),
            &alias,
            Zeroizing::new(NEW_MASTER),
        )
        .err(),
        Some("provider_record_invalid_target")
    );
    assert!(!alias.exists());

    let new_master = AuthorizationKey::new(Zeroizing::new(NEW_MASTER));
    let third = plan("storage")
        .store(
            &destination.path(),
            &new_master,
            Zeroizing::new(SIGNING_SEED),
            Zeroizing::new(SUPPLIED_ROOT),
        )
        .unwrap();
    let third_identity = identity(&destination.path());
    assert_eq!(
        rewrap_record(&source, &original, &destination).err(),
        Some("provider_record_exists")
    );
    assert_eq!(identity(&source.path()), retained);
    assert_eq!(identity(&destination.path()), third_identity);
    let query = request(&third, StartupKeyPurpose::Storage);
    let signed = respond_selected(
        &destination.path(),
        &third.record_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &new_master,
        &query.encode(),
    )
    .unwrap();
    accepts_root(query, signed);

    let fresh = Directory::new();
    let wrapped = rewrap_record(&source, &original, &fresh).unwrap();
    let query = request(&original, StartupKeyPurpose::Startup);
    let signed = respond_selected(
        &fresh.path(),
        &wrapped.record_hash,
        &encode_hex(&DEPLOYMENT_ID),
        &new_master,
        &query.encode(),
    )
    .unwrap();
    accepts_root(query, signed);
    assert_eq!(identity(&source.path()), retained);
    assert_eq!(identity(&destination.path()), third_identity);
    source.assert_only_record();
    destination.assert_only_record();
    fresh.assert_only_record();
}
