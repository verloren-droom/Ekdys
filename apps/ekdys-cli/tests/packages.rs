//! Actual package CLI: explicit format/trust selection through original load.
#![cfg(unix)]
use ekdys_core::encoding::{encode_hex, parse_hex};
use ring::{
    digest::{SHA256, digest},
    signature::{Ed25519KeyPair, KeyPair},
};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
#[path = "../../../tests/support/process.rs"]
mod process;

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "ekdys-signed-package-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn signed(record: &serde_json::Value) -> (String, String, String) {
    let raw = record.to_string();
    let pair = Ed25519KeyPair::from_seed_unchecked(&[19; 32]).unwrap();
    let mut message = b"Ekdys plugin release\0\x01".to_vec();
    message.extend_from_slice(&(raw.len() as u64).to_be_bytes());
    message.extend_from_slice(raw.as_bytes());
    (
        raw.clone(),
        encode_hex(pair.sign(&message).as_ref()),
        encode_hex(digest(&SHA256, raw.as_bytes()).as_ref()),
    )
}
fn invoke(args: &[&std::ffi::OsStr]) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-cli"));
    command.arg("package").args(args).stdin(Stdio::null());
    let (out, timed_out) = process::run(command, false, false).unwrap();
    assert!(!timed_out);
    out
}

#[test]
fn a_new_package_installs_when_the_expected_digest_matches() {
    let directory = Directory::new();
    let source = directory.0.join("candidate");
    fs::create_dir(&source).unwrap();
    fs::write(
        source.join("plugin.json"),
        include_str!("../../../tests/fixtures/plugins/probe-js/plugin.json"),
    )
    .unwrap();
    let entry = source.join("plugin.js");
    let script = include_str!("../../../tests/fixtures/plugins/probe-js/plugin.js");
    fs::write(&entry, format!("{script}\n")).unwrap();
    let observed = invoke(&["fingerprint".as_ref(), source.as_os_str()]);
    assert!(observed.status.success());
    let package = std::str::from_utf8(&observed.stdout).unwrap().trim();
    assert!(parse_hex::<32>(package).is_some());

    let destination = directory.0.join("installed");
    let wrong = "0".repeat(64);
    let mut args = [
        "install".as_ref(),
        "local".as_ref(),
        source.as_os_str(),
        destination.as_os_str(),
        wrong.as_ref(),
    ];
    assert_eq!(invoke(&args).stderr, b"package_reference_mismatch\n");
    assert!(!destination.exists());
    args[4] = package.as_ref();
    let result = invoke(&args);
    assert!(result.status.success(), "{result:?}");
    let verify = ["verify".as_ref(), destination.as_os_str(), package.as_ref()];
    assert!(invoke(&verify).status.success());
    let manifest = destination.join("plugin.json");
    assert_eq!(
        fs::metadata(&manifest).unwrap().permissions().mode() & 0o777,
        0o400
    );
    if !nix::unistd::geteuid().is_root() {
        assert_eq!(
            fs::OpenOptions::new()
                .write(true)
                .open(&manifest)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::PermissionDenied
        );
    }
    // An OS owner can replace a read-only file. The installed digest still binds its exact bytes.
    let original = fs::read_to_string(&manifest).unwrap();
    fs::remove_file(&manifest).unwrap();
    fs::write(&manifest, format!("{original}\n")).unwrap();
    assert_eq!(invoke(&verify).stderr, b"package_reference_mismatch\n");
    fs::write(&manifest, original).unwrap();
    fs::write(destination.join("plugin.js"), format!("{script}\n\n")).unwrap();
    assert_eq!(invoke(&verify).stderr, b"package_reference_mismatch\n");
}

