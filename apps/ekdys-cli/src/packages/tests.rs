use super::*;
use ekdys_core::MAX_MANIFEST_BYTES;
use ekdys_package::{MAX_EXACT_BYTES, MAX_SOURCE_BYTES, source::Origin};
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

#[test]
fn updates_bind_the_name_target_and_release_source_independently_of_the_author() {
    let (manifest, _, _) = fixture();
    let mut candidate = ekdys_core::Manifest::parse(&manifest).unwrap();
    let source = "https://github.com/example/plugins#release=probe";
    candidate.repository = Some(source.into());
    candidate.author = Some("Example Team".into());
    let validate =
        |name, target, repository| validate_candidate(name, target, Some(repository), &candidate);
    assert_eq!(validate(&candidate.name, "server", source), Ok(()));
    assert_eq!(
        validate("dev.example.other", "server", source),
        Err("plugin_update_identity")
    );
    assert_eq!(
        validate(&candidate.name, "client", source),
        Err("plugin_update_identity")
    );
    assert_eq!(
        validate(
            &candidate.name,
            "server",
            "https://github.com/example/plugins#release=other"
        ),
        Err("plugin_update_source_changed")
    );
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
    let (bytes, archive) = archive_fixture();
    let (_, _, package) = fixture();
    let path = root.0.join("release.tar.gz");
    fs::write(&path, &bytes).unwrap();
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
            install_archive(&path, &target, archive, package, control),
            Err(error)
        );
        assert!(!target.exists());
    }
    let target = root.0.join("installed");
    let control = Control::new(&|| false);
    let install = |target: &Path| install_archive(&path, target, &archive, &package, &control);
    install(&target).unwrap();
    let before = fs::read(target.join("source.json")).unwrap();
    assert_eq!(install(&target), Err("package_destination_exists"));
    assert_eq!(fs::read(target.join("source.json")).unwrap(), before);
    let receipt: serde_json::Value = serde_json::from_slice(&before).unwrap();
    assert_eq!(receipt["origin"]["kind"], "archive");
    assert_eq!(receipt["origin"]["coordinate"]["sha256"], archive);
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
    let control = Control::new(&|| false);
    let package = Package::from_parts(&manifest, script.clone()).unwrap();
    let origin = Origin::GithubRelease {
        repository: "ekdys/plugins".into(),
        tag: "plugin-fixture-v0.1.0".into(),
        sha256: "1".repeat(64),
    };
    let first = root.0.join("first");
    package
        .publish_new(&first, &origin, &expected, &|| Ok(()))
        .unwrap();
    assert_eq!(
        fs::read_to_string(first.join("plugin.json")).unwrap(),
        manifest
    );
    assert_eq!(Package::read(&first).unwrap().source(), script);
    assert!(
        fs::read_to_string(first.join("source.json"))
            .unwrap()
            .contains("plugin-fixture-v0.1.0")
    );
    assert_eq!(
        package.publish_new(&first, &Origin::Local, &expected, &|| Ok(())),
        Err("package_destination_exists")
    );
    assert_eq!(
        Package::from_parts(&manifest, "globalThis.handle = () => null;".into())
            .unwrap()
            .require_sha256(&expected),
        Err("package_reference_mismatch")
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
fn failed_publication_keeps_an_unowned_receipt_for_a_declared_entry() {
    let root = Directory::new();
    let (manifest, _, _) = fixture();
    let manifest = manifest.replace("plugin.js", "plugin.lua");
    let package = Package::from_parts(&manifest, "-- package fixture".into()).unwrap();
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
    let control = Control::new(&|| false);
    assert_eq!(
        Package::from_parts("{}", script.clone()).err(),
        Some("invalid_manifest")
    );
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
fn download_progress_tracks_elapsed_time_and_aggregate_bytes_across_parts() {
    use crate::https::Control as _;
    let samples = std::cell::RefCell::new(Vec::new());
    let report = |_, counts| {
        samples.borrow_mut().push(counts);
        Ok(())
    };
    let control = Control::new(&|| false).with_progress(Some(&report));
    let progress = control.progress.as_ref().unwrap();
    let start = Instant::now();
    progress.send(Stage::Resources, None, start).unwrap();
    progress
        .send(Stage::Resources, Some((1, 100)), start)
        .unwrap();
    // No dependence on transport fragment count or wall-clock timing.
    for received in 2..=50 {
        progress
            .send(
                Stage::Resources,
                Some((received, 100)),
                start + ACQUISITION_TIMEOUT / 100 * received as u32,
            )
            .unwrap();
    }
    let last_pack = control.download(Stage::Resources, 50, Some(100));
    last_pack.body_progress(50, Some(50)).unwrap();
    control.stage(Stage::Verifying).unwrap();
    control.stage(Stage::Verifying).unwrap();
    let samples = samples.borrow();
    assert_eq!(samples.len(), 52);
    assert_eq!(samples[0], None);
    assert_eq!(samples[1], Some((2, 100)));
    assert_eq!(samples[49], Some((50, 100)));
    assert_eq!(samples[50], Some((100, 100)));
    assert_eq!(samples[51], None);
}

#[test]
fn chunked_download_reports_the_verified_asset_size_and_propagates_refusal() {
    use crate::https::Control as _;
    let report = |_, counts| {
        assert_eq!(counts, Some((123, 123)));
        Err("test_closed")
    };
    let control = Control::new(&|| false)
        .with_progress(Some(&report))
        .download(Stage::Archive, 0, Some(123));
    assert_eq!(control.body_progress(123, None), Err("test_closed"));
}

#[test]
fn file_reads_renew_the_idle_deadline_independently_of_gui_samples() {
    let activity = Cell::new(0);
    let on_activity = || {
        activity.set(activity.get() + 1);
        Ok(())
    };
    let samples = Cell::new(0);
    let report = |_, counts| {
        if let Some((received, total)) = counts {
            assert_eq!(total, 4096);
            samples.set(received);
        }
        Ok(())
    };
    let control = Control::until(Instant::now() + ACQUISITION_TIMEOUT / 2, &|| false)
        .with_activity(&on_activity)
        .with_progress(Some(&report));
    let wire = [
        b"HTTP/1.1 200 OK\r\nContent-Length: 4096\r\n\r\n".as_slice(),
        &[b'x'; 4096],
    ]
    .concat();
    let initial = control.deadline.get();
    https::response_for_test(&wire, 4096, &control).unwrap();
    assert_eq!(control.deadline.get(), initial);
    assert_eq!((activity.get(), samples.get()), (0, 0));

    let file = control.download(Stage::Source, 0, None);
    file.stage(Stage::Source).unwrap();
    https::response_for_test(&wire, 4096, &file).unwrap();
    assert!(control.deadline.get() > initial);
    assert!(activity.get() > 1);
    assert_eq!(samples.get(), 4096);

    let stopped = file
        .with_progress(None)
        .with_activity(&|| Err("test_closed"));
    assert_eq!(
        https::response_for_test(&wire, 4096, &stopped).err(),
        Some("test_closed")
    );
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
    let client = crate::https::configuration(&fs::read(certificate_file).unwrap(), None).unwrap();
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
    let (_, _, expected) = fixture();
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
        let selected = control
            .download(Stage::Archive, 0, None)
            .with_progress(Some(&report));
        let result = https::direct(
            crate::https::Request {
                host,
                authority: host,
                address: Ipv4Addr::LOCALHOST,
                port: address.port(),
                path: &path,
                max,
                expected: None,
            },
            config,
            &selected,
            None,
        );
        let served = owner.join().unwrap();
        (result, served)
    };
    transferred.borrow_mut().clear();
    for (path, size) in [
        ("/plugin.json", MAX_MANIFEST_BYTES),
        ("/plugin.js", MAX_SOURCE_BYTES),
        ("/resources-0.bin", 12 * 1024 * 1024 + 17),
    ] {
        let body = vec![b' '; size];
        let (result, served) = fetch(path, &body, "localhost", &client, false, size);
        assert!(served);
        let expected = ekdys_core::encoding::encode_hex(
            ring::digest::digest(&ring::digest::SHA256, &body).as_ref(),
        );
        assert_eq!(result.unwrap().verified(&expected).unwrap().len(), size);
        assert_eq!(transferred.borrow().last(), Some(&(size, size)));
    }
    for pair in transferred.borrow().windows(2) {
        let [(previous, total), (received, next_total)] = pair else {
            unreachable!()
        };
        assert!(total != next_total || received > previous);
    }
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
        let (result, served) = fetch(
            "/releases/assets/7",
            &archive_bytes,
            "localhost",
            &client,
            false,
            MAX_EXACT_BYTES,
        );
        assert!(served);
        let result = result.and_then(|bytes| {
            let (package, _) =
                Package::load_archive_payload(bytes, Some(hash), &|| control.check())?;
            package.publish_new(
                &target,
                &Origin::Archive {
                    sha256: hash.into(),
                },
                package_hash,
                &|| control.check(),
            )
        });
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
        let result = fetch(
            "/releases/assets/7",
            &archive_bytes,
            host,
            config,
            redirect,
            MAX_EXACT_BYTES,
        )
        .0;
        assert_eq!(result.err(), Some(error));
    }
    let expected = ekdys_core::encoding::encode_hex(
        ring::digest::digest(&ring::digest::SHA256, b"ok").as_ref(),
    );
    let result = fetch("/recover", b"ok", "localhost", &client, false, 2)
        .0
        .unwrap();
    assert_eq!(result.verified(&expected).unwrap().len(), 2);
}
