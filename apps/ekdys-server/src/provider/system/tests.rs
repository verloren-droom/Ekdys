//! Protocol/file tests do not qualify systemd custody on the executing OS.

use super::*;
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "ekdys-system-credentials-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("system credential fixture directory failed: {error}"),
            }
        }
    }

    fn encrypted(&self) -> PathBuf {
        self.0.join("provider.cred")
    }

    fn write_public_cipher_fixture(&self) {
        fs::write(
            self.encrypted(),
            b"public encrypted-file validation fixture",
        )
        .unwrap();
        fs::set_permissions(self.encrypted(), fs::Permissions::from_mode(0o600)).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let removed = fs::remove_dir_all(&self.0);
        if !std::thread::panicking() {
            removed.expect("remove only this system credential fixture");
        }
    }
}

#[test]
fn public_selection_rejects_ambiguous_paths_and_names_without_opening_the_credential() {
    let fixture = Fixture::new();
    let helper = std::env::current_exe().unwrap();
    for name in ["", ".", "..", "a/b", "a b", "a\0b", "凭据", "--name=other"] {
        assert_eq!(
            SystemCredentialPlan::new(&helper, &fixture.encrypted(), name).err(),
            Some("invalid_system_credentials_name"),
        );
    }
    assert_eq!(
        SystemCredentialPlan::new(&helper, &fixture.encrypted(), &"x".repeat(256)).err(),
        Some("invalid_system_credentials_name"),
    );
    for path in [
        Path::new("relative.cred"),
        Path::new("/"),
        Path::new("/provider/"),
        Path::new("/provider/."),
        Path::new("/provider/.."),
    ] {
        assert_eq!(
            SystemCredentialPlan::new(&helper, path, "provider").err(),
            Some("invalid_system_credentials_path"),
        );
    }
    SystemCredentialPlan::new(&helper, &fixture.encrypted(), &"x".repeat(255)).unwrap();
    assert!(!fixture.encrypted().exists());
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 0);
}

#[test]
fn fixed_supply_validates_distinct_keys_and_nonzero_public_selection() {
    let mut frame = Zeroizing::new([23; SUPPLY_BYTES]);
    frame[32..64].fill(47);
    frame[64..].fill(59);
    for bytes in [&frame[..95], &[0; 97][..], &[0; 96][..], &[23; 96][..]] {
        assert_eq!(
            DecodedKeys::from_frame(bytes).err(),
            Some("invalid_system_credentials"),
        );
    }
    for range in [0..32, 32..64, 64..96] {
        let mut invalid = Zeroizing::new(*frame);
        invalid[range].fill(0);
        assert_eq!(
            DecodedKeys::from_frame(&invalid[..]).err(),
            Some("invalid_system_credentials"),
        );
    }
    for value in [23, 47] {
        let mut invalid = Zeroizing::new(*frame);
        invalid[64..].fill(value);
        assert_eq!(
            DecodedKeys::from_frame(&invalid[..]).err(),
            Some("invalid_system_credentials")
        );
    }
    let keys = DecodedKeys::from_frame(&frame[..]).unwrap();
    assert!(
        keys.caller_seed.iter().all(|byte| *byte == 23),
        "caller_owner_changed"
    );
    assert!(
        keys.master.iter().all(|byte| *byte == 47),
        "master_owner_changed"
    );
    assert!(
        keys.selected_record_hash == [59; 32],
        "selected_record_changed"
    );
}

#[test]
fn public_encryption_modes_reject_host_mixed_null_unknown_and_truncated_headers() {
    for encoded in [
        "DHzAexF2RZGcSwvqCLwg/g==",
        "+vfrk0HjQSyhpDb5Wik2Lw==",
        "1AYt+3GtTIaAS0DvEYDx/A==",
        "Xi1cdgNyTq+EPG+19kCY9Q==",
    ] {
        assert_eq!(validate_encryption(encoded.as_bytes()), Ok(()));
        let wrapped: Vec<_> = encoded.bytes().flat_map(|byte| [byte, b'\n']).collect();
        assert_eq!(validate_encryption(&wrapped), Ok(()));
    }
    for encoded in [
        "Whxqht+dQJax1aZeCGLxmg==", // Host key.
        "k6iUCUh0RJCQyvL8k8q1Uw==", // Host + TPM.
        "BYRp2vb1QySABUnaD46i+w==", // Null key.
        "AAAAAAAAAAAAAAAAAAAAAA==", // Unknown format.
        "DHzAexF2RZGcSwvqCLwg/",    // Less than the complete 128-bit ID.
        "DHzAexF2RZGcSwvqCLwg_",    // URL alphabet is not this format.
        "",
    ] {
        assert_eq!(
            validate_encryption(encoded.as_bytes()),
            Err("system_credentials_encryption")
        );
    }
}

