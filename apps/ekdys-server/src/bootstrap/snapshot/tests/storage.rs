//! A protected source selects a separately authenticated storage target without
//! exporting its keys, opening a database or changing its other authorities.

use super::*;
use crate::bootstrap::storage::{StorageReference, StorageReferencePlan};
use ekdys_storage::{Context, Limits};

const PLUGIN: &str = "dev.ekdys.records";
const TARGET_ROOT: [u8; 32] = [77; 32];

fn context() -> Context {
    Context::new(
        [81; 16],
        PLUGIN,
        "messages",
        Limits::new(32, 131_072).unwrap(),
    )
    .unwrap()
}

struct SelectedStorage {
    reference: Directory,
    database: Directory,
    hash: String,
}

impl SelectedStorage {
    fn new(context: Context, root: [u8; 32]) -> Self {
        let reference = Directory::new();
        let database = Directory::new();
        let hash = StorageReferencePlan::new(&database.0.join("records.db"), context, 7)
            .unwrap()
            .create(&reference.0.join("reference.json"), Zeroizing::new(root))
            .unwrap();
        Self {
            reference,
            database,
            hash,
        }
    }

    fn reference_path(&self) -> PathBuf {
        self.reference.0.join("reference.json")
    }

    fn database_path(&self) -> PathBuf {
        self.database.0.join("records.db")
    }
}

struct Fixture {
    source: Directory,
    destination: Directory,
    source_hash: String,
    original: SelectedStorage,
    replacement: SelectedStorage,
}

impl Fixture {
    fn new() -> Self {
        let source = Directory::new();
        let destination = Directory::new();
        let original = SelectedStorage::new(context(), STORAGE_KEY);
        let replacement = SelectedStorage::new(context(), TARGET_ROOT);
        let source_hash = plan(&encode_hex(&[16; 32]))
            .with_storage_reference(&original.hash)
            .unwrap()
            .store(
                &source.path(),
                &wrapping_key(),
                Zeroizing::new(DATA_KEY),
                Some(Zeroizing::new(STORAGE_KEY)),
            )
            .unwrap();
        Self {
            source,
            destination,
            source_hash,
            original,
            replacement,
        }
    }

    fn update(
        &self,
        source_reference: &Path,
        replacement: &SelectedStorage,
        target_root: [u8; 32],
    ) -> Result<String, &'static str> {
        update_storage(
            &self.source.path(),
            &self.source_hash,
            &encode_hex(&DEPLOYMENT),
            &self.destination.path(),
            StartupStorageUpdate::new(
                source_reference,
                &replacement.reference_path(),
                &replacement.hash,
                PLUGIN,
            )?,
            &wrapping_key(),
            Zeroizing::new(target_root),
        )
    }

    fn update_current(&self, target_root: [u8; 32]) -> Result<String, &'static str> {
        self.update(
            &self.original.reference_path(),
            &self.replacement,
            target_root,
        )
    }
}

