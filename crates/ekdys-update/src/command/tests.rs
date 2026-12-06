use super::*;
#[path = "../../../../tests/support/peer_pki.rs"]
mod pki;
use crate::release::tests::signed;
use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use std::{fs, io::Read, net::TcpListener, os::unix::fs::PermissionsExt, thread};

#[test]
fn github_tag_version_must_match_the_authenticated_record() {
    let (raw, signature, key) = signed(1);
    let mut reader = |name: &str, _: usize| match name {
        "release.json" => Ok(raw.clone()),
        "release.sig" => Ok(signature.as_bytes().to_vec()),
        _ => Err("unexpected asset"),
    };
    assert_eq!(
        load(&mut reader, &key, Some([0, 2, 0])).err(),
        Some("update_release_version_mismatch")
    );
    assert!(load(&mut reader, &key, Some([0, 1, 1])).is_ok());
}

#[test]
fn verified_https_release_rejects_wrong_signing_key_then_installs_and_recovers_legal_check() {
    let pki = pki::Pki::new();
    let root = pki.record_path("native-update");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let roots = pki.record_path("roots");
    fs::write(&roots, &pki.root).unwrap();
    let crls = pki.record_path("crls");
    fs::write(&crls, &pki.crls).unwrap();
    let (raw, signature, key) = signed(1);
    let hash = ekdys_core::encoding::encode_hex(
        ring::digest::digest(&ring::digest::SHA256, &raw).as_ref(),
    );
    let mut config =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from_pem_slice(pki.chain(0)).unwrap()],
                PrivateKeyDer::from_pem_slice(&pki.key(0)).unwrap(),
            )
            .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    // Wrong key check=2 requests; apply=6; legal current check=2. Every join is observed.
    let owner = thread::spawn(move || {
        for _ in 0..10 {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut stream =
                StreamOwned::new(ServerConnection::new(config.clone()).unwrap(), socket);
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
                assert!(request.len() < 8192);
            }
            let request = String::from_utf8(request).unwrap();
            let path = request.split_whitespace().nth(1).unwrap();
            let bytes = match path {
                "/native/release.json" => raw.as_slice(),
                "/native/release.sig" => signature.as_bytes(),
                _ => {
                    assert!(crate::NAMES.iter().any(|n| path == format!("/native/{n}")));
                    b"test"
                }
            };
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )
            .unwrap();
            stream.write_all(bytes).unwrap();
            stream.flush().unwrap();
            stream.conn.send_close_notify();
            let _ = stream.flush();
        }
    });
    let arguments = |operation: &str, selected_key: &str| -> Vec<OsString> {
        vec![
            operation.into(),
            root.as_os_str().into(),
            selected_key.into(),
            "peer.ekdys.test".into(),
            "127.0.0.1".into(),
            port.to_string().into(),
            roots.as_os_str().into(),
            crls.as_os_str().into(),
            "/native".into(),
        ]
    };
    assert_eq!(
        run(&arguments("check", &"01".repeat(32)), Vec::new()),
        Err("update_signature_invalid")
    );
    let mut apply = arguments("apply", &key);
    apply.extend([OsString::from("none"), OsString::from(&hash)]);
    let mut result = Vec::new();
    run(&apply, &mut result).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&result).unwrap()["current"],
        hash
    );
    let mut result = Vec::new();
    run(&arguments("check", &key), &mut result).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&result).unwrap()["updateAvailable"],
        false
    );
    owner.join().unwrap();
}
