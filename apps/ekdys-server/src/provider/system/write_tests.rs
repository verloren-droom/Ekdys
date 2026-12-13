//! Real writer/consumer protocol and file recovery with an opaque test helper.
//!
//! The helper keeps synthetic plaintext only in parent memory and anonymous
//! channels. Its opaque files are not encryption and do not qualify TPM custody.

use super::*;
use crate::{
    authorization::sealed::AuthorizationKey,
    bootstrap::provider::{
        ProviderRefusal, StartupKeyPurpose, StartupKeyRequest, StartupProviderTrust,
    },
    encoding::encode_hex,
    provider::record::{self, ProviderCallPlan, ProviderCallPolicy, ProviderRecordPlan},
};
use ring::{
    digest::{SHA256, digest},
    rand::{SecureRandom, SystemRandom},
    signature::{Ed25519KeyPair, KeyPair},
};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const PCRS: &str = "0+7";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fault {
    None,
    Header,
    Pcr,
    Roundtrip,
    Diagnostic,
    Short,
    Overflow,
    Failure,
    Stall,
}

struct ProtocolState {
    values: BTreeMap<Vec<u8>, Zeroizing<[u8; 96]>>,
    fault: Fault,
    calls: usize,
}

struct Fixture {
    directory: PathBuf,
    helper: PathBuf,
    current: PathBuf,
    records: PathBuf,
    deployment: String,
    caller: Zeroizing<[u8; 32]>,
    signer: Zeroizing<[u8; 32]>,
    root: Zeroizing<[u8; 32]>,
    protocol: Arc<Mutex<ProtocolState>>,
    stop: Arc<AtomicBool>,
    server: Option<JoinHandle<()>>,
}

struct Record {
    path: PathBuf,
    hash: String,
    snapshot: String,
    public_key: String,
}

fn random_key() -> Zeroizing<[u8; 32]> {
    let mut key = Zeroizing::new([0; 32]);
    SystemRandom::new().fill(key.as_mut()).unwrap();
    key
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn base64(bytes: &[u8]) -> Vec<u8> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = Vec::new();
    for part in bytes.chunks(3) {
        let first = u32::from(part[0]) << 16;
        let second = part.get(1).map_or(0, |byte| u32::from(*byte) << 8);
        let third = part.get(2).map_or(0, |byte| u32::from(*byte));
        let value = first | second | third;
        encoded.push(ALPHABET[((value >> 18) & 63) as usize]);
        encoded.push(ALPHABET[((value >> 12) & 63) as usize]);
        encoded.push(if part.len() > 1 {
            ALPHABET[((value >> 6) & 63) as usize]
        } else {
            b'='
        });
        encoded.push(if part.len() > 2 {
            ALPHABET[(value & 63) as usize]
        } else {
            b'='
        });
    }
    encoded.push(b'\n');
    encoded
}

