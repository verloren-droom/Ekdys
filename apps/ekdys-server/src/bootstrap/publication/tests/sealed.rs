use super::*;
use crate::{authorization::policy::AuthorizationKey, test_support::package};
use ekdys_core::Capability;
use zeroize::Zeroizing;

const MANIFEST: &str = include_str!("../../../../../../tests/fixtures/plugins/chat-ts/plugin.json");
const SOURCE: &str = include_str!("../../../../../../tests/fixtures/plugins/chat-ts/plugin.js");

fn authorization_key(byte: u8) -> AuthorizationKey {
    AuthorizationKey::new(Zeroizing::new([byte; 32]))
}

fn public_payload(allowed: bool) -> serde_json::Value {
    let application = package(MANIFEST, SOURCE);
    let mut value = payload();
    value["authorization"] = serde_json::json!([{
        "id": application.manifest().name,
        "packageHash": encode_hex(application.sha256()),
        "capabilities": if allowed { vec![Capability::AppHandle] } else { vec![] },
    }]);
    value
}

fn sealed_payload(
    public: &serde_json::Value,
    key: &AuthorizationKey,
    revision: u64,
) -> serde_json::Value {
    let (raw, root, hash) = signed(public);
    let trust = BootstrapTrust::from_hex(&root, &hash).unwrap();
    let configuration = BootstrapConfiguration::from_json(&raw, &trust).unwrap();
    let mut value = public.clone();
    value["authorization"] = serde_json::json!({
        "sealed": configuration.seal_authorization(key, revision).unwrap(),
    });
    value
}

fn stage_checkpoint(directory: &Directory, state: Checkpoint) {
    let configuration = directory.path();
    let checkpoint = directory.checkpoint();
    let files = LockedFiles::open(&configuration, &checkpoint).unwrap();
    files.checkpoint.replace(&state.bytes()).unwrap();
}

fn assert_files_unchanged(
    directory: &Directory,
    configuration: &(Vec<u8>, u64, u64, u32, std::time::SystemTime),
    checkpoint: &(Vec<u8>, u64, u64, u32, std::time::SystemTime),
) {
    assert_eq!(snapshot(&directory.path()), *configuration);
    assert_eq!(snapshot(&directory.checkpoint()), *checkpoint);
    directory.assert_only_target();
}

#[test]
fn public_policy_can_become_confidential_but_cannot_return_to_public_on_restriction_path() {
    let key = authorization_key(23);
    let directory = Directory::new();
    let clear = public_payload(true);
    let (original, root, old_hash) = signed(&clear);
    let trust = BootstrapTrust::from_hex(&root, &old_hash).unwrap();
    directory.write(&original);
    directory.initialize(&trust);
    let before = snapshot(&directory.path());
    let checkpoint_before = snapshot(&directory.checkpoint());
    let (candidate, _, new_hash) = signed(&sealed_payload(&clear, &key, 1));
    let publication = CredentialPublication::new(&trust, &new_hash).unwrap();
    assert_eq!(
        publication.publish(&directory.path(), &directory.checkpoint(), &candidate),
        Err("authorization_key_required")
    );
    assert_files_unchanged(&directory, &before, &checkpoint_before);
    publication
        .publish_with_authorization_key(
            &directory.path(),
            &directory.checkpoint(),
            &candidate,
            &key,
        )
        .unwrap();
    let current = trust.for_configuration(&new_hash).unwrap();
    let loaded = load_configuration(&directory.path(), &directory.checkpoint(), &current)
        .unwrap()
        .unlock_authorization(&key)
        .unwrap();
    assert_eq!(
        loaded
            .into_parts()
            .2
            .allowed_capabilities(&package(MANIFEST, SOURCE)),
        Ok(&[Capability::AppHandle][..])
    );
    let installed = snapshot(&directory.path());
    let checkpoint_installed = snapshot(&directory.checkpoint());
    let (public_denial, _, denial_hash) = signed(&public_payload(false));
    assert_eq!(
        CredentialPublication::new(&current, &denial_hash)
            .unwrap()
            .publish_with_authorization_key(
                &directory.path(),
                &directory.checkpoint(),
                &public_denial,
                &key,
            ),
        Err("authorization_update_not_restrictive")
    );
    assert_files_unchanged(&directory, &installed, &checkpoint_installed);
}