#[test]
fn signed_archive_cli_rejects_stale_tampered_revoked_then_recovers_and_preserves_existing() {
    let directory = Directory::new();
    let vector: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/package-archives.json"
    ))
    .unwrap();
    let archive: Vec<u8> = vector["archiveHex"]
        .as_str()
        .unwrap()
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|v| u8::from_str_radix(std::str::from_utf8(v).unwrap(), 16).unwrap())
        .collect();
    let artifact = directory.0.join("archive.tar.gz");
    fs::write(&artifact, archive).unwrap();
    let metadata = directory.0.join("release.json");
    let destination = directory.0.join("installed");
    let pair = Ed25519KeyPair::from_seed_unchecked(&[19; 32]).unwrap();
    let public = encode_hex(pair.public_key().as_ref());
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let expected = ekdys_package::package_sha256(
        include_str!("../../../tests/fixtures/plugins/probe-js/plugin.json"),
        include_str!("../../../tests/fixtures/plugins/probe-js/plugin.js"),
    )
    .unwrap();
    let mut record = serde_json::json!({"version":1,"sequence":7,"issuedAt":now-1,"expiresAt":now+600,"pluginId":"dev.ekdys.probe-js","packageVersion":"0.1.1","target":"portable-js","disposition":{"status":"active","archiveSha256":vector["archiveSha256"],"packageSha256":expected}});
    let (raw, signature, selected) = signed(&record);
    fs::write(&metadata, &raw).unwrap();
    let run = |signature: &str, hash: &str, sequence: &str| {
        invoke(&[
            "install".as_ref(),
            "local".as_ref(),
            artifact.as_os_str(),
            destination.as_os_str(),
            "--release".as_ref(),
            metadata.as_os_str(),
            signature.as_ref(),
            public.as_ref(),
            hash.as_ref(),
            sequence.as_ref(),
        ])
    };
    let out = run(&"0".repeat(128), &selected, "7");
    assert!(!out.status.success());
    assert_eq!(out.stderr, b"package_release_signature_invalid\n");
    assert!(!destination.exists());
    let out = run(&signature, &selected, "8");
    assert_eq!(out.stderr, b"package_release_sequence_mismatch\n");
    assert!(!destination.exists());
    fs::write(&metadata, format!("{raw} ")).unwrap();
    assert_eq!(
        run(&signature, &selected, "7").stderr,
        b"package_release_reference_mismatch\n"
    );
    let mut wrong_identity = record.clone();
    wrong_identity["pluginId"] = "dev.ekdys.other".into();
    let (wrong_raw, wrong_sig, wrong_hash) = signed(&wrong_identity);
    fs::write(&metadata, wrong_raw).unwrap();
    assert_eq!(
        run(&wrong_sig, &wrong_hash, "7").stderr,
        b"package_release_artifact_mismatch\n"
    );
    assert!(!destination.exists());
    record["sequence"] = 8.into();
    record["disposition"] = serde_json::json!({"status":"revoked"});
    let (revoked, revoked_sig, revoked_hash) = signed(&record);
    fs::write(&metadata, &revoked).unwrap();
    assert_eq!(
        run(&revoked_sig, &revoked_hash, "8").stderr,
        b"package_release_revoked\n"
    );
    fs::write(&metadata, &raw).unwrap();
    assert_eq!(
        run(&signature, &revoked_hash, "8").stderr,
        b"package_release_reference_mismatch\n"
    );
    assert!(!destination.exists());
    let out = run(&signature, &selected, "7");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"package_published\n");
    let receipt: serde_json::Value =
        serde_json::from_slice(&fs::read(destination.join("source.json")).unwrap()).unwrap();
    assert_eq!(receipt["origin"]["kind"], "signed_archive");
    let check = invoke(&["check-update".as_ref(), destination.as_os_str()]);
    assert!(check.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&check.stdout).unwrap()["status"],
        "plugin_update_unavailable"
    );
    assert_eq!(receipt["origin"]["coordinate"]["release_sha256"], selected);
    assert_eq!(
        fs::metadata(&destination).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let package = ekdys_package::Package::read(&destination).unwrap();
    assert_eq!(package.sha256(), &parse_hex::<32>(&expected).unwrap());
    let original = fs::read(destination.join("plugin.js")).unwrap();
    assert_eq!(
        run(&signature, &selected, "7").stderr,
        b"package_destination_exists\n"
    );
    assert_eq!(fs::read(destination.join("plugin.js")).unwrap(), original);
    let out = invoke(&[
        "verify".as_ref(),
        destination.as_os_str(),
        expected.as_ref(),
    ]);
    assert!(out.status.success());
    assert_eq!(out.stdout, b"package_verified\n");
    let verify = |signature: &str, hash: &str, sequence: &str| {
        invoke(&[
            "verify".as_ref(),
            destination.as_os_str(),
            "--release".as_ref(),
            metadata.as_os_str(),
            signature.as_ref(),
            public.as_ref(),
            hash.as_ref(),
            sequence.as_ref(),
        ])
    };
    assert!(verify(&signature, &selected, "7").status.success());
    fs::write(&metadata, revoked).unwrap();
    assert_eq!(
        verify(&revoked_sig, &revoked_hash, "8").stderr,
        b"package_release_revoked\n"
    );
    assert_eq!(fs::read(destination.join("plugin.js")).unwrap(), original);
}

