use super::{install::acquire_archive, *};
use ekdys_package::MAX_ARCHIVE_BYTES;
use std::{
    cell::Cell,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "ekdys-packages-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn fixture() -> (String, String, String) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/probe-js");
    let manifest = fs::read_to_string(path.join("plugin.json")).unwrap();
    let script = fs::read_to_string(path.join("plugin.js")).unwrap();
    let expected = ekdys_package::package_sha256(&manifest, &script).unwrap();
    (manifest, script, expected)
}

fn archive_fixture() -> (Vec<u8>, String) {
    let vector: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/package-archives.json"
    ))
    .unwrap();
    let (pairs, trailing) = vector["archiveHex"]
        .as_str()
        .unwrap()
        .as_bytes()
        .as_chunks::<2>();
    assert!(trailing.is_empty());
    let bytes = pairs
        .iter()
        .map(|v| u8::from_str_radix(std::str::from_utf8(v).unwrap(), 16).unwrap())
        .collect();
    (bytes, vector["archiveSha256"].as_str().unwrap().into())
}

#[test]
fn archive_controls_and_expectations_fail_before_io_and_preserve_existing_installs() {
    let root = Directory::new();
    let source = Github::parse("https://github.com/ekdys/plugin", &"b".repeat(40), "dist").unwrap();
    let (bytes, archive) = archive_fixture();
    let (_, _, package) = fixture();
    let expired = Control::until(Instant::now(), &|| false);
    let cancelled = Control::new(&|| true);
    for (archive, package, control, error) in [
        (
            "bad",
            package.as_str(),
            &cancelled,
            "package_archive_reference_invalid",
        ),
        (
            archive.as_str(),
            "bad",
            &cancelled,
            "package_reference_invalid",
        ),
        (
            archive.as_str(),
            package.as_str(),
            &expired,
            "package_deadline_exceeded",
        ),
        (
            archive.as_str(),
            package.as_str(),
            &cancelled,
            "package_cancelled",
        ),
    ] {
        let target = root.0.join("rejected");
        assert_eq!(
            acquire_archive(
                &source,
                &target,
                ArchiveDigests { archive, package },
                control,
                |_, _| panic!("invalid request reached network")
            ),
            Err(error)
        );
        assert!(!target.exists());
    }
    // The public production entry never accepts the loopback used by the TLS
    // fixture below; tests use the original private transport seam instead.
    let expected = || ArchiveDigests {
        archive: &archive,
        package: &package,
    };
    assert_eq!(
        install_github_archive(
            &source,
            Ipv4Addr::LOCALHOST,
            &root.0.join("missing-roots"),
            &root.0.join("private-address"),
            expected(),
            &Control::new(&|| false)
        ),
        Err("package_address_rejected")
    );
    for (archive, package, error) in [
        ("bad", package.as_str(), "package_archive_reference_invalid"),
        (archive.as_str(), "bad", "package_reference_invalid"),
    ] {
        assert_eq!(
            install_github_archive(
                &source,
                "1.1.1.1".parse().unwrap(),
                &root.0.join("missing-roots"),
                &root.0.join("invalid"),
                ArchiveDigests { archive, package },
                &Control::new(&|| false)
            ),
            Err(error)
        );
    }
    let target = root.0.join("installed");
    let control = Control::new(&|| false);
    let install = |target: &Path| {
        acquire_archive(&source, target, expected(), &control, |_, _| {
            Ok(bytes.clone())
        })
    };
    install(&target).unwrap();
    let before = fs::read(target.join("source.json")).unwrap();
    assert_eq!(install(&target), Err("package_destination_exists"));
    assert_eq!(fs::read(target.join("source.json")).unwrap(), before);
    let stopped = Cell::new(false);
    let stop = || stopped.get();
    assert_eq!(
        acquire_archive(
            &source,
            &root.0.join("cancelled-after-download"),
            expected(),
            &Control::new(&stop),
            |_, _| {
                stopped.set(true);
                Ok(bytes.clone())
            }
        ),
        Err("package_cancelled")
    );
    assert!(!root.0.join("cancelled-after-download").exists());
    let receipt: serde_json::Value = serde_json::from_slice(&before).unwrap();
    assert_eq!(receipt["origin"]["kind"], "github_archive");
    assert_eq!(receipt["origin"]["coordinate"]["sha256"], archive);
    assert_eq!(
        receipt["origin"]["coordinate"]["source"]["commit"],
        "b".repeat(40)
    );
    install(&root.0.join("recovered")).unwrap();
    Package::read(&root.0.join("recovered"))
        .unwrap()
        .require_sha256(&package)
        .unwrap();
}