#[test]
fn storage_selection_authenticates_both_references_without_database_ownership_then_confirms_exactly()
 {
    let fixture = Fixture::new();
    let original = file_identity(&fixture.source.path());
    let source_reference = file_identity(&fixture.original.reference_path());
    let target_reference = file_identity(&fixture.replacement.reference_path());
    // Neither DB lease is available, and neither DB exists. This operation
    // authenticates references and their keys without claiming data readiness.
    let source_database_owner = File::open(&fixture.original.database.0).unwrap();
    let target_database_owner = File::open(&fixture.replacement.database.0).unwrap();
    source_database_owner.try_lock().unwrap();
    target_database_owner.try_lock().unwrap();
    let selected = fixture.update_current(TARGET_ROOT).unwrap();
    let retained = file_identity(&fixture.destination.path());
    let (trust, state_id, state_hash, authorization_key, unlock) =
        load(&fixture.destination, &selected).unwrap().into_parts();
    assert_eq!(trust.root(), &SIGNING_ROOT);
    assert_eq!(trust.configuration_hash(), &CONFIGURATION);
    assert_eq!(state_id, STORE_ID);
    assert_eq!(state_hash, encode_hex(&[16; 32]));
    assert!(authorization_key.matches_key(&DATA_KEY));
    let unlock = unlock.unwrap();
    assert_eq!(unlock.reference_hash(), fixture.replacement.hash);
    let target = StorageReference::load(
        &fixture.replacement.reference_path(),
        &fixture.replacement.hash,
        PLUGIN,
    )
    .unwrap();
    drop(target.unseal_credentials(&unlock, &wrapping_key()).unwrap());
    drop(target);
    let original_unlock = storage_unlock(&fixture.source, &fixture.source_hash);
    assert_eq!(original_unlock.reference_hash(), fixture.original.hash);
    let source = StorageReference::load(
        &fixture.original.reference_path(),
        &fixture.original.hash,
        PLUGIN,
    )
    .unwrap();
    assert_eq!(
        source.unseal_credentials(&unlock, &wrapping_key()).err(),
        Some("startup_credentials_storage_mismatch")
    );
    drop(
        source
            .unseal_credentials(&original_unlock, &wrapping_key())
            .unwrap(),
    );
    drop(source);
    assert_eq!(fixture.update_current(TARGET_ROOT).unwrap(), selected);
    assert_eq!(file_identity(&fixture.destination.path()), retained);
    assert_eq!(file_identity(&fixture.source.path()), original);
    assert_eq!(
        file_identity(&fixture.original.reference_path()),
        source_reference
    );
    assert_eq!(
        file_identity(&fixture.replacement.reference_path()),
        target_reference
    );
    assert!(!fixture.original.database_path().exists());
    assert!(!fixture.replacement.database_path().exists());
    fixture.destination.assert_only_target();
    let ciphertext = std::str::from_utf8(&retained.6).unwrap();
    for key in [&DATA_KEY, &STORAGE_KEY, &TARGET_ROOT, &[72; 32]] {
        assert!(
            !ciphertext.contains(&encode_hex(key)),
            "updated_storage_key_visible"
        );
    }

    // Reusing the same independent storage root is legal: this operation is a
    // reference selection, with no claim that a compromised root was revoked.
    let same_root = SelectedStorage::new(context(), STORAGE_KEY);
    assert_eq!(
        fixture.update(&fixture.original.reference_path(), &same_root, STORAGE_KEY),
        Err("startup_credentials_exists")
    );
    assert_eq!(file_identity(&fixture.destination.path()), retained);
    let fresh_destination = Directory::new();
    let same_root_hash = update_storage(
        &fixture.source.path(),
        &fixture.source_hash,
        &encode_hex(&DEPLOYMENT),
        &fresh_destination.path(),
        StartupStorageUpdate::new(
            &fixture.original.reference_path(),
            &same_root.reference_path(),
            &same_root.hash,
            PLUGIN,
        )
        .unwrap(),
        &wrapping_key(),
        Zeroizing::new(STORAGE_KEY),
    )
    .unwrap();
    assert_eq!(
        storage_unlock(&fresh_destination, &same_root_hash).reference_hash(),
        same_root.hash
    );
}