#[test]
fn final_source_observation_rejects_replacement_missing_and_changed_permissions_without_reload() {
    let fixture = Fixture::new();
    fixture.write_public_cipher_fixture();
    let plan = SystemCredentialPlan::new(
        &std::env::current_exe().unwrap(),
        &fixture.encrypted(),
        "provider",
    )
    .unwrap();
    let frozen = read_encrypted(&fixture.encrypted()).unwrap();
    let digest = ring::digest::digest(&ring::digest::SHA256, &frozen);
    let fingerprint: [u8; 32] = digest.as_ref().try_into().unwrap();
    assert_eq!(verify_source(&plan, &fingerprint), Ok(()));
    fs::write(fixture.encrypted(), b"different public ciphertext").unwrap();
    assert_eq!(
        verify_source(&plan, &fingerprint),
        Err("system_credentials_changed")
    );
    fixture.write_public_cipher_fixture();
    assert_eq!(verify_source(&plan, &fingerprint), Ok(()));
    fs::set_permissions(fixture.encrypted(), fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        verify_source(&plan, &fingerprint),
        Err("system_credentials_permissions")
    );
    fs::remove_file(fixture.encrypted()).unwrap();
    assert_eq!(
        verify_source(&plan, &fingerprint),
        Err("system_credentials_missing")
    );
}

#[test]
fn encrypted_file_checks_permissions_size_type_links_and_missing_source() {
    let fixture = Fixture::new();
    assert_eq!(
        read_encrypted(&fixture.encrypted()).err(),
        Some("system_credentials_missing"),
    );
    fixture.write_public_cipher_fixture();
    drop(read_encrypted(&fixture.encrypted()).unwrap());
    fs::set_permissions(&fixture.0, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        read_encrypted(&fixture.encrypted()).err(),
        Some("system_credentials_permissions")
    );
    fs::set_permissions(&fixture.0, fs::Permissions::from_mode(0o700)).unwrap();
    let parent_alias = fixture.0.join("parent-alias");
    symlink(&fixture.0, &parent_alias).unwrap();
    assert_eq!(
        read_encrypted(&parent_alias.join("provider.cred")).err(),
        Some("invalid_system_credentials_path")
    );
    fs::remove_file(parent_alias).unwrap();
    fs::set_permissions(fixture.encrypted(), fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        read_encrypted(&fixture.encrypted()).err(),
        Some("system_credentials_permissions"),
    );
    fs::set_permissions(fixture.encrypted(), fs::Permissions::from_mode(0o600)).unwrap();
    let alias = fixture.0.join("alias.cred");
    fs::hard_link(fixture.encrypted(), &alias).unwrap();
    assert_eq!(
        read_encrypted(&fixture.encrypted()).err(),
        Some("invalid_system_credentials_file"),
    );
    fs::remove_file(&alias).unwrap();
    symlink(fixture.encrypted(), &alias).unwrap();
    assert_eq!(
        read_encrypted(&alias).err(),
        Some("invalid_system_credentials_path"),
    );
    fs::remove_file(alias).unwrap();
    for length in [0, MAX_ENCRYPTED_BYTES + 1] {
        fs::OpenOptions::new()
            .write(true)
            .open(fixture.encrypted())
            .unwrap()
            .set_len(length)
            .unwrap();
        assert_eq!(
            read_encrypted(&fixture.encrypted()).err(),
            Some("invalid_system_credentials_file"),
        );
    }
    let directory = fixture.0.join("directory");
    fs::create_dir(&directory).unwrap();
    assert_eq!(
        read_encrypted(&directory).err(),
        Some("invalid_system_credentials_file"),
    );
}

#[test]
fn protocol_owner_rejects_control_before_spawning_an_unavailable_program() {
    for (cancelled, deadline, expected) in [
        (
            true,
            Instant::now() + Duration::from_secs(5),
            "system_credentials_cancelled",
        ),
        (false, Instant::now(), "system_credentials_timeout"),
    ] {
        assert_eq!(
            process::load(
                Command::new("/an-explicitly-absent-provider-test-program"),
                b"public cipher fixture",
                deadline,
                &AtomicBool::new(cancelled),
            )
            .err(),
            Some(expected),
        );
    }
}