#[test]
fn acquisition_and_publication_preserve_installs_reject_changes_and_recover() {
    let root = Directory::new();
    let (manifest, script, expected) = fixture();
    let source = Github::parse(
        "https://github.com/ekdys/plugins",
        &"1".repeat(40),
        "dist/probe",
    )
    .unwrap();
    let control = Control::new(&|| false);
    let acquire = |manifest: &str, script: &str| {
        super::acquire(&source, Some(&expected), &control, |path, _| {
            Ok(if path.ends_with("plugin.json") {
                manifest.as_bytes().to_vec()
            } else {
                script.as_bytes().to_vec()
            })
        })
    };
    let package = acquire(&manifest, &script).unwrap();
    let first = root.0.join("first");
    package
        .publish_new(&first, &Origin::Github(source.clone()), &expected, &|| {
            Ok(())
        })
        .unwrap();
    assert_eq!(
        fs::read_to_string(first.join("plugin.json")).unwrap(),
        manifest
    );
    assert_eq!(Package::read(&first).unwrap().source(), script);
    assert!(
        fs::read_to_string(first.join("source.json"))
            .unwrap()
            .contains(&"1".repeat(40))
    );
    assert_eq!(
        package.publish_new(&first, &Origin::Local, &expected, &|| Ok(())),
        Err("package_destination_exists")
    );
    assert_eq!(
        acquire(&manifest, "globalThis.handle = () => null;").err(),
        Some("package_reference_mismatch")
    );
    assert_eq!(
        super::acquire(&source, Some(&"0".repeat(64)), &control, |path, _| Ok(
            if path.ends_with("plugin.json") {
                manifest.as_bytes().to_vec()
            } else {
                script.as_bytes().to_vec()
            }
        ))
        .err(),
        Some("package_reference_mismatch")
    );
    assert_eq!(
        package.publish_new(
            &root.0.join("wrong"),
            &Origin::Local,
            &"0".repeat(64),
            &|| Ok(())
        ),
        Err("package_reference_mismatch")
    );
    assert!(!root.0.join("wrong").exists());
    // Cancellation at every precommit boundary must reclaim only this candidate.
    for stop in 0..7 {
        let calls = Cell::new(0);
        let target = root.0.join(format!("cancel{stop}"));
        let result = package.publish_new(&target, &Origin::Local, &expected, &|| {
            let count = calls.get();
            calls.set(count + 1);
            if count == stop {
                Err("package_cancelled")
            } else {
                Ok(())
            }
        });
        assert_eq!(result, Err("package_cancelled"), "boundary {stop}");
        assert!(!target.exists(), "boundary {stop}");
    }
    let linked = root.0.join("linked");
    symlink(&first, &linked).unwrap();
    assert_eq!(
        package.publish_new(&linked, &Origin::Local, &expected, &|| Ok(())),
        Err("package_destination_exists")
    );
    let recovered = root.0.join("recovered");
    install_local(&first, &recovered, &expected, &control).unwrap();
    fs::remove_dir_all(&first).unwrap();
    Package::read(&recovered)
        .unwrap()
        .require_sha256(&expected)
        .unwrap();
    assert!(!recovered.join("plugin.pending").exists());
}

#[test]
fn declared_entry_is_fetched_and_failed_publication_keeps_an_unowned_receipt() {
    let root = Directory::new();
    let (manifest, _, _) = fixture();
    let manifest = manifest.replace("plugin.js", "plugin.lua");
    let source = Github::parse("https://github.com/ekdys/plugins", &"a".repeat(40), "").unwrap();
    let package = super::acquire(
        &source,
        None,
        &Control::new(&|| false),
        |path, _| match path.rsplit('/').next().unwrap() {
            "plugin.json" => Ok(manifest.as_bytes().to_vec()),
            "plugin.lua" => Ok(b"-- package fixture".to_vec()),
            _ => panic!("requested a file outside the declared package"),
        },
    )
    .unwrap();
    let target = root.0.join("candidate");
    let receipt = target.join("source.json");
    let expected = ekdys_core::encoding::encode_hex(package.sha256());
    let result = package.publish_new(&target, &Origin::Local, &expected, &|| {
        if target.join("plugin.lua").exists() && !receipt.exists() {
            fs::write(&receipt, b"other owner").unwrap();
        }
        Ok(())
    });
    assert_eq!(result, Err("package_publication_cleanup_failed"));
    assert_eq!(fs::read(&receipt).unwrap(), b"other owner");
    assert!(!target.join("plugin.lua").exists());
    assert!(!target.join("plugin.json").exists());

    let target = root.0.join("replaced");
    let script = target.join("plugin.lua");
    let result = package.publish_new(&target, &Origin::Local, &expected, &|| {
        if script.exists() {
            fs::rename(&script, root.0.join("moved")).unwrap();
            fs::write(&script, b"replacement").unwrap();
            return Err("package_cancelled");
        }
        Ok(())
    });
    assert_eq!(result, Err("package_publication_cleanup_failed"));
    assert_eq!(fs::read(&script).unwrap(), b"replacement");
    assert!(!target.join("plugin.json").exists());
}