fn opaque_ciphertext(mask: u64, fault: Fault) -> Vec<u8> {
    let mut public = [0; 96];
    public[..16].copy_from_slice(&[
        0xd4, 0x06, 0x2d, 0xfb, 0x71, 0xad, 0x4c, 0x86, 0x80, 0x4b, 0x40, 0xef, 0x11, 0x80, 0xf1,
        0xfc,
    ]);
    for (offset, value) in [(16, 32_u32), (20, 1), (24, 12), (28, 16)] {
        public[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    let effective_mask = if fault == Fault::Pcr { mask ^ 1 } else { mask };
    public[48..56].copy_from_slice(&effective_mask.to_le_bytes());
    public[56..58].copy_from_slice(&0xb_u16.to_le_bytes());
    SystemRandom::new().fill(&mut public[64..]).unwrap();
    if fault == Fault::Header {
        public[44] = 1;
    }
    base64(&public)
}

fn serve_protocol(mut channel: UnixStream, state: &Mutex<ProtocolState>) {
    // macOS accepted sockets can inherit the listener's O_NONBLOCK. The
    // fixture sends complete replies; a short nonblocking write must
    // never become a successful helper EOF with a truncated payload.
    channel.set_nonblocking(false).unwrap();
    channel
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    channel
        .set_write_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let mut header = [0; 13];
    if channel.read_exact(&mut header).is_err() {
        return;
    }
    let size = u32::from_le_bytes(header[9..13].try_into().unwrap()) as usize;
    if size > 65536 {
        return;
    }
    let mut input = Zeroizing::new(vec![0; size]);
    if channel.read_exact(&mut input).is_err() {
        return;
    }
    let mask = u64::from_le_bytes(header[1..9].try_into().unwrap());
    let mut protocol = state.lock().unwrap();
    protocol.calls += 1;
    let mut response = Zeroizing::new(Vec::new());
    let mut status = 0;
    let fault = if header[0] == b'E' {
        std::mem::replace(&mut protocol.fault, Fault::None)
    } else {
        Fault::None
    };
    if header[0] == b'E' {
        if input.len() != 96 {
            status = 2;
        } else if matches!(fault, Fault::Diagnostic | Fault::Failure | Fault::Stall) {
            status = match fault {
                Fault::Diagnostic => 1,
                Fault::Stall => 3,
                _ => 2,
            };
        } else {
            let cipher = opaque_ciphertext(mask, fault);
            let mut frame = Zeroizing::new([0; 96]);
            frame.copy_from_slice(&input);
            if fault == Fault::Roundtrip {
                frame[0] ^= 1;
            }
            protocol.values.insert(cipher.clone(), frame);
            if fault == Fault::Short {
                response.extend_from_slice(b"short\n");
            } else if fault == Fault::Overflow {
                response.resize(65537, b'A');
                status = 4;
            } else {
                response.extend_from_slice(&cipher);
            }
        }
    } else if header[0] == b'D' {
        if let Some(frame) = protocol.values.get(&input[..]) {
            response.extend_from_slice(frame.as_ref());
        } else {
            status = 2;
        }
    } else {
        status = 2;
    }
    drop(protocol);
    if let Err(error) = channel
        .write_all(&[status])
        .and_then(|()| channel.write_all(&response))
    {
        // The intentional deadline case can kill its child while it is
        // entering this channel. Other truncated replies are fixture failures.
        assert!(
            fault == Fault::Stall,
            "synthetic_helper_reply_failed: {error}"
        );
    }
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = loop {
            let path = std::env::temp_dir().join(format!(
                "ek-sc-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => break path,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create system writer fixture: {error}"),
            }
        };
        let custody = directory.join("custody");
        let records = directory.join("records");
        for path in [&custody, &records] {
            fs::DirBuilder::new().mode(0o700).create(path).unwrap();
        }
        let address = directory.join("s");
        let listener = UnixListener::bind(&address).unwrap();
        listener.set_nonblocking(true).unwrap();
        let protocol = Arc::new(Mutex::new(ProtocolState {
            values: BTreeMap::new(),
            fault: Fault::None,
            calls: 0,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let server_state = Arc::clone(&protocol);
        let server_stop = Arc::clone(&stop);
        let server = thread::spawn(move || {
            while !server_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((channel, _)) => serve_protocol(channel, &server_state),
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(1));
                    }
                    Err(error) => panic!("system writer fixture accept: {error}"),
                }
            }
        });
        let helper = directory.join("helper");
        let executable = std::env::current_exe().unwrap();
        let module = module_path!().split_once("::").unwrap().1;
        let child_name = format!("{module}::protocol_child");
        // The script contains public paths and flags only. The production
        // helper's stdin is a full duplex anonymous channel; the private test
        // child returns bytes on that channel while libtest text is discarded.
        let script = format!(
            concat!(
                "#!/bin/sh\n",
                "if [ \"$#\" -eq 10 ]; then\n",
                "[ \"$1\" = --no-ask-password ] && [ \"$2\" = --quiet ] && ",
                "[ \"$3\" = --no-pager ] && [ \"$4\" = --name=provider ] && ",
                "[ \"$5\" = --with-key=tpm2 ] && [ \"$6\" = --tpm2-device=auto ] && ",
                "[ \"$8\" = encrypt ] && [ \"$9\" = - ] && [ \"${{10}}\" = - ] || exit 91\n",
                "case \"$7\" in --tpm2-pcrs=*) pcrs=${{7#--tpm2-pcrs=}};; *) exit 91;; esac\n",
                "operation=E\n",
                "elif [ \"$#\" -eq 8 ]; then\n",
                "[ \"$1\" = --no-ask-password ] && [ \"$2\" = --refuse-null ] && ",
                "[ \"$3\" = --quiet ] && [ \"$4\" = --no-pager ] && ",
                "[ \"$5\" = --name=provider ] && [ \"$6\" = decrypt ] && ",
                "[ \"$7\" = - ] && [ \"$8\" = - ] || exit 91\n",
                "operation=D; pcrs=0\n",
                "else exit 91; fi\n",
                "EKDYS_TEST_ADDRESS={} EKDYS_TEST_OPERATION=\"$operation\" ",
                "EKDYS_TEST_PCRS=\"$pcrs\" exec {} --exact {} --ignored --nocapture ",
                "--test-threads=1 1>/dev/null\n",
            ),
            shell_quote(address.to_str().unwrap()),
            shell_quote(executable.to_str().unwrap()),
            shell_quote(&child_name),
        );
        fs::write(&helper, script).unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
        Self {
            directory,
            helper,
            current: custody.join("provider.cred"),
            records,
            deployment: encode_hex(random_key().as_ref()).chars().take(32).collect(),
            caller: random_key(),
            signer: random_key(),
            root: random_key(),
            protocol,
            stop,
            server: Some(server),
        }
    }

    fn plan(&self) -> SystemCredentialPlan {
        SystemCredentialPlan::new(&self.helper, &self.current, "provider").unwrap()
    }

    fn caller_key(&self) -> String {
        let pair = Ed25519KeyPair::from_seed_unchecked(self.caller.as_ref()).unwrap();
        encode_hex(pair.public_key().as_ref())
    }

    fn record(&self, name: &str, master: &[u8; 32], refusal: Option<ProviderRefusal>) -> Record {
        let snapshot = encode_hex(random_key().as_ref());
        let path = self.records.join(name);
        let plan = ProviderRecordPlan::from_hex(
            &self.deployment,
            &snapshot,
            "startup,maintenance",
            &self.caller_key(),
        )
        .unwrap();
        let master = AuthorizationKey::new(Zeroizing::new(*master));
        let receipt = match refusal {
            Some(status) => {
                plan.store_refusal(&path, &master, Zeroizing::new(*self.signer), status)
            }
            None => plan.store(
                &path,
                &master,
                Zeroizing::new(*self.signer),
                Zeroizing::new(*self.root),
            ),
        }
        .unwrap();
        Record {
            path,
            hash: receipt.record_hash,
            snapshot,
            public_key: receipt.provider_public_key,
        }
    }

    fn fault(&self, fault: Fault) {
        self.protocol.lock().unwrap().fault = fault;
    }

    fn calls(&self) -> usize {
        self.protocol.lock().unwrap().calls
    }

    fn initial(&self, record: &Record, master: &[u8; 32]) -> SystemCredentialReceipt {
        self.plan()
            .prepare_initial(&record.path, &record.hash, &self.deployment, PCRS)
            .unwrap()
            .store_once(
                Zeroizing::new(*self.caller),
                Zeroizing::new(*master),
                Instant::now() + Duration::from_secs(5),
                &AtomicBool::new(false),
            )
            .unwrap()
    }

    fn consume(&self, record: &Record, refusal: Option<&str>) {
        let plan = self.plan();
        let keys = plan
            .load_once(
                Instant::now() + Duration::from_secs(5),
                &AtomicBool::new(false),
            )
            .unwrap();
        let (caller, master, selection) = keys.into_parts();
        assert_eq!(selection.record_hash_hex(), record.hash);
        let request = StartupKeyRequest::from_hex(
            StartupKeyPurpose::Startup,
            &record.snapshot,
            &self.deployment,
            StartupProviderTrust::from_hex(&record.public_key).unwrap(),
        )
        .unwrap();
        let pending =
            ProviderCallPlan::from_hex(&record.hash, &self.deployment, &self.caller_key())
                .unwrap()
                .challenge(&request.encode())
                .unwrap();
        let proof = ProviderCallPolicy::from_hex(
            &record.hash,
            &self.deployment,
            &record.snapshot,
            "startup,maintenance",
        )
        .unwrap()
        .authorize(caller, pending.challenge())
        .unwrap();
        let response = record::respond(
            &record.path,
            &AuthorizationKey::new(master),
            pending.authorize(&proof).unwrap(),
        )
        .unwrap();
        // Reuse the production private source observation on every OS. The
        // public method remains unsupported outside Linux.
        super::super::verify_source(selection.plan, &selection.fingerprint).unwrap();
        let result = request.accept(response);
        if let Some(expected) = refusal {
            assert_eq!(result.err(), Some(expected));
        } else {
            assert!(
                result.unwrap().matches_key(&self.root),
                "supplied_root_changed"
            );
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(server) = self.server.take() {
            let result = server.join();
            if !thread::panicking() {
                result.unwrap();
            }
        }
        self.protocol.lock().unwrap().values.clear();
        let result = fs::remove_dir_all(&self.directory);
        if !thread::panicking() {
            result.unwrap();
        }
    }
}

#[test]
#[ignore = "private helper launched and reaped by the production process owner"]
fn protocol_child() {
    let address = std::env::var("EKDYS_TEST_ADDRESS").expect("private fixture address");
    let operation = std::env::var("EKDYS_TEST_OPERATION").expect("private fixture operation");
    let pcrs = std::env::var("EKDYS_TEST_PCRS").expect("private fixture PCRs");
    let mut mask = 0_u64;
    for pcr in pcrs.split('+') {
        mask |= 1_u64 << pcr.parse::<u32>().expect("public fixture PCR");
    }
    let mut input = Zeroizing::new(Vec::new());
    // Only duplicate the borrowed stdin. Its socket supports the same return
    // direction as production stdout without exposing libtest's own output.
    let mut source = File::from(nix::unistd::dup(std::io::stdin()).unwrap());
    Read::by_ref(&mut source)
        .take(65537)
        .read_to_end(&mut input)
        .unwrap();
    assert!(input.len() <= 65536, "fixture_input_limit");
    let mut channel = UnixStream::connect(address).unwrap();
    channel.write_all(operation.as_bytes()).unwrap();
    channel.write_all(&mask.to_le_bytes()).unwrap();
    channel
        .write_all(&(input.len() as u32).to_le_bytes())
        .unwrap();
    channel.write_all(&input).unwrap();
    input.fill(0);
    // The fixture server reads the declared length, then replies and closes.
    // It can finish before a redundant shutdown reaches the socket on Darwin.
    let mut response = Zeroizing::new(Vec::new());
    channel.take(65538).read_to_end(&mut response).unwrap();
    assert!(
        !response.is_empty() && response.len() <= 65538,
        "fixture_response_limit"
    );
    match response[0] {
        0 | 4 => {
            if response[0] == 4 {
                assert_eq!(response.len(), 65538, "fixture_overflow_truncated");
            }
            if let Err(error) = source
                .write_all(&response[1..])
                .and_then(|()| source.flush())
            {
                // The production owner may close immediately after observing
                // the rejection byte. Only that explicit overflow case allows
                // a closed return channel; normal replies must be complete.
                assert!(
                    response[0] == 4
                        && matches!(
                            error.kind(),
                            std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
                        ),
                    "synthetic_helper_output_failed: {error}",
                );
            }
        }
        1 => {
            let mut diagnostic = std::io::stderr().lock();
            diagnostic
                .write_all(b"synthetic_helper_diagnostic\n")
                .unwrap();
        }
        3 => thread::sleep(Duration::from_secs(10)),
        _ => {
            response.fill(0);
            std::process::exit(7);
        }
    }
}

fn identity(path: &Path) -> (Vec<u8>, u64, i64, i64, u32, u64) {
    let metadata = fs::metadata(path).unwrap();
    (
        fs::read(path).unwrap(),
        metadata.ino(),
        metadata.mtime(),
        metadata.mtime_nsec(),
        metadata.mode(),
        metadata.nlink(),
    )
}

fn store(
    plan: SystemCredentialWritePlan<'_>,
    caller: &[u8; 32],
    master: &[u8; 32],
) -> Result<SystemCredentialReceipt, &'static str> {
    plan.store_once(
        Zeroizing::new(*caller),
        Zeroizing::new(*master),
        Instant::now() + Duration::from_secs(5),
        &AtomicBool::new(false),
    )
}