#[test]
fn local_directory_and_archive_modes_publish_verify_preserve_and_recover() {
    let root = Directory::new();
    let manifest = include_str!("../../../tests/fixtures/plugins/probe-js/plugin.json");
    let script = include_str!("../../../tests/fixtures/plugins/probe-js/plugin.js");
    let source = root.0.join("built package");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("plugin.json"), manifest).unwrap();
    fs::write(source.join("plugin.js"), script).unwrap();
    let vector: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/package-archives.json"
    ))
    .unwrap();
    let artifact = root.0.join("built archive.tar.gz");
    let bytes = vector["archiveHex"].as_str().unwrap();
    let archive: Vec<_> = bytes
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|v| u8::from_str_radix(std::str::from_utf8(v).unwrap(), 16).unwrap())
        .collect();
    fs::write(&artifact, &archive).unwrap();
    let archive_hash = vector["archiveSha256"].as_str().unwrap();
    let expected = ekdys_package::package_sha256(manifest, script).unwrap();
    for (source, format, kind) in [
        (&source, vec![], "local"),
        (
            &artifact,
            vec!["--archive".as_ref(), archive_hash.as_ref()],
            "archive",
        ),
    ] {
        let destination = root.0.join(kind);
        let install = |hash: &str| {
            let mut args = vec![
                "install".as_ref(),
                "local".as_ref(),
                source.as_os_str(),
                destination.as_os_str(),
                hash.as_ref(),
            ];
            args.extend_from_slice(&format);
            invoke(&args)
        };
        let out = install(&"0".repeat(64));
        assert!(!out.status.success());
        assert_eq!(out.stderr, b"package_reference_mismatch\n");
        assert!(!destination.exists());
        let out = install(&expected);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.stdout, b"package_published\n");
        let receipt: serde_json::Value =
            serde_json::from_slice(&fs::read(destination.join("source.json")).unwrap()).unwrap();
        assert_eq!(receipt["origin"]["kind"], kind);
        let original = fs::read(destination.join("plugin.js")).unwrap();
        assert_eq!(install(&expected).stderr, b"package_destination_exists\n");
        assert_eq!(fs::read(destination.join("plugin.js")).unwrap(), original);
        let verify = || {
            invoke(&[
                "verify".as_ref(),
                destination.as_os_str(),
                expected.as_ref(),
            ])
        };
        assert_eq!(verify().stdout, b"package_verified\n");
        fs::write(destination.join("plugin.js"), "tampered").unwrap();
        assert!(!verify().status.success());
        fs::write(destination.join("plugin.js"), &original).unwrap();
        assert!(verify().status.success());
    }
    // Explicit archive selection must authenticate the compressed bytes before
    // parsing or publication, then allow a new legal operation after rejection.
    fs::write(&artifact, b"not a gzip file").unwrap();
    let destination = root.0.join("recovered");
    let args = [
        "install".as_ref(),
        "local".as_ref(),
        artifact.as_os_str(),
        destination.as_os_str(),
        expected.as_ref(),
        "--archive".as_ref(),
        archive_hash.as_ref(),
    ];
    assert_eq!(
        invoke(&args).stderr,
        b"package_archive_reference_mismatch\n"
    );
    assert!(!destination.exists());
    fs::write(&artifact, archive).unwrap();
    assert!(invoke(&args).status.success());
}

