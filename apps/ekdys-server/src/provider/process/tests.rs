use super::*;
use crate::{
    bootstrap::provider::{StartupKeyPurpose, StartupKeyRequest, StartupProviderTrust},
    encoding::encode_hex,
};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    sync::atomic::AtomicU64,
    time::Duration,
};

const DEPLOYMENT: [u8; 16] = [23; 16];
const RECORD: [u8; 32] = [37; 32];
const SNAPSHOT: [u8; 32] = [47; 32];
const CALLER_SEED: [u8; 32] = [67; 32];
const MASTER: [u8; 32] = [79; 32];

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let directory = std::env::temp_dir().join(format!(
                "ekdys-provider-process-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            match fs::DirBuilder::new().mode(0o700).create(&directory) {
                Ok(()) => {
                    let fixture = Self(directory);
                    // Deliberately not executable: a regression that spawns
                    // before rejecting input cannot turn into recursive tests.
                    fs::write(fixture.executable(), b"must never execute").unwrap();
                    fs::set_permissions(fixture.executable(), fs::Permissions::from_mode(0o600))
                        .unwrap();
                    return fixture;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("provider process fixture creation failed: {error}"),
            }
        }
    }

    fn executable(&self) -> PathBuf {
        self.0.join("provider")
    }

    fn record(&self) -> PathBuf {
        self.0.join("not-created/record.enc")
    }

    fn plan(&self) -> ProviderProcessPlan {
        ProviderProcessPlan::from_hex(
            &self.executable(),
            &self.record(),
            &encode_hex(&RECORD),
            &encode_hex(&DEPLOYMENT),
            &encode_hex(&SNAPSHOT),
            "startup,storage",
            &caller_public_key(),
        )
        .unwrap()
    }

    fn assert_no_record(&self) {
        assert!(!self.record().exists());
        assert_eq!(fs::read_dir(&self.0).unwrap().count(), 1);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let removed = fs::remove_dir_all(&self.0);
        if !std::thread::panicking() {
            removed.expect("remove only this provider process fixture");
        }
    }
}

fn caller_public_key() -> String {
    let caller = Ed25519KeyPair::from_seed_unchecked(&CALLER_SEED).unwrap();
    encode_hex(caller.public_key().as_ref())
}

fn request(purpose: StartupKeyPurpose, snapshot: &[u8; 32], deployment: &[u8; 16]) -> [u8; 112] {
    StartupKeyRequest::from_hex(
        purpose,
        &encode_hex(snapshot),
        &encode_hex(deployment),
        StartupProviderTrust::from_hex(&caller_public_key()).unwrap(),
    )
    .unwrap()
    .encode()
}

fn challenge_line(request: &[u8; 112]) -> Vec<u8> {
    let pending = ProviderCallPlan::from_hex(
        &encode_hex(&RECORD),
        &encode_hex(&DEPLOYMENT),
        &caller_public_key(),
    )
    .unwrap()
    .challenge(request)
    .unwrap();
    format!(
        "provider_call_challenge {}\n",
        encode_hex(pending.challenge()),
    )
    .into_bytes()
}

#[test]
fn process_plan_rejects_invalid_public_selection_and_paths_without_opening_the_record() {
    let fixture = Fixture::new();
    let executable = fixture.executable();
    let record = fixture.record();
    for (hash, deployment, snapshot, purposes, caller, expected) in [
        (
            encode_hex(&[0; 32]),
            encode_hex(&DEPLOYMENT),
            encode_hex(&SNAPSHOT),
            "startup",
            caller_public_key(),
            "invalid_provider_record_hash",
        ),
        (
            encode_hex(&RECORD),
            encode_hex(&[0; 16]),
            encode_hex(&SNAPSHOT),
            "startup",
            caller_public_key(),
            "invalid_provider_record_deployment",
        ),
        (
            encode_hex(&RECORD),
            encode_hex(&DEPLOYMENT),
            encode_hex(&[0; 32]),
            "startup",
            caller_public_key(),
            "invalid_provider_record_snapshot",
        ),
        (
            encode_hex(&RECORD),
            encode_hex(&DEPLOYMENT),
            encode_hex(&SNAPSHOT),
            "startup,recovery",
            caller_public_key(),
            "invalid_provider_record_purposes",
        ),
        (
            encode_hex(&RECORD),
            encode_hex(&DEPLOYMENT),
            encode_hex(&SNAPSHOT),
            "startup",
            encode_hex(&[0; 32]),
            "invalid_provider_call_key",
        ),
    ] {
        assert_eq!(
            ProviderProcessPlan::from_hex(
                &executable,
                &record,
                &hash,
                &deployment,
                &snapshot,
                purposes,
                &caller,
            )
            .err(),
            Some(expected),
        );
    }
    for (executable, record) in [
        (PathBuf::from("provider"), record.clone()),
        (executable.clone(), PathBuf::from("record.enc")),
        (fixture.0.join("missing-provider"), record.clone()),
        (executable.clone(), fixture.0.join("record.enc/.")),
        (executable.clone(), PathBuf::from("/")),
    ] {
        assert_eq!(
            ProviderProcessPlan::from_hex(
                &executable,
                &record,
                &encode_hex(&RECORD),
                &encode_hex(&DEPLOYMENT),
                &encode_hex(&SNAPSHOT),
                "startup",
                &caller_public_key(),
            )
            .err(),
            Some("invalid_provider_process_path"),
        );
    }
    fixture.plan();
    fixture.assert_no_record();
}