#[test]
fn initialize_confirm_update_and_refusal_recover_without_resupplying_the_root_or_signer() {
    let fixture = Fixture::new();
    let master = random_key();
    let next_master = random_key();
    let initial = fixture.record("initial.enc", &master, None);
    let record_before = identity(&initial.path);
    let receipt = fixture.initial(&initial, &master);
    assert_eq!(receipt.record_hash, initial.hash);
    let retained = identity(&fixture.current);
    assert_eq!(retained.4 & 0o777, 0o600);
    assert_eq!(retained.5, 1);
    assert_eq!(
        encode_hex(digest(&SHA256, &retained.0).as_ref()),
        receipt.credential_hash
    );
    fixture.consume(&initial, None);

    // Repeating the call without retaining its first receipt verifies the
    // confirmation semantics; this is not an injected stdout I/O failure.
    // The read-only record directory requires no writer access for confirmation.
    let source = fixture.plan();
    let confirmation = source
        .prepare_initial(&initial.path, &initial.hash, &fixture.deployment, PCRS)
        .unwrap();
    fs::set_permissions(&fixture.records, fs::Permissions::from_mode(0o500)).unwrap();
    let confirmed = store(confirmation, &fixture.caller, &master);
    fs::set_permissions(&fixture.records, fs::Permissions::from_mode(0o700)).unwrap();
    let confirmed = confirmed.unwrap();
    assert_eq!(confirmed.credential_hash, receipt.credential_hash);
    assert_eq!(identity(&fixture.current), retained);
    let consumer = fixture.plan();
    let (_, _, old_selection) = consumer
        .load_once(
            Instant::now() + Duration::from_secs(5),
            &AtomicBool::new(false),
        )
        .unwrap()
        .into_parts();

    let next = fixture.record("next.enc", &next_master, None);
    let plan = fixture.plan();
    assert_eq!(
        store(
            plan.prepare_initial(&next.path, &next.hash, &fixture.deployment, PCRS)
                .unwrap(),
            &fixture.caller,
            &next_master,
        )
        .err(),
        Some("system_credentials_exists"),
    );
    assert_eq!(identity(&fixture.current), retained);
    assert_eq!(
        store(
            plan.prepare_update(
                &next.path,
                &next.hash,
                &fixture.deployment,
                PCRS,
                &"1".repeat(64)
            )
            .unwrap(),
            &fixture.caller,
            &next_master,
        )
        .err(),
        Some("system_credentials_changed"),
    );
    assert_eq!(identity(&fixture.current), retained);
    let updated = store(
        plan.prepare_update(
            &next.path,
            &next.hash,
            &fixture.deployment,
            PCRS,
            &receipt.credential_hash,
        )
        .unwrap(),
        &fixture.caller,
        &next_master,
    )
    .unwrap();
    assert_eq!(updated.record_hash, next.hash);
    let updated_identity = identity(&fixture.current);
    assert_ne!(updated_identity.1, retained.1);
    assert_eq!(
        super::super::verify_source(old_selection.plan, &old_selection.fingerprint),
        Err("system_credentials_changed"),
    );
    fixture.consume(&next, None);
    let confirmed = store(
        plan.prepare_update(
            &next.path,
            &next.hash,
            &fixture.deployment,
            PCRS,
            &receipt.credential_hash,
        )
        .unwrap(),
        &fixture.caller,
        &next_master,
    )
    .unwrap();
    assert_eq!(confirmed.credential_hash, updated.credential_hash);
    assert_eq!(identity(&fixture.current), updated_identity);

    let refusal = fixture.record("locked.enc", &next_master, Some(ProviderRefusal::Locked));
    let locked = store(
        plan.prepare_update(
            &refusal.path,
            &refusal.hash,
            &fixture.deployment,
            PCRS,
            &updated.credential_hash,
        )
        .unwrap(),
        &fixture.caller,
        &next_master,
    )
    .unwrap();
    fixture.consume(&refusal, Some("startup_provider_locked"));
    store(
        plan.prepare_update(
            &next.path,
            &next.hash,
            &fixture.deployment,
            PCRS,
            &locked.credential_hash,
        )
        .unwrap(),
        &fixture.caller,
        &next_master,
    )
    .unwrap();
    fixture.consume(&next, None);
    assert_eq!(identity(&initial.path), record_before);
}