#[test]
fn storage_selection_refuses_wrong_authorities_keys_and_context_before_a_corrected_update() {
    let fixture = Fixture::new();
    let original = file_identity(&fixture.source.path());
    for (hash, error) in [
        ("invalid".to_owned(), "invalid_storage_reference_hash"),
        (encode_hex(&[0; 32]), "invalid_storage_reference_hash"),
    ] {
        assert_eq!(
            StartupStorageUpdate::new(
                &fixture.original.reference_path(),
                &fixture.replacement.reference_path(),
                &hash,
                PLUGIN,
            )
            .err(),
            Some(error)
        );
    }
    assert_eq!(
        StartupStorageUpdate::new(
            &fixture.original.reference_path(),
            &fixture.replacement.reference_path(),
            &fixture.replacement.hash,
            "invalid plugin",
        )
        .err(),
        Some("invalid_storage_reference")
    );
    for (root, error) in [
        ([0; 32], "invalid_startup_credentials_storage"),
        ([72; 32], "startup_credentials_key_reuse"),
        (DATA_KEY, "startup_credentials_key_reuse"),
        ([78; 32], "storage_key_integrity"),
    ] {
        assert_eq!(fixture.update_current(root), Err(error));
        assert!(!fixture.destination.path().exists());
    }
    assert_eq!(
        fixture.update(
            &fixture.replacement.reference_path(),
            &fixture.original,
            STORAGE_KEY,
        ),
        Err("storage_reference_mismatch")
    );
    assert_eq!(
        update_storage(
            &fixture.source.path(),
            &fixture.source_hash,
            &encode_hex(&DEPLOYMENT),
            &fixture.destination.path(),
            StartupStorageUpdate::new(
                &fixture.original.reference_path(),
                &fixture.replacement.reference_path(),
                &"a".repeat(64),
                PLUGIN,
            )
            .unwrap(),
            &wrapping_key(),
            Zeroizing::new(TARGET_ROOT),
        ),
        Err("storage_reference_mismatch")
    );
    let invalid_source = Directory::new();
    let missing_storage_hash = store(&invalid_source, &encode_hex(&[16; 32]));
    let wrong_root_source = Directory::new();
    let wrong_root_hash = plan(&encode_hex(&[16; 32]))
        .with_storage_reference(&fixture.original.hash)
        .unwrap()
        .store(
            &wrong_root_source.path(),
            &wrapping_key(),
            Zeroizing::new(DATA_KEY),
            Some(Zeroizing::new([78; 32])),
        )
        .unwrap();
    let recovery = Directory::new();
    let recovery_hash =
        prepare_recovery_to(&fixture.source, &fixture.source_hash, &recovery).unwrap();
    for (source, hash, deployment, key, error) in [
        (
            &fixture.source,
            fixture.source_hash.clone(),
            encode_hex(&DEPLOYMENT),
            [0; 32],
            "startup_credentials_key_invalid",
        ),
        (
            &fixture.source,
            "a".repeat(64),
            encode_hex(&DEPLOYMENT),
            [73; 32],
            "startup_credentials_mismatch",
        ),
        (
            &fixture.source,
            fixture.source_hash.clone(),
            encode_hex(&DEPLOYMENT),
            [73; 32],
            "startup_credentials_integrity",
        ),
        (
            &fixture.source,
            fixture.source_hash.clone(),
            encode_hex(&[17; 16]),
            [72; 32],
            "startup_credentials_integrity",
        ),
        (
            &invalid_source,
            missing_storage_hash,
            encode_hex(&DEPLOYMENT),
            [72; 32],
            "startup_credentials_storage_required",
        ),
        (
            &wrong_root_source,
            wrong_root_hash,
            encode_hex(&DEPLOYMENT),
            [72; 32],
            "storage_key_integrity",
        ),
        (
            &recovery,
            recovery_hash,
            encode_hex(&DEPLOYMENT),
            RECOVERY_ROOT,
            "startup_credentials_integrity",
        ),
    ] {
        assert_eq!(
            update_storage(
                &source.path(),
                &hash,
                &deployment,
                &fixture.destination.path(),
                StartupStorageUpdate::new(
                    &fixture.original.reference_path(),
                    &fixture.replacement.reference_path(),
                    &fixture.replacement.hash,
                    PLUGIN,
                )
                .unwrap(),
                &AuthorizationKey::new(Zeroizing::new(key)),
                Zeroizing::new(TARGET_ROOT),
            ),
            Err(error)
        );
        assert!(!fixture.destination.path().exists());
    }
    for mismatched in [
        Context::new([82; 16], PLUGIN, "messages", context().limits()).unwrap(),
        Context::new([81; 16], PLUGIN, "other", context().limits()).unwrap(),
        Context::new(
            [81; 16],
            PLUGIN,
            "messages",
            Limits::new(31, 131_072).unwrap(),
        )
        .unwrap(),
        Context::new(
            [81; 16],
            PLUGIN,
            "messages",
            Limits::new(32, 131_071).unwrap(),
        )
        .unwrap(),
    ] {
        let target = SelectedStorage::new(mismatched, TARGET_ROOT);
        assert_eq!(
            fixture.update(&fixture.original.reference_path(), &target, TARGET_ROOT),
            Err("storage_key_context_failed")
        );
        assert!(!fixture.destination.path().exists());
    }
    // A caller-supplied different plugin changes both parsed Contexts, but the
    // original sealed source key still authenticates its actual plugin owner.
    assert_eq!(
        update_storage(
            &fixture.source.path(),
            &fixture.source_hash,
            &encode_hex(&DEPLOYMENT),
            &fixture.destination.path(),
            StartupStorageUpdate::new(
                &fixture.original.reference_path(),
                &fixture.replacement.reference_path(),
                &fixture.replacement.hash,
                "dev.ekdys.other",
            )
            .unwrap(),
            &wrapping_key(),
            Zeroizing::new(TARGET_ROOT),
        ),
        Err("storage_key_integrity")
    );
    assert_eq!(file_identity(&fixture.source.path()), original);
    assert!(!fixture.destination.path().exists());
    let selected = fixture.update_current(TARGET_ROOT).unwrap();
    assert_eq!(
        storage_unlock(&fixture.destination, &selected).reference_hash(),
        fixture.replacement.hash
    );
}

