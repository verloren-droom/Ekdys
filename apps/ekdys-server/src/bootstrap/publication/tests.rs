mod reconciliation;
mod recovery;
mod sealed;

use super::*;
use crate::private_file::open_directory;
use crate::{bootstrap::credentials::sign_bootstrap, encoding::encode_hex};
use ring::{
    digest::{SHA256, digest},
    signature::{Ed25519KeyPair, KeyPair},
};
use std::{
    fs::{self, DirBuilder, OpenOptions, Permissions},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

const ROOT_SEED: [u8; 32] = [17; 32];

struct Directory(PathBuf, PathBuf);

impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "ekdys-credential-publication-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => {
                    let checkpoint = path.with_extension("checkpoint");
                    match DirBuilder::new().mode(0o700).create(&checkpoint) {
                        Ok(()) => return Self(path, checkpoint),
                        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                            fs::remove_dir(&path).unwrap();
                            continue;
                        }
                        Err(error) => {
                            fs::remove_dir(&path).unwrap();
                            panic!("checkpoint directory failed: {error}");
                        }
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("publication directory failed: {error}"),
            }
        }
    }

    fn path(&self) -> PathBuf {
        self.0.join("credentials.json")
    }

    fn checkpoint(&self) -> PathBuf {
        self.1.join("checkpoint.json")
    }

    fn initialize(&self, trust: &BootstrapTrust) {
        initialize_checkpoint(&self.path(), &self.checkpoint(), trust).unwrap();
    }

    fn write(&self, raw: &str) {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(self.path())
            .unwrap();
        file.write_all(raw.as_bytes()).unwrap();
        file.set_permissions(Permissions::from_mode(0o600)).unwrap();
    }

    fn assert_only_target(&self) {
        let entries: Vec<_> = fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, [std::ffi::OsString::from("credentials.json")]);
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let results = [fs::remove_dir_all(&self.0), fs::remove_dir_all(&self.1)];
        if !std::thread::panicking() {
            for result in results {
                result.expect("publication directory cleanup failed");
            }
        }
    }
}

fn payload() -> serde_json::Value {
    let administrator = Ed25519KeyPair::from_seed_unchecked(&[19; 32]).unwrap();
    serde_json::json!({
        "authorizationState":null,"authorization": [],
        "administrator": {"id":"administrator:owner", "publicKey":encode_hex(administrator.public_key().as_ref())},
        "subjects": [
            {"id":"subject:alice", "credentialHash":"1".repeat(64)},
            {"id":"subject:bob", "credentialHash":"2".repeat(64)},
        ]
    })
}

fn signed(payload: &serde_json::Value) -> (String, String, String) {
    let payload = payload.to_string();
    let proof = sign_bootstrap(&ROOT_SEED, &payload).unwrap();
    let hash = encode_hex(digest(&SHA256, payload.as_bytes()).as_ref());
    (
        serde_json::json!({"payload":payload,"signature":proof.signature}).to_string(),
        proof.public_key,
        hash,
    )
}

fn snapshot(path: &Path) -> (Vec<u8>, u64, u64, u32, std::time::SystemTime) {
    let metadata = fs::metadata(path).unwrap();
    (
        fs::read(path).unwrap(),
        metadata.ino(),
        metadata.nlink(),
        metadata.mode(),
        metadata.modified().unwrap(),
    )
}