#[test]
fn bad_manifests_budgets_and_private_targets_fail_before_publication() {
    let root = Directory::new();
    let (manifest, script, expected) = fixture();
    let source = Github::parse("https://github.com/ekdys/plugins", &"a".repeat(40), "").unwrap();
    let calls = Cell::new(0);
    let control = Control::new(&|| false);
    assert_eq!(
        super::acquire(&source, Some(&expected), &control, |_, _| {
            calls.set(calls.get() + 1);
            Ok(b"{}".to_vec())
        })
        .err(),
        Some("invalid_manifest")
    );
    assert_eq!(calls.get(), 1);
    for (bytes, max, error) in [
        (
            b"HTTP/1.1 302 Found\r\nContent-Length: 0\r\n\r\n".as_slice(),
            32,
            "package_http_rejected",
        ),
        (
            b"HTTP/1.1 200 OK\r\nContent-Length: 33\r\n\r\n".as_slice(),
            32,
            "package_download_too_large",
        ),
        (
            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nContent-Length: 0\r\n\r\n".as_slice(),
            32,
            "package_http_invalid",
        ),
        (
            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nContent-Encoding: gzip\r\n\r\n".as_slice(),
            32,
            "package_encoding_rejected",
        ),
        (
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n".as_slice(),
            32,
            "package_encoding_rejected",
        ),
        (
            b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\nxx".as_slice(),
            32,
            "package_http_invalid",
        ),
        (
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nx".as_slice(),
            32,
            "package_http_invalid",
        ),
    ] {
        assert_eq!(
            https::response_for_test(bytes, max, &control).err(),
            Some(error)
        );
    }
    assert_eq!(
        https::response_for_test(
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok",
            2,
            &control
        )
        .unwrap(),
        b"ok"
    );
    let package = Package::from_parts(&manifest, script).unwrap();
    fs::set_permissions(&root.0, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        package.publish_new(&root.0.join("bad"), &Origin::Local, &expected, &|| Ok(())),
        Err("package_destination_private_required")
    );
    fs::set_permissions(&root.0, fs::Permissions::from_mode(0o700)).unwrap();
    let expired = Control::until(Instant::now(), &|| false);
    assert_eq!(expired.check(), Err("package_deadline_exceeded"));
    assert_eq!(Control::new(&|| true).check(), Err("package_cancelled"));
    package
        .publish_new(&root.0.join("good"), &Origin::Local, &expected, &|| Ok(()))
        .unwrap();
}