#[test]
fn github_subdirectories_and_explicit_modes_reject_before_network_or_publication() {
    let root = Directory::new();
    let destination = root.0.join("never-published");
    let roots = root.0.join("absent-roots.pem");
    let commit = "0123456789abcdef0123456789abcdef01234567";
    let expected = "a".repeat(64);
    let run = |repository: &str, commit: &str, path: &str, address: &str, format: &[&str]| {
        let mut args = vec![
            "install".as_ref(),
            "github".as_ref(),
            repository.as_ref(),
            commit.as_ref(),
            path.as_ref(),
            address.as_ref(),
            roots.as_os_str(),
            destination.as_os_str(),
            expected.as_ref(),
        ];
        args.extend(format.iter().map(std::ffi::OsStr::new));
        invoke(&args)
    };
    let repository = "https://github.com/fixture-owner/fixture-plugin";
    let package_directory = "dist/client";
    for directory in [package_directory, ""] {
        // Loopback must be rejected, even with a valid repository subdirectory.
        assert_eq!(
            run(repository, commit, directory, "127.0.0.1", &[]).stderr,
            b"package_address_rejected\n"
        );
        assert_eq!(
            run(
                repository,
                commit,
                directory,
                "127.0.0.1",
                &["--archive", &expected]
            )
            .stderr,
            b"package_address_rejected\n"
        );
        // Public address is parsed, but invalid archive trust is rejected before
        // the missing roots file is opened or any socket is created.
        assert_eq!(
            run(
                repository,
                commit,
                directory,
                "8.8.8.8",
                &["--archive", "bad"]
            )
            .stderr,
            b"package_archive_reference_invalid\n"
        );
    }
    for (repository, commit, path) in [
        (
            "https://github.com/fixture-owner/fixture-plugin.git?path=dist/client",
            commit,
            "",
        ),
        (repository, "main", package_directory),
        (repository, commit, "dist/../client"),
    ] {
        assert_eq!(
            run(repository, commit, path, "127.0.0.1", &[]).stderr,
            b"package_source_invalid\n"
        );
    }
    for format in [
        vec!["--archive"],
        vec!["--release", "record"],
        vec!["--archive", &expected, "--release", "record"],
    ] {
        let out = run(repository, commit, package_directory, "127.0.0.1", &format);
        assert!(!out.status.success());
        assert!(out.stderr.starts_with(b"package_arguments_invalid:"));
    }
    assert!(!destination.exists());
    assert!(!roots.exists());
}

#[test]
fn help_is_shared_and_removed_or_ambiguous_entries_have_no_side_effects() {
    let help = invoke(&["--help".as_ref()]);
    assert!(help.status.success());
    let help_text = std::str::from_utf8(&help.stdout).unwrap();
    assert!(help_text.contains("package install local"));
    assert!(help_text.contains("e.g. dist/client"));
    for command in ["install", "verify"] {
        let out = invoke(&[command.as_ref(), "--help".as_ref()]);
        assert!(out.status.success());
        assert_eq!(out.stdout, help.stdout);
    }
    let root = Directory::new();
    let destination = root.0.join("absent");
    let before = fs::read_dir(&root.0).unwrap().count();
    for old in [
        "install-local",
        "install-archive",
        "install-signed-archive",
        "install-github",
        "install-github-archive",
        "verify-signed",
    ] {
        assert!(!help_text.contains(old));
        let out = invoke(&[old.as_ref(), destination.as_os_str()]);
        assert!(!out.status.success());
        assert!(out.stderr.starts_with(b"package_arguments_invalid:"));
    }
    for args in [
        vec!["install".as_ref()],
        vec!["install".as_ref(), "auto".as_ref(), destination.as_os_str()],
        vec![
            "install".as_ref(),
            "local".as_ref(),
            destination.as_os_str(),
            destination.as_os_str(),
            "--release".as_ref(),
        ],
        vec![
            "install".as_ref(),
            "local".as_ref(),
            destination.as_os_str(),
            destination.as_os_str(),
            "--archive".as_ref(),
        ],
        vec![
            "verify".as_ref(),
            destination.as_os_str(),
            "--release".as_ref(),
        ],
    ] {
        let out = invoke(&args);
        assert!(!out.status.success());
        assert!(out.stderr.starts_with(b"package_arguments_invalid:"));
        assert!(out.stdout.is_empty());
    }
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), before);
}