#[test]
fn signed_batches_reject_without_touching_disk_then_publish_reordered_revocations_and_reopen() {
    let directory = Directory::new();
    let original_payload = payload();
    let (original, root, old_hash) = signed(&original_payload);
    let trust = BootstrapTrust::from_hex(&root, &old_hash).unwrap();
    directory.write(&original);
    directory.initialize(&trust);
    let before = snapshot(&directory.path());
    let mut restricted = original_payload.clone();
    restricted["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    restricted["subjects"].as_array_mut().unwrap().reverse();
    let (candidate, _, new_hash) = signed(&restricted);

    let mut wrong_subject = original_payload.clone();
    wrong_subject["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    wrong_subject["subjects"][1]["id"] = serde_json::json!("subject:other");
    let mut wrong_hash = wrong_subject.clone();
    wrong_hash["subjects"][1]["id"] = serde_json::json!("subject:bob");
    wrong_hash["subjects"][1]["credentialHash"] = serde_json::json!("3".repeat(64));
    let mut wrong_admin = original_payload.clone();
    wrong_admin["administrator"]["id"] = serde_json::json!("administrator:other");
    for (payload, error) in [
        (wrong_subject, "credential_subjects_changed"),
        (wrong_hash, "credential_update_not_restrictive"),
        (wrong_admin, "credential_administrator_changed"),
    ] {
        let (raw, _, expected) = signed(&payload);
        assert_eq!(
            CredentialPublication::new(&trust, &expected)
                .unwrap()
                .publish(&directory.path(), &directory.checkpoint(), &raw),
            Err(error)
        );
        assert_eq!(snapshot(&directory.path()), before);
        directory.assert_only_target();
    }
    let wrong_new = CredentialPublication::new(&trust, &old_hash).unwrap();
    assert_eq!(
        wrong_new.publish(&directory.path(), &directory.checkpoint(), &candidate),
        Err("bootstrap_configuration_mismatch")
    );
    let wrong_current = trust.for_configuration(&new_hash).unwrap();
    assert_eq!(
        CredentialPublication::new(&wrong_current, &new_hash)
            .unwrap()
            .publish(&directory.path(), &directory.checkpoint(), &candidate),
        Err("credential_checkpoint_mismatch")
    );
    let mut invalid_signature: serde_json::Value = serde_json::from_str(&candidate).unwrap();
    invalid_signature["signature"] = serde_json::json!("0".repeat(128));
    let publication = CredentialPublication::new(&trust, &new_hash).unwrap();
    assert_eq!(
        publication.publish(
            &directory.path(),
            &directory.checkpoint(),
            &invalid_signature.to_string()
        ),
        Err("bootstrap_verification_failed")
    );
    assert_eq!(snapshot(&directory.path()), before);
    assert_eq!(
        publication.publish(&directory.path(), &directory.checkpoint(), &candidate),
        Ok(())
    );
    let installed = snapshot(&directory.path());
    assert_eq!(installed.0, candidate.as_bytes());
    assert_ne!(installed.1, before.1);
    assert_eq!(installed.2, 1);
    assert_eq!(installed.3 & 0o777, 0o600);
    directory.assert_only_target();
    // The old disk expectation is a compare-and-swap precondition, not a retry.
    assert_eq!(
        publication.publish(&directory.path(), &directory.checkpoint(), &candidate),
        Err("credential_checkpoint_mismatch")
    );
    assert_eq!(snapshot(&directory.path()), installed);
    let current = trust.for_configuration(&new_hash).unwrap();
    assert!(BootstrapConfiguration::from_json(&candidate, &current).is_ok());
    assert_eq!(
        CredentialPublication::new(&current, &old_hash)
            .unwrap()
            .publish(&directory.path(), &directory.checkpoint(), &original),
        Err("credential_update_not_restrictive")
    );
    assert_eq!(snapshot(&directory.path()), installed);

    restricted["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    let (all_revoked, _, all_hash) = signed(&restricted);
    assert_eq!(
        CredentialPublication::new(&current, &all_hash)
            .unwrap()
            .publish(&directory.path(), &directory.checkpoint(), &all_revoked),
        Ok(())
    );
    directory.assert_only_target();
    let current = current.for_configuration(&all_hash).unwrap();
    let reopened = fs::read_to_string(directory.path()).unwrap();
    assert!(BootstrapConfiguration::from_json(&reopened, &current).is_ok());
    assert_eq!(reopened, all_revoked);
}

#[test]
fn directory_lock_refuses_concurrent_publication_then_release_allows_pinned_install() {
    let directory = Directory::new();
    let original_payload = payload();
    let (original, root, old_hash) = signed(&original_payload);
    directory.write(&original);
    let before = snapshot(&directory.path());
    let trust = BootstrapTrust::from_hex(&root, &old_hash).unwrap();
    directory.initialize(&trust);
    let mut restricted = original_payload;
    restricted["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    let (candidate, _, new_hash) = signed(&restricted);
    let publication = CredentialPublication::new(&trust, &new_hash).unwrap();
    let owner = open_directory(&directory.0, Role::Configuration).unwrap();
    owner.try_lock().unwrap();
    assert_eq!(
        publication.publish(&directory.path(), &directory.checkpoint(), &candidate),
        Err("credential_publication_busy")
    );
    assert_eq!(snapshot(&directory.path()), before);
    directory.assert_only_target();
    drop(owner);
    assert_eq!(
        publication.publish(&directory.path(), &directory.checkpoint(), &candidate),
        Ok(())
    );
    directory.assert_only_target();
}

#[test]
fn private_target_rules_keep_files_unchanged_and_legal_material_recovers() {
    let directory = Directory::new();
    let original_payload = payload();
    let (original, root, hash) = signed(&original_payload);
    let trust = BootstrapTrust::from_hex(&root, &hash).unwrap();
    let publication = CredentialPublication::new(&trust, &hash).unwrap();
    directory.write(&original);
    directory.initialize(&trust);
    let before = snapshot(&directory.path());
    for path in [
        PathBuf::new(),
        PathBuf::from("."),
        PathBuf::from(".."),
        directory.0.clone(),
        PathBuf::from(format!("{}/", directory.path().display())),
        PathBuf::from(format!("{}/.", directory.path().display())),
        PathBuf::from(format!("{}/..", directory.path().display())),
    ] {
        assert_eq!(
            publication.publish(&path, &directory.checkpoint(), &original),
            Err("credential_publication_invalid_target")
        );
        assert_eq!(snapshot(&directory.path()), before);
    }
    fs::set_permissions(&directory.0, Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        publication.publish(&directory.path(), &directory.checkpoint(), &original),
        Err("credential_publication_invalid_target")
    );
    fs::set_permissions(&directory.0, Permissions::from_mode(0o700)).unwrap();
    let parent_alias = Directory::new();
    let link = parent_alias.0.join("directory-link");
    symlink(&directory.0, &link).unwrap();
    for path in [
        link.join("credentials.json"),
        PathBuf::from(format!("{}/./credentials.json", link.display())),
    ] {
        assert_eq!(
            publication.publish(&path, &directory.checkpoint(), &original),
            Err("credential_publication_invalid_target")
        );
        assert_eq!(snapshot(&directory.path()), before);
    }
    fs::set_permissions(directory.path(), Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        publication.publish(&directory.path(), &directory.checkpoint(), &original),
        Err("credential_publication_invalid_target")
    );
    fs::set_permissions(directory.path(), Permissions::from_mode(0o600)).unwrap();
    let alias = directory.0.join("alias");
    fs::hard_link(directory.path(), &alias).unwrap();
    assert_eq!(
        publication.publish(&directory.path(), &directory.checkpoint(), &original),
        Err("credential_publication_invalid_target")
    );
    fs::remove_file(&alias).unwrap();
    fs::rename(directory.path(), &alias).unwrap();
    assert_eq!(
        publication.publish(&directory.path(), &directory.checkpoint(), &original),
        Err("credential_publication_invalid_target")
    );
    symlink(&alias, directory.path()).unwrap();
    assert_eq!(
        publication.publish(&directory.path(), &directory.checkpoint(), &original),
        Err("credential_publication_invalid_target")
    );
    assert_eq!(snapshot(&alias), before);
    fs::remove_file(directory.path()).unwrap();
    fs::rename(alias, directory.path()).unwrap();
    assert_eq!(snapshot(&directory.path()), before);
    assert_eq!(
        publication.publish(&directory.path(), &directory.checkpoint(), &original),
        Ok(())
    );
    directory.assert_only_target();
}

#[test]
fn replacement_attempt_error_is_unknown_and_cleans_only_its_temporary_entry() {
    let directory = Directory::new();
    fs::create_dir(directory.path()).unwrap();
    let collision = directory.0.join(".ekdys-private-existing.pending");
    fs::write(&collision, b"unrelated marker").unwrap();
    let path = directory.path();
    let target = Target::open(&path, Role::Configuration).unwrap();
    target.lock().unwrap();
    // A real rename over a directory fails after the replacement attempt. This
    // low-level stage check is conservative unknown, not a power-loss proof.
    assert_eq!(
        target.replace(b"synthetic candidate"),
        Err("credential_publication_unknown")
    );
    assert!(directory.path().is_dir());
    assert_eq!(fs::read(&collision).unwrap(), b"unrelated marker");
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 2);
    fs::remove_dir(directory.path()).unwrap();
    assert_eq!(target.replace(b"synthetic recovery"), Ok(()));
    assert_eq!(fs::read(directory.path()).unwrap(), b"synthetic recovery");
    assert_eq!(fs::read(&collision).unwrap(), b"unrelated marker");
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 2);
}
