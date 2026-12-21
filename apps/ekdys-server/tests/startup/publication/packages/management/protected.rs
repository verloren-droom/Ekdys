//! Actual protected local commands retain their original cryptographic protocols.
use super::*;
use ekdys_server::{
    authorization::sealed::AuthorizationKey,
    bootstrap::provider::{StartupKeyPurpose, StartupKeyRequest, StartupProviderTrust},
    provider::record::{ProviderCallPolicy, ProviderRecordPlan},
};
use ring::signature::{Ed25519KeyPair, KeyPair};
use std::net::Shutdown;
#[cfg(feature = "media")]
#[path = "protected/media.rs"]
mod media;

struct Protected {
    child: ChildOwner,
    input: BufReader<UnixStream>,
    offset: usize,
    _current: Current,
    _state: crate::accounts::Directory,
}
impl Protected {
    fn spawn(binary: &str, args: &[String], path: &Path, role: &str) -> Self {
        Self::spawn_files(binary, args, &[(path.to_owned(), role)])
    }
    fn spawn_files(binary: &str, args: &[String], files: &[(PathBuf, &str)]) -> Self {
        let mut files: Vec<_> = files
            .iter()
            .map(|(path, role)| {
                let path = fs::canonicalize(path).unwrap();
                let hash = pki::hash(&fs::read(&path).unwrap());
                (path, *role, hash)
            })
            .collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let manifest = format!(
            "{{\"version\":1,\"files\":[{}]}}",
            files
                .iter()
                .map(|(path, role, hash)| format!(
                    "{{\"path\":{},\"role\":{},\"hash\":{}}}",
                    serde_json::to_string(path).unwrap(),
                    serde_json::to_string(role).unwrap(),
                    serde_json::to_string(hash).unwrap()
                ))
                .collect::<Vec<_>>()
                .join(",")
        );
        let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
        digest.update(b"Ekdys deployment control files\0\x01");
        digest.update(manifest.as_bytes());
        let hash = hex(digest.finish().as_ref());
        let (input, reader) = crate::supervision::private_channel();
        input
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut command = Command::new(binary);
        command
            .args(["--current-files", &"a".repeat(64), "1", &hash, "30"])
            .args(args)
            .stdin(Stdio::from(OwnedFd::from(reader)));
        let mut child =
            ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
        let mut input = BufReader::new(input);
        frame(input.get_mut(), manifest.as_bytes());
        let mut offset = 0;
        let offer = child
            .stdout_line_after(&mut offset, Instant::now() + Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let offer = serde_json::from_slice(&offer).unwrap();
        let state = crate::accounts::Directory::new();
        let authority = Authority::initialize(
            &state.path(),
            selection(&offer, &hash, 1),
            Zeroizing::new([54; 32]),
            &|| Ok(()),
        )
        .unwrap();
        let current = Current::serve(authority, &pki::Pki::new());
        input.get_mut().write_all(&current.material).unwrap();
        Self {
            child,
            input,
            offset,
            _current: current,
            _state: state,
        }
    }
    #[track_caller]
    fn output_line(&mut self) -> Vec<u8> {
        self.child
            .stdout_line_after(&mut self.offset, Instant::now() + Duration::from_secs(5))
            .unwrap()
            .unwrap_or_else(|| {
                panic!(
                    "server stdout closed: {}",
                    String::from_utf8_lossy(self.child.captured_stderr())
                )
            })
    }
}

#[test]
fn protected_local_administrator_recovery_updates_independent_state() {
    let directory = crate::accounts::Directory::new();
    let signer = Ed25519KeyPair::from_seed_unchecked(&[17; 32]).unwrap();
    let mut enrollment = b"Ekdys administrator recovery enrollment\0\x01".to_vec();
    enrollment.extend([0xaa; 32]);
    enrollment.extend(signer.public_key().as_ref());
    let initialized = AdministratorPlan::new(&"a".repeat(64), None)
        .unwrap()
        .initialize(
            &directory.path(),
            AccountKey::new(Zeroizing::new([13; 32])).unwrap(),
            RecoveryKey::new(&hex(signer.public_key().as_ref())).unwrap(),
            signer.sign(&enrollment).as_ref().try_into().unwrap(),
            &|| Ok(()),
        )
        .unwrap();
    let mut original = Zeroizing::new(Vec::new());
    initialized.deliver(&mut *original).unwrap();
    let original: serde_json::Value = serde_json::from_slice(&original).unwrap();
    let mut process = Protected::spawn(
        env!("CARGO_BIN_EXE_ekdys-server"),
        &[
            "--recover-admin".into(),
            directory.path().to_str().unwrap().into(),
            "a".repeat(64),
            original["recordHash"].as_str().unwrap().into(),
        ],
        &directory.path(),
        "accounts",
    );
    process.input.get_mut().write_all(&[13; 32]).unwrap();
    let proposal = line(&mut process.input);
    let message = proposal["recoveryMessage"].as_str().unwrap();
    let message: Vec<_> = message
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|v| u8::from_str_radix(std::str::from_utf8(v).unwrap(), 16).unwrap())
        .collect();
    process
        .input
        .get_mut()
        .write_all(&decode(proposal["recordHash"].as_str().unwrap()))
        .unwrap();
    process
        .input
        .get_mut()
        .write_all(signer.sign(&message).as_ref())
        .unwrap();
    process.input.get_mut().shutdown(Shutdown::Write).unwrap();
    assert_eq!(
        line(&mut process.input)["recordHash"],
        proposal["recordHash"]
    );
    assert!(
        std::str::from_utf8(&process.output_line())
            .unwrap()
            .starts_with("admin_credentials_changed ")
    );
    let receipt: serde_json::Value = serde_json::from_slice(&process.output_line()).unwrap();
    assert_eq!(receipt["state"], "current-files");
    assert_eq!(receipt["revision"], 2);
    assert_ne!(original["password"], proposal["password"]);
    let (output, timeout) = process.child.finish(Duration::from_secs(5)).unwrap();
    assert!(!timeout && output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
}

#[test]
fn protected_provider_process_delivers_only_selected_root_and_refuses_replaced_record() {
    for damaged in [false, true] {
        let directory = crate::accounts::Directory::new();
        let caller = Ed25519KeyPair::from_seed_unchecked(&[101; 32]).unwrap();
        let deployment = "13".repeat(16);
        let snapshot = "1f".repeat(32);
        let caller_public = hex(caller.public_key().as_ref());
        let receipt =
            ProviderRecordPlan::from_hex(&deployment, &snapshot, "startup", &caller_public)
                .unwrap()
                .store(
                    &directory.path(),
                    &AuthorizationKey::new(Zeroizing::new([43; 32])),
                    Zeroizing::new([59; 32]),
                    Zeroizing::new([71; 32]),
                )
                .unwrap();
        let request = StartupKeyRequest::from_hex(
            StartupKeyPurpose::Startup,
            &snapshot,
            &deployment,
            StartupProviderTrust::from_hex(&receipt.provider_public_key).unwrap(),
        )
        .unwrap();
        let policy =
            ProviderCallPolicy::from_hex(&receipt.record_hash, &deployment, &snapshot, "startup")
                .unwrap();
        let mut process = Protected::spawn(
            env!("CARGO_BIN_EXE_ekdys-key-provider"),
            &[
                "--fetch".into(),
                directory.path().to_str().unwrap().into(),
                receipt.record_hash,
                deployment,
                caller_public,
            ],
            &directory.path(),
            "provider-record",
        );
        process
            .input
            .get_mut()
            .write_all(&request.encode())
            .unwrap();
        let challenge = process.output_line();
        let challenge = std::str::from_utf8(&challenge)
            .unwrap()
            .trim()
            .strip_prefix("provider_call_challenge ")
            .unwrap();
        let challenge = ekdys_core::encoding::parse_hex::<240>(challenge).unwrap();
        let proof = policy
            .authorize(Zeroizing::new([101; 32]), &challenge)
            .unwrap();
        if damaged {
            fs::write(directory.path(), b"replaced-after-challenge").unwrap();
        }
        process.input.get_mut().write_all(&*proof).unwrap();
        process.input.get_mut().write_all(&[43; 32]).unwrap();
        process.input.get_mut().shutdown(Shutdown::Write).unwrap();
        let offset = process.offset;
        let (output, timeout) = process.child.finish(Duration::from_secs(5)).unwrap();
        assert!(!timeout);
        assert_eq!(output.status.success(), !damaged);
        if damaged {
            assert_eq!(
                output.stdout.len(),
                offset,
                "no root or success receipt after rejection"
            );
            assert!(!output.stderr.is_empty());
        } else {
            assert!(output.stderr.is_empty());
            let response = Zeroizing::new(output.stdout[offset..offset + 192].try_into().unwrap());
            let supplied = request.accept(response).unwrap();
            let protected = crate::accounts::Directory::new();
            let expected = ekdys_server::authorization::state::AuthorizationStateStore::initialize(
                &protected.path(),
                &AuthorizationKey::new(Zeroizing::new([71; 32])),
                &[11; 32],
            )
            .unwrap();
            ekdys_server::authorization::state::AuthorizationStateStore::load(
                &protected.path(),
                &expected,
                &supplied,
                &[11; 32],
            )
            .unwrap();
            let current: serde_json::Value =
                serde_json::from_slice(&output.stdout[offset + 192..]).unwrap();
            assert_eq!(current["revision"], 1);
        }
    }
}