#[test]
fn sealed_restrictions_require_key_while_identical_envelope_allows_credential_revocation() {
    let key = authorization_key(29);
    let wrong_key = authorization_key(31);
    let directory = Directory::new();
    let mut clear = public_payload(true);
    let sealed = sealed_payload(&clear, &key, 1);
    let (original, root, old_hash) = signed(&sealed);
    let trust = BootstrapTrust::from_hex(&root, &old_hash).unwrap();
    directory.write(&original);
    directory.initialize(&trust);
    assert!(!original.contains("host.app.handle"));

    // A credential-only restriction preserves the exact confidential bytes and
    // does not require the publisher to obtain the authorization key.
    let mut credential_only = sealed;
    credential_only["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    clear["subjects"][0]["credentialHash"] = serde_json::Value::Null;
    let (credential_update, _, credential_hash) = signed(&credential_only);
    CredentialPublication::new(&trust, &credential_hash)
        .unwrap()
        .publish(
            &directory.path(),
            &directory.checkpoint(),
            &credential_update,
        )
        .unwrap();
    let current = trust.for_configuration(&credential_hash).unwrap();
    let before = snapshot(&directory.path());
    let checkpoint_before = snapshot(&directory.checkpoint());

    clear["authorization"][0]["capabilities"] = serde_json::json!([]);
    let restricted = sealed_payload(&clear, &key, 2);
    let (candidate, _, new_hash) = signed(&restricted);
    let publication = CredentialPublication::new(&current, &new_hash).unwrap();
    assert_eq!(
        publication.publish(&directory.path(), &directory.checkpoint(), &candidate),
        Err("authorization_key_required")
    );
    assert_files_unchanged(&directory, &before, &checkpoint_before);
    assert_eq!(
        publication.publish_with_authorization_key(
            &directory.path(),
            &directory.checkpoint(),
            &candidate,
            &wrong_key,
        ),
        Err("authorization_integrity")
    );
    assert_files_unchanged(&directory, &before, &checkpoint_before);
    publication
        .publish_with_authorization_key(
            &directory.path(),
            &directory.checkpoint(),
            &candidate,
            &key,
        )
        .unwrap();

    let current = current.for_configuration(&new_hash).unwrap();
    let loaded = load_configuration(&directory.path(), &directory.checkpoint(), &current)
        .unwrap()
        .unlock_authorization(&key)
        .unwrap();
    let (_, _, policy) = loaded.into_parts();
    assert_eq!(
        policy.allowed_capabilities(&package(MANIFEST, SOURCE)),
        Ok(&[][..])
    );
    let installed = snapshot(&directory.path());
    let checkpoint_installed = snapshot(&directory.checkpoint());

    // A newly authenticated and newer envelope must not restore a removed
    // allowance. Re-sealing an equal revision is independently rejected.
    clear["authorization"][0]["capabilities"] = serde_json::json!([Capability::AppHandle]);
    let expanded = sealed_payload(&clear, &key, 3);
    let (expanded, _, expanded_hash) = signed(&expanded);
    assert_eq!(
        CredentialPublication::new(&current, &expanded_hash)
            .unwrap()
            .publish_with_authorization_key(
                &directory.path(),
                &directory.checkpoint(),
                &expanded,
                &key,
            ),
        Err("authorization_update_not_restrictive")
    );
    assert_files_unchanged(&directory, &installed, &checkpoint_installed);
    clear["authorization"][0]["capabilities"] = serde_json::json!([]);
    let same_revision = sealed_payload(&clear, &key, 2);
    let (same_revision, _, same_hash) = signed(&same_revision);
    assert_eq!(
        CredentialPublication::new(&current, &same_hash)
            .unwrap()
            .publish_with_authorization_key(
                &directory.path(),
                &directory.checkpoint(),
                &same_revision,
                &key,
            ),
        Err("authorization_revision_invalid")
    );
    assert_files_unchanged(&directory, &installed, &checkpoint_installed);
}

#[test]
fn confidential_recovery_authenticates_old_new_and_ready_before_confirming_commit() {
    let key = authorization_key(37);
    let wrong_key = authorization_key(41);
    let directory = Directory::new();
    let mut clear = public_payload(true);
    let (original, root, old_hash) = signed(&sealed_payload(&clear, &key, 1));
    let trust = BootstrapTrust::from_hex(&root, &old_hash).unwrap();
    directory.write(&original);
    directory.initialize(&trust);
    clear["authorization"][0]["capabilities"] = serde_json::json!([]);
    let (candidate, _, new_hash) = signed(&sealed_payload(&clear, &key, 2));
    let proposed = trust.for_configuration(&new_hash).unwrap();
    let publication = CredentialPublication::new(&trust, &new_hash).unwrap();

    // Explicit valid intermediate files test forward recovery, not injected
    // fsync failure, SIGKILL or power loss.
    stage_checkpoint(&directory, Checkpoint::pending(&trust, &proposed));
    let original_before = snapshot(&directory.path());
    let pending = snapshot(&directory.checkpoint());
    for expectation in [&trust, &proposed] {
        assert_eq!(
            load_configuration(&directory.path(), &directory.checkpoint(), expectation).err(),
            Some("credential_checkpoint_pending")
        );
    }
    assert_eq!(
        publication.recover(&directory.path(), &directory.checkpoint(), &candidate),
        Err("authorization_key_required")
    );
    assert_eq!(
        publication.recover_with_authorization_key(
            &directory.path(),
            &directory.checkpoint(),
            &candidate,
            &wrong_key,
        ),
        Err("authorization_integrity")
    );
    assert_files_unchanged(&directory, &original_before, &pending);
    publication
        .recover_with_authorization_key(
            &directory.path(),
            &directory.checkpoint(),
            &candidate,
            &key,
        )
        .unwrap();
    let installed = snapshot(&directory.path());

    // The content can already be new while the independent authority is still
    // pending. A keyless or wrong-key confirmation must leave it unresolved.
    stage_checkpoint(&directory, Checkpoint::pending(&trust, &proposed));
    let pending_new = snapshot(&directory.checkpoint());
    assert_eq!(
        publication.recover(&directory.path(), &directory.checkpoint(), &candidate),
        Err("authorization_key_required")
    );
    assert_eq!(
        publication.recover_with_authorization_key(
            &directory.path(),
            &directory.checkpoint(),
            &candidate,
            &wrong_key,
        ),
        Err("authorization_integrity")
    );
    assert_files_unchanged(&directory, &installed, &pending_new);
    publication
        .recover_with_authorization_key(
            &directory.path(),
            &directory.checkpoint(),
            &candidate,
            &key,
        )
        .unwrap();
    let ready = snapshot(&directory.checkpoint());
    assert_eq!(snapshot(&directory.path()), installed);

    // Lost-response confirmation validates the confidential candidate again;
    // it cannot treat an already-ready public checkpoint as proof of the key.
    assert_eq!(
        publication.recover_with_authorization_key(
            &directory.path(),
            &directory.checkpoint(),
            &candidate,
            &wrong_key,
        ),
        Err("authorization_integrity")
    );
    assert_files_unchanged(&directory, &installed, &ready);
    publication
        .recover_with_authorization_key(
            &directory.path(),
            &directory.checkpoint(),
            &candidate,
            &key,
        )
        .unwrap();
    assert_files_unchanged(&directory, &installed, &ready);
    let reopened = load_configuration(&directory.path(), &directory.checkpoint(), &proposed)
        .unwrap()
        .unlock_authorization(&key)
        .unwrap();
    assert_eq!(
        reopened
            .into_parts()
            .2
            .allowed_capabilities(&package(MANIFEST, SOURCE)),
        Ok(&[][..])
    );
}