#[test]
fn storage_selection_preserves_each_owner_across_busy_alias_and_third_destination_refusals() {
    let fixture = Fixture::new();
    let original = file_identity(&fixture.source.path());
    for (directory, error) in [
        (&fixture.source.0, "startup_credentials_busy"),
        (&fixture.destination.0, "startup_credentials_busy"),
        (&fixture.original.reference.0, "storage_reference_busy"),
        (&fixture.replacement.reference.0, "storage_reference_busy"),
    ] {
        let owner = File::open(directory).unwrap();
        owner.try_lock().unwrap();
        assert_eq!(fixture.update_current(TARGET_ROOT), Err(error));
        assert!(!fixture.destination.path().exists());
        drop(owner);
    }
    for (source, destination, source_reference, target_reference, error) in [
        (
            fixture.source.path(),
            fixture.source.0.join("./new.enc"),
            fixture.original.reference_path(),
            fixture.replacement.reference_path(),
            "startup_credentials_invalid_target",
        ),
        (
            fixture.source.path(),
            fixture.destination.path(),
            fixture.source.0.join("./reference.json"),
            fixture.replacement.reference_path(),
            "startup_credentials_invalid_target",
        ),
        (
            fixture.source.path(),
            fixture.destination.path(),
            fixture.original.reference_path(),
            fixture.destination.0.join("./reference.json"),
            "startup_credentials_invalid_target",
        ),
        (
            fixture.source.path(),
            fixture.destination.path(),
            fixture.original.reference_path(),
            fixture.original.reference.0.join("./other.json"),
            "storage_reference_invalid_target",
        ),
        (
            fixture.source.path(),
            fixture.destination.path(),
            fixture.original.reference_path(),
            fixture.original.database.0.join("./other.json"),
            "storage_reference_invalid_target",
        ),
    ] {
        assert_eq!(
            update_storage(
                &source,
                &fixture.source_hash,
                &encode_hex(&DEPLOYMENT),
                &destination,
                StartupStorageUpdate::new(
                    &source_reference,
                    &target_reference,
                    &fixture.replacement.hash,
                    PLUGIN,
                )
                .unwrap(),
                &wrapping_key(),
                Zeroizing::new(TARGET_ROOT),
            ),
            Err(error)
        );
        assert!(!fixture.destination.path().exists());
    }
    // The target's authenticated database location must also remain separate
    // from both snapshots and every retained source reference/database owner.
    for database_directory in [
        &fixture.source.0,
        &fixture.destination.0,
        &fixture.original.reference.0,
        &fixture.original.database.0,
    ] {
        let target_reference = Directory::new();
        let reference_path = target_reference.0.join("reference.json");
        let target_hash =
            StorageReferencePlan::new(&database_directory.join("alias.db"), context(), 7)
                .unwrap()
                .create(&reference_path, Zeroizing::new(TARGET_ROOT))
                .unwrap();
        assert_eq!(
            update_storage(
                &fixture.source.path(),
                &fixture.source_hash,
                &encode_hex(&DEPLOYMENT),
                &fixture.destination.path(),
                StartupStorageUpdate::new(
                    &fixture.original.reference_path(),
                    &reference_path,
                    &target_hash,
                    PLUGIN,
                )
                .unwrap(),
                &wrapping_key(),
                Zeroizing::new(TARGET_ROOT),
            ),
            Err("storage_reference_invalid_target")
        );
        assert!(!fixture.destination.path().exists());
        assert!(!database_directory.join("alias.db").exists());
    }
    let third = store(&fixture.destination, &encode_hex(&[18; 32]));
    let retained = file_identity(&fixture.destination.path());
    assert_eq!(
        fixture.update_current(TARGET_ROOT),
        Err("startup_credentials_exists")
    );
    assert_eq!(file_identity(&fixture.destination.path()), retained);
    assert!(load(&fixture.destination, &third).is_ok());
    assert_eq!(file_identity(&fixture.source.path()), original);
    assert!(!fixture.original.database_path().exists());
    assert!(!fixture.replacement.database_path().exists());
}