#[test]
fn bad_selection_keys_policy_and_helper_failures_preserve_the_current_source_then_recover() {
    let fixture = Fixture::new();
    let master = random_key();
    let wrong = random_key();
    let record = fixture.record("record.enc", &master, None);
    let plan = fixture.plan();
    #[cfg(not(target_os = "linux"))]
    {
        assert_eq!(
            plan.prepare_initial(&record.path, &record.hash, &fixture.deployment, PCRS)
                .unwrap()
                .store(
                    Zeroizing::new(*fixture.caller),
                    Zeroizing::new(*master),
                    Instant::now() + Duration::from_secs(5),
                    &AtomicBool::new(false),
                )
                .err(),
            Some("system_credentials_unsupported"),
        );
        assert_eq!(fixture.calls(), 0);
        assert!(!fixture.current.exists());
    }
    for pcrs in [
        "", "none", "7+0", "0+0", "24", "00", "+7", "7+", "0 +7", "sha256:7",
    ] {
        assert_eq!(
            plan.prepare_initial(&record.path, &record.hash, &fixture.deployment, pcrs)
                .err(),
            Some("invalid_system_credentials_pcrs"),
        );
    }
    assert_eq!(
        plan.prepare_update(&record.path, &record.hash, &fixture.deployment, PCRS, "bad")
            .err(),
        Some("invalid_system_credentials_hash"),
    );
    assert_eq!(fixture.calls(), 0);
    assert!(!fixture.current.exists());
    for (caller, key, expected) in [
        (&*fixture.caller, &*wrong, "provider_record_integrity"),
        (&*wrong, &*master, "provider_record_caller_denied"),
        (&*fixture.signer, &*master, "provider_record_key_reuse"),
        (&*fixture.root, &*master, "provider_record_key_reuse"),
        (&*master, &*master, "invalid_system_credentials"),
        (&[0; 32], &*master, "invalid_system_credentials"),
    ] {
        assert_eq!(
            store(
                plan.prepare_initial(&record.path, &record.hash, &fixture.deployment, PCRS)
                    .unwrap(),
                caller,
                key,
            )
            .err(),
            Some(expected),
        );
        assert_eq!(fixture.calls(), 0);
        assert!(!fixture.current.exists());
    }
    assert_eq!(
        store(
            plan.prepare_initial(&record.path, &"1".repeat(64), &fixture.deployment, PCRS)
                .unwrap(),
            &fixture.caller,
            &master,
        )
        .err(),
        Some("provider_record_mismatch"),
    );
    for (fault, expected) in [
        (Fault::Header, "system_credentials_policy"),
        (Fault::Pcr, "system_credentials_policy"),
        (Fault::Roundtrip, "system_credentials_integrity"),
        (Fault::Diagnostic, "system_credentials_output"),
        (Fault::Short, "system_credentials_encryption"),
        (Fault::Overflow, "system_credentials_output"),
        (Fault::Failure, "system_credentials_unavailable"),
    ] {
        fixture.fault(fault);
        let result = store(
            plan.prepare_initial(&record.path, &record.hash, &fixture.deployment, PCRS)
                .unwrap(),
            &fixture.caller,
            &master,
        );
        assert_eq!(result.err(), Some(expected), "helper fault {fault:?}",);
        assert!(!fixture.current.exists());
    }
    let deadline = Instant::now() + Duration::from_millis(100);
    fixture.fault(Fault::Stall);
    assert_eq!(
        plan.prepare_initial(&record.path, &record.hash, &fixture.deployment, PCRS)
            .unwrap()
            .store_once(
                Zeroizing::new(*fixture.caller),
                Zeroizing::new(*master),
                deadline,
                &AtomicBool::new(false)
            )
            .err(),
        Some("system_credentials_timeout"),
    );
    assert!(!fixture.current.exists());
    fixture.fault(Fault::None);
    let calls = fixture.calls();
    assert_eq!(
        plan.prepare_initial(&record.path, &record.hash, &fixture.deployment, PCRS)
            .unwrap()
            .store_once(
                Zeroizing::new(*fixture.caller),
                Zeroizing::new(*master),
                Instant::now() + Duration::from_secs(5),
                &AtomicBool::new(true)
            )
            .err(),
        Some("system_credentials_cancelled"),
    );
    assert_eq!(fixture.calls(), calls);
    let receipt = fixture.initial(&record, &master);
    let before = identity(&fixture.current);
    fixture.consume(&record, None);

    // Same secrets with a changed PCR selection require an explicit old pin;
    // initial confirmation cannot silently accept a different binding policy.
    assert_eq!(
        store(
            plan.prepare_initial(&record.path, &record.hash, &fixture.deployment, "7")
                .unwrap(),
            &fixture.caller,
            &master,
        )
        .err(),
        Some("system_credentials_exists"),
    );
    assert_eq!(identity(&fixture.current), before);
    let changed = store(
        plan.prepare_update(
            &record.path,
            &record.hash,
            &fixture.deployment,
            "7",
            &receipt.credential_hash,
        )
        .unwrap(),
        &fixture.caller,
        &master,
    )
    .unwrap();
    assert_ne!(changed.credential_hash, receipt.credential_hash);
    fixture.consume(&record, None);
}

