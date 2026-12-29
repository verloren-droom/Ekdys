//! Verify and install a synthetic publisher release with the built or installed CLI.
use ekdys_core::encoding::encode_hex;
use ring::{
    digest::{SHA256, digest},
    signature::{Ed25519KeyPair, KeyPair},
};
use serde_json::{Value, json};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, symlink as link_file};
#[cfg(windows)]
use std::os::windows::fs::symlink_file as link_file;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn signed_record(record: &Value, pair: &Ed25519KeyPair) -> (String, String, String) {
    let raw = record.to_string();
    let mut message = b"Ekdys plugin release\0\x01".to_vec();
    message.extend_from_slice(&(raw.len() as u64).to_be_bytes());
    message.extend_from_slice(raw.as_bytes());
    let signature = encode_hex(pair.sign(&message).as_ref());
    let expected = encode_hex(digest(&SHA256, raw.as_bytes()).as_ref());
    (raw, signature, expected)
}

fn verify(
    artifact: &Path,
    archive: bool,
    record: &Path,
    signature: &str,
    public_key: &str,
    expected: &str,
    sequence: &str,
) -> Output {
    cli()
        .arg("verify")
        .arg(artifact)
        .args(archive.then_some("--archive"))
        .arg("--release")
        .arg(record)
        .args([signature, public_key, expected, sequence])
        .output()
        .unwrap()
}

fn cli() -> Command {
    let cli = std::env::var_os("EKDYS_TEST_INSTALLED_CLI").map_or_else(
        || PathBuf::from(env!("CARGO_BIN_EXE_ekdys-cli")),
        PathBuf::from,
    );
    let mut command = Command::new(cli);
    command.arg("package").stdin(Stdio::null());
    command
}

fn expect_result(output: Output, diagnostic: Option<&str>) {
    if let Some(code) = diagnostic {
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert_eq!(String::from_utf8_lossy(&output.stderr).trim_end(), code);
    } else {
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty());
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim_end(),
            "package_verified"
        );
    }
}