#[test]
fn pre_cancelled_and_expired_exchange_reject_before_spawn_and_keep_the_record_unopened() {
    let fixture = Fixture::new();
    let plan = fixture.plan();
    let request = request(StartupKeyPurpose::Startup, &SNAPSHOT, &DEPLOYMENT);
    for (cancelled, deadline, expected) in [
        (
            true,
            Instant::now() + Duration::from_secs(1),
            "provider_process_cancelled",
        ),
        (false, Instant::now(), "provider_process_timeout"),
        (true, Instant::now(), "provider_process_cancelled"),
    ] {
        assert_eq!(
            plan.exchange(
                &request,
                Zeroizing::new(CALLER_SEED),
                Zeroizing::new(MASTER),
                deadline,
                &AtomicBool::new(cancelled),
            )
            .err(),
            Some(expected),
        );
        fixture.assert_no_record();
    }
}

#[test]
fn malformed_or_unapproved_request_and_wrong_caller_or_zero_keys_fail_before_spawn() {
    let fixture = Fixture::new();
    let plan = fixture.plan();
    let original = request(StartupKeyPurpose::Startup, &SNAPSHOT, &DEPLOYMENT);
    let mut malformed = original;
    malformed[9] = 1;
    for (request, seed, master, expected) in [
        (
            malformed,
            CALLER_SEED,
            MASTER,
            "invalid_provider_call_challenge",
        ),
        (
            request(StartupKeyPurpose::Recovery, &SNAPSHOT, &DEPLOYMENT),
            CALLER_SEED,
            MASTER,
            "provider_call_selection",
        ),
        (
            request(StartupKeyPurpose::Startup, &[48; 32], &DEPLOYMENT),
            CALLER_SEED,
            MASTER,
            "provider_call_selection",
        ),
        (
            request(StartupKeyPurpose::Startup, &SNAPSHOT, &[24; 16]),
            CALLER_SEED,
            MASTER,
            "provider_call_selection",
        ),
        (original, [0; 32], MASTER, "invalid_provider_call_key"),
        (
            original,
            CALLER_SEED,
            [0; 32],
            "provider_record_key_invalid",
        ),
        (
            original,
            CALLER_SEED,
            CALLER_SEED,
            "provider_record_key_reuse",
        ),
        (original, [68; 32], MASTER, "provider_call_identity"),
    ] {
        assert_eq!(
            plan.exchange(
                &request,
                Zeroizing::new(seed),
                Zeroizing::new(master),
                Instant::now() + Duration::from_secs(1),
                &AtomicBool::new(false),
            )
            .err(),
            Some(expected),
        );
        fixture.assert_no_record();
    }
}

#[test]
fn exact_original_request_binding_rejects_a_different_nonce_with_the_same_public_selection() {
    let original = request(StartupKeyPurpose::Storage, &SNAPSHOT, &DEPLOYMENT);
    let mut crossed = original;
    crossed[80] ^= 1;
    let line = challenge_line(&original);
    assert!(child::parse_challenge(&line, &original).is_ok());
    let other = challenge_line(&crossed);
    assert_eq!(
        child::parse_challenge(&other, &original).err(),
        Some("provider_process_challenge"),
    );
    // Public selection checks alone permit each independently valid nonce;
    // transport must additionally retain the exact Host request being answered.
    let fixture = Fixture::new();
    let policy = fixture.plan();
    assert!(policy.policy.validate_request(&original).is_ok());
    assert!(policy.policy.validate_request(&crossed).is_ok());
    for malformed in [
        line[..line.len() - 1].to_vec(),
        [line.as_slice(), b"\n"].concat(),
        line.to_ascii_uppercase(),
    ] {
        assert_eq!(
            child::parse_challenge(&malformed, &original).err(),
            Some("provider_process_challenge"),
        );
    }
    assert!(child::parse_challenge(&line, &original).is_ok());
    fixture.assert_no_record();
}
