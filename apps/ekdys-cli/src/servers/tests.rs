use super::*;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "ekdys-server-registry-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }
    fn file(&self) -> PathBuf {
        self.0.join("servers")
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn key() -> RegistryKey {
    RegistryKey::new(Zeroizing::new([9; 32])).unwrap()
}
const PROFILE: &str = "1111111111111111111111111111111111111111111111111111111111111111";
fn control() -> Control<'static> {
    Control::new(Instant::now() + Duration::from_secs(15), &|| false)
}
fn save(registry: &mut Registry, change: Option<Change<'_>>) -> serde_json::Value {
    let control = control();
    let prepared = registry.prepare(change, &control).unwrap();
    let hash = prepared.details()["sha256"].as_str().unwrap().to_owned();
    prepared.commit(&hash, &control).unwrap()
}
#[test]
fn encrypted_registry_reopens_only_with_independent_key_profile_and_current_hash() {
    let directory = Directory::new();
    let path = directory.file();
    let control = control();
    let mut registry = Registry::initialize(&path, PROFILE, key(), &control).unwrap();
    let result = save(&mut registry, None);
    registry.close().unwrap();
    assert_eq!(fs::metadata(&path).unwrap().len(), RECORD_CHARS as u64);
    assert!(!fs::read_to_string(&path).unwrap().contains("bindings"));
    let hash = result["sha256"].as_str().unwrap();
    assert_eq!(
        Registry::open(
            &path,
            PROFILE,
            hash,
            RegistryKey::new(Zeroizing::new([8; 32])).unwrap(),
            &control
        )
        .err(),
        Some("server_registry_authentication")
    );
    assert_eq!(
        Registry::open(&path, &"2".repeat(64), hash, key(), &control).err(),
        Some("server_registry_authentication")
    );
    assert_eq!(
        Registry::open(&path, PROFILE, &"0".repeat(64), key(), &control).err(),
        Some("server_registry_hash_mismatch")
    );
    let registry = Registry::open(&path, PROFILE, hash, key(), &control).unwrap();
    assert_eq!(registry.details(&control).unwrap(), result);
    registry.close().unwrap();
}
#[test]
fn failed_confirmation_and_cancellation_preserve_source_then_fresh_owner_recovers() {
    let directory = Directory::new();
    let path = directory.file();
    let control = control();
    let mut registry = Registry::initialize(&path, PROFILE, key(), &control).unwrap();
    let first = save(&mut registry, None);
    let bytes = fs::read(&path).unwrap();
    let prepared = registry
        .prepare(Some(Change::Default(None)), &control)
        .unwrap();
    assert_eq!(
        prepared.commit(&"0".repeat(64), &control).err(),
        Some("server_registry_confirmation")
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let prepared = registry
        .prepare(Some(Change::Default(None)), &control)
        .unwrap();
    let candidate = prepared.details()["sha256"].as_str().unwrap().to_owned();
    assert_eq!(
        prepared
            .commit(
                &candidate,
                &Control::new(Instant::now() + Duration::from_secs(1), &|| true)
            )
            .err(),
        Some("server_cancelled")
    );
    assert_eq!(
        registry.details(&control).err(),
        Some("server_registry_retired")
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
    Registry::open(
        &path,
        PROFILE,
        first["sha256"].as_str().unwrap(),
        key(),
        &control,
    )
    .unwrap()
    .close()
    .unwrap();
}
#[test]
fn lease_symlink_hardlink_permissions_and_stale_source_are_refused() {
    let directory = Directory::new();
    let path = directory.file();
    let control = control();
    let mut registry = Registry::initialize(&path, PROFILE, key(), &control).unwrap();
    let saved = save(&mut registry, None);
    let expected = saved["sha256"].as_str().unwrap();
    assert_eq!(
        Registry::open(&path, PROFILE, expected, key(), &control).err(),
        Some("server_registry_busy")
    );
    let bytes = fs::read(&path).unwrap();
    fs::rename(&path, directory.0.join("original")).unwrap();
    fs::write(&path, bytes).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        registry.details(&control).err(),
        Some("server_registry_changed")
    );
    registry.close().unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        Registry::open(&path, PROFILE, expected, key(), &control).err(),
        Some("server_registry_permissions")
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&path, directory.0.join("link")).unwrap();
    assert_eq!(
        Registry::open(&path, PROFILE, expected, key(), &control).err(),
        Some("server_registry_target_invalid")
    );
    fs::remove_file(directory.0.join("link")).unwrap();
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(directory.0.join("original"), &path).unwrap();
    assert_eq!(
        Registry::open(&path, PROFILE, expected, key(), &control).err(),
        Some("server_registry_target_invalid")
    );
}
#[test]
fn local_binding_is_explicit_and_does_not_grant_or_contact_a_server() {
    let package = ekdys_package::Package::read(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/peer-ts"),
    )
    .unwrap();
    let directory = Directory::new();
    let control = control();
    let mut registry = Registry::initialize(&directory.file(), PROFILE, key(), &control).unwrap();
    save(&mut registry, None);
    assert_eq!(
        registry.probe(&package, "instance", &control).err(),
        Some("server_default_missing")
    );
    assert_eq!(
        registry
            .prepare(
                Some(Change::Bind {
                    package: &package,
                    instance: "instance",
                    destination: "default"
                }),
                &control
            )
            .err(),
        Some("server_default_missing")
    );
    let saved = save(
        &mut registry,
        Some(Change::Bind {
            package: &package,
            instance: "instance",
            destination: "local",
        }),
    );
    assert_eq!(saved["bindings"][0]["route"]["mode"], "local");
    assert_eq!(
        registry.probe(&package, "instance", &control).err(),
        Some("server_binding_local")
    );
    save(&mut registry, Some(Change::Unbind("instance")));
    assert_eq!(
        registry.probe(&package, "instance", &control).err(),
        Some("server_default_missing")
    );
    registry.close().unwrap();
}