#[test]
fn selected_release_checks_directory_and_archive_then_recovers_after_rejections() {
    let root = std::env::temp_dir().join(format!("Ekdys 插件发行 {}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let root = Scratch(root);
    let directory = root.0.join("插件内容");
    fs::create_dir(&directory).unwrap();
    // The archived fixture records LF bytes regardless of checkout settings.
    let manifest =
        include_str!("../../../tests/fixtures/plugins/probe-js/plugin.json").replace("\r\n", "\n");
    let program =
        include_str!("../../../tests/fixtures/plugins/probe-js/plugin.js").replace("\r\n", "\n");
    fs::write(directory.join("plugin.json"), &manifest).unwrap();
    fs::write(directory.join("plugin.js"), &program).unwrap();
    let expected_package = ekdys_package::package_sha256(&manifest, &program).unwrap();
    let vector: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/package-archives.json"
    ))
    .unwrap();
    let archive_bytes: Vec<_> = vector["archiveHex"]
        .as_str()
        .unwrap()
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    let archive = root.0.join("插件归档.tar.gz");
    fs::write(&archive, &archive_bytes).unwrap();
    let record_path = root.0.join("发布记录.json");
    let pair = Ed25519KeyPair::from_seed_unchecked(&[19; 32]).unwrap();
    let public = encode_hex(pair.public_key().as_ref());
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let active = json!({
        "version": 1, "sequence": 7, "issuedAt": now - 1, "expiresAt": now + 600,
        "pluginId": "dev.ekdys.probe-js", "packageVersion": "0.1.1", "target": "portable-js",
        "disposition": {
            "status": "active", "archiveSha256": vector["archiveSha256"],
            "packageSha256": expected_package,
        }
    });
    let (raw, signature, selected) = signed_record(&active, &pair);
    fs::write(&record_path, &raw).unwrap();
    let check = |path: &Path, is_archive, sig, hash, sequence| {
        verify(path, is_archive, &record_path, sig, &public, hash, sequence)
    };
    expect_result(check(&directory, false, &signature, &selected, "7"), None);
    expect_result(check(&archive, true, &signature, &selected, "7"), None);
    let wrong_signature = "0".repeat(128);
    expect_result(
        check(&directory, false, &wrong_signature, &selected, "7"),
        Some("package_release_signature_invalid"),
    );
    expect_result(
        check(&archive, true, &signature, &selected, "8"),
        Some("package_release_sequence_mismatch"),
    );
    fs::write(&record_path, format!("{raw}\n")).unwrap();
    expect_result(
        check(&archive, true, &signature, &selected, "7"),
        Some("package_release_reference_mismatch"),
    );

    let mut revoked = active.clone();
    revoked["disposition"] = json!({"status":"revoked"});
    let (revoked, revoked_sig, revoked_hash) = signed_record(&revoked, &pair);
    fs::write(&record_path, revoked).unwrap();
    expect_result(
        check(&archive, true, &revoked_sig, &revoked_hash, "7"),
        Some("package_release_revoked"),
    );
    fs::write(&record_path, " ".repeat(4097)).unwrap();
    expect_result(
        check(&directory, false, &signature, &selected, "7"),
        Some("package_release_invalid"),
    );
    fs::write(&record_path, &raw).unwrap();

    let link = root.0.join("链接.json");
    link_file(&record_path, &link).unwrap();
    expect_result(
        verify(&archive, true, &link, &signature, &public, &selected, "7"),
        Some("package_release_invalid"),
    );
    fs::remove_file(link).unwrap();
    fs::write(&archive, b"wrong archive").unwrap();
    expect_result(
        check(&archive, true, &signature, &selected, "7"),
        Some("package_archive_reference_mismatch"),
    );
    fs::write(&archive, &archive_bytes).unwrap();
    fs::write(directory.join("plugin.js"), format!("{program}\n")).unwrap();
    expect_result(
        check(&directory, false, &signature, &selected, "7"),
        Some("package_release_artifact_mismatch"),
    );
    fs::write(directory.join("plugin.js"), program).unwrap();
    expect_result(check(&archive, true, &signature, &selected, "7"), None);
    expect_result(check(&directory, false, &signature, &selected, "7"), None);

    let library = root.0.join("已验发布");
    #[cfg(unix)]
    fs::DirBuilder::new().mode(0o700).create(&library).unwrap();
    #[cfg(windows)]
    ekdys_private::files::PrivateSecurity::current_user()
        .unwrap()
        .create_directory(&library)
        .unwrap();
    let installed = library.join("插件");
    let candidate = ekdys_package::Package::read(&directory).unwrap();
    assert_eq!(
        candidate.publish_new(
            &installed,
            &ekdys_package::source::Origin::Local,
            &expected_package,
            &|| {
                if installed.join("plugin.pending").exists() {
                    Err("package_cancelled")
                } else {
                    Ok(())
                }
            },
        ),
        Err("package_cancelled")
    );
    assert!(
        !installed.exists(),
        "cancelled publication left a candidate"
    );
    let install = |sequence: &str| {
        cli()
            .args(["install", "local"])
            .arg(&archive)
            .arg(&installed)
            .arg("--release")
            .arg(&record_path)
            .args([&signature, &public, &selected, sequence])
            .output()
            .unwrap()
    };
    expect_result(install("8"), Some("package_release_sequence_mismatch"));
    assert!(!installed.exists());
    let published = install("7");
    assert!(published.status.success(), "{published:?}");
    assert_eq!(
        String::from_utf8_lossy(&published.stdout).trim_end(),
        "package_published"
    );
    assert!(published.stderr.is_empty());
    expect_result(check(&installed, false, &signature, &selected, "7"), None);
    expect_result(install("7"), Some("package_destination_exists"));
    let (package, origin) =
        ekdys_package::Package::read_for_update(&installed, None, &|| Ok(())).unwrap();
    assert_eq!(encode_hex(package.sha256()), expected_package);
    assert!(matches!(
        origin,
        ekdys_package::source::Origin::SignedArchive { .. }
    ));
    let (_, byte_len) =
        ekdys_package::Package::read_installed_metadata(&installed, &expected_package).unwrap();
    assert_eq!(byte_len, manifest.len() + package.source().len());
    assert!(
        ekdys_package::Package::read_installed_logo(&installed, &expected_package)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        ekdys_package::Package::read_installed(&installed, &expected_package)
            .unwrap()
            .sha256(),
        package.sha256()
    );
    #[cfg(windows)]
    {
        let receipt = installed.join("source.json");
        let read_receipt = || ekdys_private::files::read(&receipt, 4096, true);
        let original_receipt = read_receipt().unwrap();
        let other_name = library.join("收据硬链接");
        fs::hard_link(&receipt, &other_name).unwrap();
        assert_eq!(
            read_receipt(),
            Err(ekdys_private::files::ReadError::Permissions)
        );
        fs::remove_file(other_name).unwrap();
        assert_eq!(read_receipt().unwrap(), original_receipt);

        let manifest = installed.join("plugin.json");
        let mut permissions = fs::metadata(&manifest).unwrap().permissions();
        assert!(permissions.readonly());
        #[allow(
            clippy::permissions_set_readonly_false,
            reason = "Windows file attributes leave the ACL intact"
        )]
        permissions.set_readonly(false);
        fs::set_permissions(&manifest, permissions).unwrap();
    }
    assert_eq!(fs::read_to_string(record_path).unwrap(), raw);
    assert_eq!(fs::read(archive).unwrap(), archive_bytes);
    assert!(!directory.join("source.json").exists());
}