#[test]
fn direct_child_protocol_requires_exact_output_empty_diagnostics_and_success_then_recovers() {
    // These shell builtins emit public synthetic protocol bytes; neither the
    // fixture nor this test invokes systemd or qualifies OS key custody.
    for (program, expected) in [
        ("printf '%095d' 1", Some("invalid_system_credentials")),
        ("printf '%097d' 1", Some("system_credentials_output")),
        (
            "printf '%032d%032d%032d' 1 2 3; printf diagnostic >&2",
            Some("system_credentials_output"),
        ),
        ("exit 7", Some("system_credentials_unavailable")),
        ("printf '%032d%032d%032d' 1 2 3", None),
    ] {
        let mut command = Command::new("/bin/sh");
        let program = format!("while IFS= read -r line; do :; done\n{program}");
        command.args(["-c", &program]).env_clear().current_dir("/");
        let result = process::load(
            command,
            b"public cipher fixture",
            Instant::now() + Duration::from_secs(5),
            &AtomicBool::new(false),
        );
        if let Some(expected) = expected {
            assert_eq!(result.err(), Some(expected));
        } else {
            let keys = result.unwrap();
            assert!(
                keys.caller_seed[31] == b'1'
                    && keys.master[31] == b'2'
                    && keys.selected_record_hash[31] == b'3',
                "synthetic_supply_changed"
            );
        }
    }
}

#[test]
fn synthetic_loader_checks_real_arguments_frozen_input_keys_and_final_source_observation() {
    // Exercise the production assembly with a synthetic protocol executable.
    // This fixture neither authenticates ciphertext nor invokes TPM/systemd.
    let fixture = Fixture::new();
    fs::write(fixture.encrypted(), b"DHzAexF2RZGcSwvqCLwg/g==\n").unwrap();
    fs::set_permissions(fixture.encrypted(), fs::Permissions::from_mode(0o600)).unwrap();
    let helper = fixture.0.join("synthetic-helper");
    fs::write(
        &helper,
        concat!(
            "#!/bin/sh\n",
            "[ \"$#\" -eq 8 ] || exit 91\n",
            "[ \"$1\" = --no-ask-password ] || exit 91\n",
            "[ \"$2\" = --refuse-null ] || exit 91\n",
            "[ \"$3\" = --quiet ] || exit 91\n",
            "[ \"$4\" = --no-pager ] || exit 91\n",
            "[ \"$5\" = --name=provider ] || exit 91\n",
            "[ \"$6\" = decrypt ] || exit 91\n",
            "[ \"$7\" = - ] && [ \"$8\" = - ] || exit 91\n",
            "IFS= read -r ciphertext || exit 92\n",
            "[ \"$ciphertext\" = 'DHzAexF2RZGcSwvqCLwg/g==' ] || exit 93\n",
            "if IFS= read -r extra; then exit 94; fi\n",
            "printf '%032d%032d%032d' 1 2 3\n",
        ),
    )
    .unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    let plan = SystemCredentialPlan::new(&helper, &fixture.encrypted(), "provider").unwrap();
    let keys = plan
        .load_once(
            Instant::now() + Duration::from_secs(5),
            &AtomicBool::new(false),
        )
        .unwrap();
    let (caller, master, selection) = keys.into_parts();
    assert!(
        caller[..31].iter().all(|byte| *byte == b'0') && caller[31] == b'1',
        "synthetic_caller_changed"
    );
    assert!(
        master[..31].iter().all(|byte| *byte == b'0') && master[31] == b'2',
        "synthetic_master_changed"
    );
    let mut selected_hash = [b'0'; 32];
    selected_hash[31] = b'3';
    assert_eq!(selection.record_hash(), &selected_hash);
    assert_eq!(
        selection.record_hash_hex(),
        crate::encoding::encode_hex(&selected_hash)
    );
    assert_eq!(
        verify_source(selection.plan, &selection.fingerprint),
        Ok(())
    );
    fs::write(fixture.encrypted(), b"changed public ciphertext\n").unwrap();
    assert_eq!(
        verify_source(selection.plan, &selection.fingerprint),
        Err("system_credentials_changed")
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
fn non_linux_load_cannot_open_or_execute_a_backend_to_claim_system_custody() {
    let fixture = Fixture::new();
    let plan = SystemCredentialPlan::new(
        &std::env::current_exe().unwrap(),
        &fixture.encrypted(),
        "provider",
    )
    .unwrap();
    assert_eq!(
        plan.load(Instant::now(), &AtomicBool::new(true)).err(),
        Some("system_credentials_unsupported"),
    );
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 0);
}