#[test]
fn directory_ownership_locks_aliases_and_private_file_refusals_preserve_a_valid_supply() {
    let fixture = Fixture::new();
    let master = random_key();
    let record = fixture.record("record.enc", &master, None);
    let receipt = fixture.initial(&record, &master);
    let before = identity(&fixture.current);
    let plan = fixture.plan();
    let initial = || {
        plan.prepare_initial(&record.path, &record.hash, &fixture.deployment, PCRS)
            .unwrap()
    };
    let directory = OpenOptions::new()
        .read(true)
        .open(fixture.current.parent().unwrap())
        .unwrap();
    directory.lock().unwrap();
    assert_eq!(
        store(initial(), &fixture.caller, &master).err(),
        Some("system_credentials_busy")
    );
    directory.unlock().unwrap();
    assert_eq!(identity(&fixture.current), before);

    let alias = fixture.directory.join("record-alias");
    symlink(&fixture.records, &alias).unwrap();
    let same_parent = SystemCredentialPlan::new(
        &fixture.helper,
        &fixture.records.join("provider.cred"),
        "provider",
    )
    .unwrap();
    assert_eq!(
        store(
            same_parent
                .prepare_initial(&record.path, &record.hash, &fixture.deployment, PCRS)
                .unwrap(),
            &fixture.caller,
            &master,
        )
        .err(),
        Some("invalid_system_credentials_file"),
    );
    let alias_plan =
        SystemCredentialPlan::new(&fixture.helper, &alias.join("provider.cred"), "provider")
            .unwrap();
    assert!(
        store(
            alias_plan
                .prepare_initial(&record.path, &record.hash, &fixture.deployment, PCRS)
                .unwrap(),
            &fixture.caller,
            &master,
        )
        .is_err(),
        "symlink_parent_accepted",
    );
    fs::remove_file(alias).unwrap();
    fs::set_permissions(&fixture.current, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        store(initial(), &fixture.caller, &master).err(),
        Some("system_credentials_permissions")
    );
    fs::set_permissions(&fixture.current, fs::Permissions::from_mode(0o600)).unwrap();
    let link = fixture.current.with_file_name("linked.cred");
    fs::hard_link(&fixture.current, &link).unwrap();
    assert!(
        store(initial(), &fixture.caller, &master).is_err(),
        "hardlinked_source_accepted"
    );
    fs::remove_file(link).unwrap();
    assert_eq!(identity(&fixture.current), before);
    let saved = fixture.current.with_file_name("saved.cred");
    fs::rename(&fixture.current, &saved).unwrap();
    symlink(&saved, &fixture.current).unwrap();
    assert!(
        store(initial(), &fixture.caller, &master).is_err(),
        "symlink_source_accepted"
    );
    fs::remove_file(&fixture.current).unwrap();
    assert_eq!(
        store(
            plan.prepare_update(
                &record.path,
                &record.hash,
                &fixture.deployment,
                PCRS,
                &receipt.credential_hash
            )
            .unwrap(),
            &fixture.caller,
            &master,
        )
        .err(),
        Some("system_credentials_missing"),
    );
    fs::rename(saved, &fixture.current).unwrap();
    assert_eq!(identity(&fixture.current), before);
    fixture.initial(&record, &master);
    assert_eq!(identity(&fixture.current), before);
    fixture.consume(&record, None);
}