#[test]
fn local_configuration_frames_authenticate_direction_profile_and_every_byte() {
    use crate::server_channel::{LocalCipher, MAX_MESSAGE_BYTES};
    let cipher = LocalCipher::new(Zeroizing::new([9; 32]), PROFILE).unwrap();
    let plaintext = b"https://private.example.test plugin-instance";
    for tag in [0, 1, 2] {
        let envelope = cipher
            .seal(tag, Zeroizing::new(plaintext.to_vec()))
            .unwrap();
        assert!(!envelope.windows(plaintext.len()).any(|b| b == plaintext));
        assert_eq!(&*cipher.open(tag, &envelope).unwrap(), plaintext);
        assert_eq!(
            cipher.open((tag + 1) % 3, &envelope).err(),
            Some("server_channel_authentication")
        );
        assert_eq!(
            LocalCipher::new(Zeroizing::new([9; 32]), &"2".repeat(64))
                .unwrap()
                .open(tag, &envelope)
                .err(),
            Some("server_channel_authentication")
        );
        let mut damaged = envelope.clone();
        damaged[32] ^= 1;
        assert_eq!(
            cipher.open(tag, &damaged).err(),
            Some("server_channel_authentication")
        );
        assert_eq!(
            cipher.open(tag, &envelope[..envelope.len() - 1]).err(),
            Some("server_channel_authentication")
        );
    }
    assert_eq!(
        cipher
            .seal(0, Zeroizing::new(vec![0; MAX_MESSAGE_BYTES + 1]))
            .err(),
        Some("server_channel_invalid")
    );
    assert_eq!(
        &*cipher
            .open(
                2,
                &cipher
                    .seal(2, Zeroizing::new(b"recovered".to_vec()))
                    .unwrap()
            )
            .unwrap(),
        b"recovered"
    );
}

#[test]
fn authenticated_but_invalid_json_padding_and_references_are_rejected_without_replacement() {
    let directory = Directory::new();
    let path = directory.file();
    let control = control();
    for (json, padding) in [
        (r#"[1,1,[],null,[]]"#, false),
        (
            r#"{"version":1,"version":1,"revision":1,"servers":[],"default":null,"bindings":[]}"#,
            false,
        ),
        (
            r#"{"version":1,"revision":1,"servers":[],"default":null,"bindings":[],"extra":true}"#,
            false,
        ),
        (
            r#"{"version":1,"revision":1,"servers":[],"default":"absent","bindings":[]}"#,
            false,
        ),
        (
            r#"{"version":1,"revision":1,"servers":[],"default":null,"bindings":[]}"#,
            true,
        ),
    ] {
        let mut plain = Zeroizing::new(vec![0; PLAIN_BYTES]);
        plain[..4].copy_from_slice(&(json.len() as u32).to_be_bytes());
        plain[4..4 + json.len()].copy_from_slice(json.as_bytes());
        if padding {
            plain[PLAIN_BYTES - 1] = 1;
        }
        let mut envelope = vec![0; PLAIN_BYTES + 48];
        key()
            .0
            .seal_payload(
                DOMAIN,
                &parse_hex(PROFILE).unwrap(),
                &mut plain,
                &mut envelope,
            )
            .unwrap();
        let ciphertext = encode_hex(&envelope);
        fs::write(&path, &ciphertext).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(
            Registry::open(
                &path,
                PROFILE,
                &encode_hex(&hash(ciphertext.as_bytes())),
                key(),
                &control
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), ciphertext);
    }
}