#[test]
fn verified_tls_downloads_real_bytes_and_rejects_wrong_names_roots_and_redirects() {
    use rustls::{
        RootCertStore, ServerConfig, ServerConnection, StreamOwned,
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    };
    use std::{
        io::{Read, Write},
        net::{Ipv4Addr, TcpListener},
        process::Command,
        sync::Arc,
        thread,
    };
    let root = Directory::new();
    // Synthetic key stays in subprocess memory/anonymous stdout and this test;
    // only its public certificate is written as a trust fixture.
    let generated = Command::new("openssl")
        .args([
            "req",
            "-config",
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tests/fixtures/tls/openssl.cnf"
            ),
            "-x509",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:prime256v1",
            "-pkeyopt",
            "ec_param_enc:named_curve",
            "-nodes",
            "-subj",
            "/CN=localhost",
            "-addext",
            "subjectAltName=DNS:localhost",
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-addext",
            "keyUsage=critical,digitalSignature",
            "-addext",
            "extendedKeyUsage=serverAuth",
            "-days",
            "1",
            "-keyout",
            "/dev/stdout",
            "-out",
            "/dev/stdout",
        ])
        .output()
        .unwrap();
    assert!(generated.status.success());
    let mut material = generated.stdout;
    let certificates = CertificateDer::pem_slice_iter(&material)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let key = PrivateKeyDer::from_pem_slice(&material).unwrap();
    let certificate_file = root.0.join("roots.pem");
    let certificate_start = material
        .windows(27)
        .position(|v| v == b"-----BEGIN CERTIFICATE-----")
        .unwrap();
    fs::write(&certificate_file, &material[certificate_start..]).unwrap();
    material.fill(0);
    let server = Arc::new(
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(certificates, key)
            .unwrap(),
    );
    let client = https::configuration(&certificate_file).unwrap();
    let empty = Arc::new(
        rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(RootCertStore::empty())
        .with_no_client_auth(),
    );
    let control = Control::new(&|| false);
    let (manifest, script, expected) = fixture();
    let source = Github::parse("https://github.com/ekdys/plugin", &"b".repeat(40), "dist").unwrap();
    let transferred = std::cell::RefCell::new(Vec::new());
    let report = |_, bytes| {
        if let Some(counts) = bytes {
            transferred.borrow_mut().push(counts);
        }
        Ok(())
    };
    let fetch = |path: &str,
                 body: &[u8],
                 host: &str,
                 config: &Arc<rustls::ClientConfig>,
                 redirect: bool,
                 max| {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let server = server.clone();
        let body = body.to_owned();
        let path = path.to_owned();
        let requested = path.clone();
        let owner = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        if Instant::now() >= deadline {
                            return false;
                        }
                        thread::sleep(Duration::from_millis(1));
                    }
                    Err(_) => return false,
                }
            };
            // Darwin inherits the listener's nonblocking state on accept.
            // This owned blocking TLS peer has explicit finite I/O timeouts.
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut stream = StreamOwned::new(ServerConnection::new(server).unwrap(), socket);
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") && request.len() < 8192 {
                match stream.read(&mut byte) {
                    Ok(1) => request.push(byte[0]),
                    _ => return false,
                }
            }
            assert!(
                String::from_utf8_lossy(&request)
                    .starts_with(&format!("GET {requested} HTTP/1.1\r\n"))
            );
            let status = if redirect { "302 Found" } else { "200 OK" };
            let mut response = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .into_bytes();
            response.extend_from_slice(&body);
            if stream.write_all(&response).is_err() {
                return false;
            }
            stream.conn.send_close_notify();
            stream.flush().is_ok()
        });
        let selected = Control {
            file: Some(Stage::Script),
            ..control
        }
        .with_progress(Some(&report));
        let result = https::get(
            host,
            Ipv4Addr::LOCALHOST,
            address.port(),
            config,
            &path,
            max,
            &selected,
        );
        let served = owner.join().unwrap();
        (result, served)
    };
    let package = super::acquire(&source, Some(&expected), &control, |path, max| {
        let (result, served) = fetch(
            path,
            if path.ends_with("plugin.json") {
                manifest.as_bytes()
            } else {
                script.as_bytes()
            },
            "localhost",
            &client,
            false,
            max,
        );
        assert!(served, "synthetic TLS server did not complete: {result:?}");
        result
    })
    .unwrap();
    package
        .publish_new(
            &root.0.join("installed"),
            &Origin::Github(source.clone()),
            &expected,
            &|| Ok(()),
        )
        .unwrap();
    assert!(
        transferred
            .borrow()
            .contains(&(manifest.len(), manifest.len()))
    );
    assert!(transferred.borrow().contains(&(script.len(), script.len())));
    let resource = vec![17_u8; 128 * 1024];
    let mut with_resources: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    with_resources["resources"] = serde_json::json!([{
        "name": "sample.bin",
        "bytes": resource.len(),
        "sha256": ekdys_core::encoding::encode_hex(ring::digest::digest(&ring::digest::SHA256, &resource).as_ref()),
    }]);
    let with_resources = with_resources.to_string();
    let asset_package = super::acquire(&source, None, &control, |path, max| {
        let body = if path.ends_with(PLUGIN_RESOURCES_FILE) {
            assert_eq!(max, resource.len());
            &resource
        } else if path.ends_with("plugin.json") {
            with_resources.as_bytes()
        } else {
            script.as_bytes()
        };
        let (result, served) = fetch(path, body, "localhost", &client, false, max);
        assert!(served);
        result
    })
    .unwrap();
    assert_eq!(asset_package.resources(), resource);
    // Full-sized manifest, script and resources plus their markers and both installation stages.
    transferred.borrow_mut().clear();
    for (path, size) in [
        ("/plugin.json", MAX_MANIFEST_BYTES),
        ("/plugin.js", MAX_SOURCE_BYTES),
        ("/resources.bin", ekdys_core::MAX_PLUGIN_RESOURCES_BYTES),
    ] {
        let body = vec![b' '; size];
        let (result, served) = fetch(path, &body, "localhost", &client, false, size);
        assert!(served);
        assert_eq!(result.unwrap().len(), size);
        assert_eq!(transferred.borrow().last(), Some(&(size, size)));
    }
    assert!(transferred.borrow().len() + 5 <= 32);
    let (archive_bytes, archive_hash) = archive_fixture();
    for (label, hash, package_hash, error) in [
        ("archive", archive_hash.as_str(), expected.as_str(), None),
        (
            "bad-archive-hash",
            "0".repeat(64).as_str(),
            expected.as_str(),
            Some("package_archive_reference_mismatch"),
        ),
        (
            "bad-package-hash",
            archive_hash.as_str(),
            "0".repeat(64).as_str(),
            Some("package_reference_mismatch"),
        ),
    ] {
        let target = root.0.join(label);
        let result = acquire_archive(
            &source,
            &target,
            ArchiveDigests {
                archive: hash,
                package: package_hash,
            },
            &control,
            |path, max| {
                assert_eq!(path, source.archive_path());
                assert_eq!(max, MAX_ARCHIVE_BYTES);
                let (result, served) =
                    fetch(path, &archive_bytes, "localhost", &client, false, max);
                assert!(served);
                result
            },
        );
        assert_eq!(result.err(), error);
        if error.is_some() {
            assert!(!target.exists());
        } else {
            Package::read(&target)
                .unwrap()
                .require_sha256(&expected)
                .unwrap();
        }
    }
    for (host, config, redirect, error) in [
        ("wrong.invalid", &client, false, "package_tls_failed"),
        ("localhost", &empty, false, "package_tls_failed"),
        ("localhost", &client, true, "package_http_rejected"),
    ] {
        let target = root.0.join("tls-rejected-archive");
        let result = acquire_archive(
            &source,
            &target,
            ArchiveDigests {
                archive: &archive_hash,
                package: &expected,
            },
            &control,
            |path, max| fetch(path, &archive_bytes, host, config, redirect, max).0,
        );
        assert_eq!(result, Err(error));
        assert!(!target.exists());
    }
    assert_eq!(
        fetch("/recover", b"ok", "localhost", &client, false, 2)
            .0
            .unwrap(),
        b"ok"
    );
}

#[test]
fn declared_branches_and_default_heads_resolve_to_one_pinned_package() {
    let root = "https://github.com/owner/tree";
    let branch = format!("{root}/tree/build/dist/client");
    let commit = "a1".repeat(20);
    for (url, endpoint, directory, response) in [
        (
            root,
            "/repos/owner/tree/commits?per_page=1",
            "",
            serde_json::json!([{"sha":commit}]),
        ),
        (
            branch.as_str(),
            "/repos/owner/tree/branches/build",
            "dist/client",
            serde_json::json!({"name":"build","commit":{"sha":commit}}),
        ),
    ] {
        let coordinate = github_head(&GithubSource::from_url(url).unwrap(), |path| {
            assert_eq!(path, endpoint);
            Ok(response.to_string().into_bytes())
        })
        .unwrap();
        assert_eq!(coordinate, Github::parse(root, &commit, directory).unwrap());
    }
    let mut nested = GithubSource::from_url(root).unwrap();
    nested.branch = Some("release/stable".into());
    github_head(&nested, |path| {
        assert_eq!(path, "/repos/owner/tree/branches/release%2Fstable");
        Ok(serde_json::to_vec(
            &serde_json::json!({"name":"release/stable","commit":{"sha":commit}}),
        )
        .unwrap())
    })
    .unwrap();
    assert_eq!(
        github_head(&GithubSource::from_url(&branch).unwrap(), |_| {
            Ok(
                serde_json::to_vec(&serde_json::json!({"name":"other","commit":{"sha":commit}}))
                    .unwrap(),
            )
        }),
        Err("package_http_invalid")
    );
}
