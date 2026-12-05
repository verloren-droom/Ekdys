use super::*;
use crate::encoding::encode_hex;
use ring::signature::{Ed25519KeyPair, KeyPair};

const DEPLOYMENT_ID: [u8; 16] = [0x11; 16];
const CURRENT: [u8; 32] = [0x22; 32];
const SUPPLIED_KEY: [u8; 32] = [0x33; 32];
const PROVIDER_SEED: [u8; 32] = [0x54; 32];
const OTHER_PROVIDER_SEED: [u8; 32] = [0x67; 32];

fn provider(seed: &[u8; 32]) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(seed).unwrap()
}

fn trust() -> StartupProviderTrust {
    StartupProviderTrust::from_hex(&encode_hex(provider(&PROVIDER_SEED).public_key().as_ref()))
        .unwrap()
}

fn request(purpose: StartupKeyPurpose) -> StartupKeyRequest {
    StartupKeyRequest::from_hex(
        purpose,
        &encode_hex(&CURRENT),
        &encode_hex(&DEPLOYMENT_ID),
        trust(),
    )
    .unwrap()
}

fn sign(response: &mut [u8; RESPONSE_BYTES], seed: &[u8; 32], domain: &[u8]) {
    // An independent test signer fixes the wire domain and offsets explicitly.
    // This oracle does not invoke the production response signer.
    let pair = provider(seed);
    let mut message = Zeroizing::new([0; 160]);
    message[..32].copy_from_slice(domain);
    message[32..].copy_from_slice(&response[..128]);
    response[128..192].copy_from_slice(pair.sign(&message[..]).as_ref());
}

fn signed(response: &mut [u8; RESPONSE_BYTES]) {
    sign(
        response,
        &PROVIDER_SEED,
        b"ekdys-startup-provider-response\0",
    );
}

fn response(
    request: &StartupKeyRequest,
    purpose: StartupKeyPurpose,
    status: u8,
) -> Zeroizing<[u8; RESPONSE_BYTES]> {
    let mut bytes = Zeroizing::new([0; RESPONSE_BYTES]);
    bytes[..8].copy_from_slice(b"EKDYSKEY");
    bytes[8] = purpose as u8;
    bytes[9] = status;
    bytes[16..32].copy_from_slice(&DEPLOYMENT_ID);
    if status == 1 {
        bytes[32..64].copy_from_slice(&CURRENT);
        bytes[64..96].copy_from_slice(&SUPPLIED_KEY);
    }
    bytes[96..128].copy_from_slice(&request.nonce);
    signed(&mut bytes);
    bytes
}

fn rejected(
    request: StartupKeyRequest,
    response: Zeroizing<[u8; RESPONSE_BYTES]>,
    expected: &'static str,
) {
    assert_eq!(request.accept(response).err(), Some(expected));
}

fn accept_fresh(purpose: StartupKeyPurpose) {
    let request = request(purpose);
    let response = response(&request, purpose, 1);
    assert!(request.accept(response).unwrap().matches_key(&SUPPLIED_KEY));
}

#[test]
fn public_queries_select_each_use_and_signed_supply_remains_bound_to_one_request() {
    assert_eq!(REQUEST_BYTES, 112);
    for purpose in [
        StartupKeyPurpose::Startup,
        StartupKeyPurpose::Storage,
        StartupKeyPurpose::StateRecovery,
        StartupKeyPurpose::Maintenance,
        StartupKeyPurpose::Recovery,
    ] {
        let original = request(purpose);
        // Fix the public wire layout independently from the production codec.
        let mut expected = [0; 112];
        expected[..8].copy_from_slice(b"EKDYSREQ");
        expected[8] = purpose as u8;
        expected[16..48].copy_from_slice(&CURRENT);
        expected[48..80].copy_from_slice(&bind_deployment(&DEPLOYMENT_ID));
        expected[80..112].copy_from_slice(&original.nonce);
        assert_eq!(original.encode(), expected);
        let query = StartupKeyQuery::parse(&expected).unwrap();
        assert!(query.purpose == purpose);
        assert_eq!(query.expected_hash, CURRENT);
        assert_eq!(query.deployment_binding, bind_deployment(&DEPLOYMENT_ID));
        assert_eq!(query.nonce, original.nonce);
        let ready = query
            .response(&DEPLOYMENT_ID, &PROVIDER_SEED, &SUPPLIED_KEY)
            .unwrap();
        let replay = Zeroizing::new(*ready);
        assert!(original.accept(ready).unwrap().matches_key(&SUPPLIED_KEY));
        rejected(request(purpose), replay, "startup_provider_challenge");

        let original = request(purpose);
        let query = StartupKeyQuery::parse(&original.encode()).unwrap();
        let wrong_signer = query
            .response(&DEPLOYMENT_ID, &OTHER_PROVIDER_SEED, &SUPPLIED_KEY)
            .unwrap();
        rejected(original, wrong_signer, "startup_provider_signature");
        accept_fresh(purpose);
    }
}

#[test]
fn malformed_query_headers_are_refused_without_treating_public_selections_as_authority() {
    let encoded = request(StartupKeyPurpose::Startup).encode();
    for offset in (0..8).chain(9..16) {
        for bit in 0..8 {
            let mut malformed = encoded;
            malformed[offset] ^= 1 << bit;
            assert!(matches!(
                StartupKeyQuery::parse(&malformed),
                Err("invalid_startup_provider_request")
            ));
        }
    }
    for purpose in 0..=u8::MAX {
        let mut changed = encoded;
        changed[8] = purpose;
        assert_eq!(
            StartupKeyQuery::parse(&changed).is_ok(),
            (1..=5).contains(&purpose)
        );
    }
    // Metadata is a request to the record owner, not parser-authenticated
    // policy. Every byte must survive unchanged for that owner's comparison.
    for offset in 16..112 {
        let mut changed = encoded;
        changed[offset] ^= 0x80;
        let query = StartupKeyQuery::parse(&changed).unwrap();
        assert_eq!(query.expected_hash.as_slice(), &changed[16..48]);
        assert_eq!(query.deployment_binding.as_slice(), &changed[48..80]);
        assert_eq!(query.nonce.as_slice(), &changed[80..112]);
    }
    accept_fresh(StartupKeyPurpose::Startup);
}

#[test]
fn previous_supply_and_crossed_instances_are_refused_before_fresh_requests_recover() {
    let original = request(StartupKeyPurpose::Startup);
    let original_challenge = original.nonce;
    let ready = response(&original, StartupKeyPurpose::Startup, 1);
    let replay = Zeroizing::new(*ready);
    assert!(original.accept(ready).unwrap().matches_key(&SUPPLIED_KEY));
    let restarted = request(StartupKeyPurpose::Startup);
    assert_ne!(restarted.nonce, original_challenge);
    rejected(restarted, replay, "startup_provider_challenge");

    let first = request(StartupKeyPurpose::Startup);
    let second = request(StartupKeyPurpose::Startup);
    assert_ne!(first.nonce, second.nonce);
    let first_response = response(&first, StartupKeyPurpose::Startup, 1);
    let second_response = response(&second, StartupKeyPurpose::Startup, 1);
    rejected(first, second_response, "startup_provider_challenge");
    rejected(second, first_response, "startup_provider_challenge");
    accept_fresh(StartupKeyPurpose::Startup);
    accept_fresh(StartupKeyPurpose::Startup);
}

#[test]
fn pinned_provider_and_exact_domain_are_required_for_ready_and_refusal_responses() {
    for status in 1..=4 {
        let original = request(StartupKeyPurpose::Maintenance);
        let mut supplied = response(&original, StartupKeyPurpose::Maintenance, status);
        sign(
            &mut supplied,
            &OTHER_PROVIDER_SEED,
            b"ekdys-startup-provider-response\0",
        );
        rejected(original, supplied, "startup_provider_signature");
        let original = request(StartupKeyPurpose::Maintenance);
        let mut supplied = response(&original, StartupKeyPurpose::Maintenance, status);
        sign(
            &mut supplied,
            &PROVIDER_SEED,
            b"ekdys-startup-provider-responsf\0",
        );
        rejected(original, supplied, "startup_provider_signature");
    }
    accept_fresh(StartupKeyPurpose::Maintenance);
}

#[test]
fn every_response_byte_and_unsigned_status_or_use_changes_are_protected() {
    assert_eq!(RESPONSE_BYTES, 192);
    for offset in 0..RESPONSE_BYTES {
        let original = request(StartupKeyPurpose::Startup);
        let mut altered = response(&original, StartupKeyPurpose::Startup, 1);
        altered[offset] ^= 1;
        assert!(
            original.accept(altered).is_err(),
            "accepted altered byte {offset}"
        );
    }
    for (field, value) in [(8, 2), (9, 2), (9, 3), (9, 4)] {
        let original = request(StartupKeyPurpose::Startup);
        let mut altered = response(&original, StartupKeyPurpose::Startup, 1);
        altered[field] = value;
        rejected(original, altered, "startup_provider_signature");
    }
    accept_fresh(StartupKeyPurpose::Startup);
}

#[test]
fn authenticated_responses_still_require_the_exact_use_deployment_and_current_selection() {
    let purposes = [
        StartupKeyPurpose::Startup,
        StartupKeyPurpose::Storage,
        StartupKeyPurpose::StateRecovery,
        StartupKeyPurpose::Maintenance,
        StartupKeyPurpose::Recovery,
    ];
    for requested in purposes {
        for supplied in purposes {
            let original = request(requested);
            let supplied_response = response(&original, supplied, 1);
            if requested == supplied {
                assert!(
                    original
                        .accept(supplied_response)
                        .unwrap()
                        .matches_key(&SUPPLIED_KEY)
                );
            } else {
                rejected(original, supplied_response, "startup_provider_purpose");
            }
        }
        let original = request(requested);
        let mut wrong_deployment = response(&original, requested, 1);
        wrong_deployment[31] ^= 1;
        signed(&mut wrong_deployment);
        rejected(original, wrong_deployment, "startup_provider_deployment");
        let original = request(requested);
        let mut stale = response(&original, requested, 1);
        stale[32] ^= 1;
        signed(&mut stale);
        rejected(original, stale, "startup_provider_mismatch");
        accept_fresh(requested);
    }
}

#[test]
fn zero_ready_roots_are_rejected_after_authentication_and_fresh_valid_supply_recovers() {
    for purpose in [
        StartupKeyPurpose::Startup,
        StartupKeyPurpose::Storage,
        StartupKeyPurpose::StateRecovery,
        StartupKeyPurpose::Maintenance,
        StartupKeyPurpose::Recovery,
    ] {
        let original = request(purpose);
        let mut unsigned_zero = response(&original, purpose, 1);
        unsigned_zero[64..96].fill(0);
        rejected(original, unsigned_zero, "startup_provider_signature");

        let original = request(purpose);
        let mut signed_zero = response(&original, purpose, 1);
        signed_zero[64..96].fill(0);
        signed(&mut signed_zero);
        rejected(original, signed_zero, "startup_provider_key_invalid");

        let original = request(purpose);
        let mut stale_zero = response(&original, purpose, 1);
        stale_zero[32] ^= 1;
        stale_zero[64..96].fill(0);
        signed(&mut stale_zero);
        rejected(original, stale_zero, "startup_provider_mismatch");
        accept_fresh(purpose);
    }
}

#[test]
fn authenticated_refusals_are_canonical_and_cannot_be_replayed_to_a_new_request() {
    for (decision, status, expected) in [
        (ProviderRefusal::Locked, 2, "startup_provider_locked"),
        (ProviderRefusal::Missing, 3, "startup_provider_missing"),
        (
            ProviderRefusal::Unavailable,
            4,
            "startup_provider_unavailable",
        ),
    ] {
        let original = request(StartupKeyPurpose::StateRecovery);
        let query = StartupKeyQuery::parse(&original.encode()).unwrap();
        let refusal = query
            .refusal(&DEPLOYMENT_ID, &PROVIDER_SEED, decision)
            .unwrap();
        // The independent frame signer fixes the shared producer's literal
        // layout and domain, including zero pin/root for every refusal.
        let expected_frame = response(&original, StartupKeyPurpose::StateRecovery, status);
        assert_eq!(*refusal, *expected_frame);
        let replay = Zeroizing::new(*refusal);
        rejected(original, refusal, expected);
        rejected(
            request(StartupKeyPurpose::StateRecovery),
            replay,
            "startup_provider_challenge",
        );
        for offset in [32, 64] {
            let original = request(StartupKeyPurpose::StateRecovery);
            let mut noncanonical = response(&original, StartupKeyPurpose::StateRecovery, status);
            noncanonical[offset] = 1;
            signed(&mut noncanonical);
            rejected(original, noncanonical, "invalid_startup_provider_response");
        }
        let original = request(StartupKeyPurpose::StateRecovery);
        let mut wrong_deployment = response(&original, StartupKeyPurpose::StateRecovery, status);
        wrong_deployment[16..32].fill(0);
        signed(&mut wrong_deployment);
        rejected(original, wrong_deployment, "startup_provider_deployment");
        let original = request(StartupKeyPurpose::StateRecovery);
        let wrong_use = response(&original, StartupKeyPurpose::Recovery, status);
        rejected(original, wrong_use, "startup_provider_purpose");
        accept_fresh(StartupKeyPurpose::StateRecovery);
    }
}

#[test]
fn signed_noncanonical_headers_fail_before_a_fresh_recovery_request_succeeds() {
    for offset in [0, 7, 10, 15] {
        let original = request(StartupKeyPurpose::Recovery);
        let mut malformed = response(&original, StartupKeyPurpose::Recovery, 1);
        malformed[offset] ^= 1;
        signed(&mut malformed);
        rejected(original, malformed, "invalid_startup_provider_response");
    }
    for (field, value) in [(8, 0), (8, 6), (9, 0), (9, 5)] {
        let original = request(StartupKeyPurpose::Recovery);
        let mut malformed = response(&original, StartupKeyPurpose::Recovery, 1);
        malformed[field] = value;
        signed(&mut malformed);
        rejected(original, malformed, "invalid_startup_provider_response");
    }
    accept_fresh(StartupKeyPurpose::Recovery);
}

#[test]
fn storage_reunlock_keeps_the_original_trust_binding_and_pin_with_a_fresh_challenge() {
    let original =
        StartupKeyRequest::for_storage(CURRENT, bind_deployment(&DEPLOYMENT_ID), trust()).unwrap();
    let ready = response(&original, StartupKeyPurpose::Storage, 1);
    let replay = Zeroizing::new(*ready);
    assert!(original.accept(ready).unwrap().matches_key(&SUPPLIED_KEY));
    let unlocking =
        StartupKeyRequest::for_storage(CURRENT, bind_deployment(&DEPLOYMENT_ID), trust()).unwrap();
    rejected(unlocking, replay, "startup_provider_challenge");
    let original =
        StartupKeyRequest::for_storage(CURRENT, bind_deployment(&DEPLOYMENT_ID), trust()).unwrap();
    let mut stale = response(&original, StartupKeyPurpose::Storage, 1);
    stale[32..64].fill(0x55);
    signed(&mut stale);
    rejected(original, stale, "startup_provider_mismatch");
    let original =
        StartupKeyRequest::for_storage(CURRENT, bind_deployment(&DEPLOYMENT_ID), trust()).unwrap();
    let wrong_use = response(&original, StartupKeyPurpose::Startup, 1);
    rejected(original, wrong_use, "startup_provider_purpose");
    let original =
        StartupKeyRequest::for_storage(CURRENT, bind_deployment(&DEPLOYMENT_ID), trust()).unwrap();
    let ready = response(&original, StartupKeyPurpose::Storage, 1);
    assert!(original.accept(ready).unwrap().matches_key(&SUPPLIED_KEY));
}

#[test]
fn malformed_trust_and_public_selections_fail_before_request_use() {
    for public_key in [
        String::new(),
        "00".into(),
        "0".repeat(64),
        "g".repeat(64),
        encode_hex(provider(&PROVIDER_SEED).public_key().as_ref()).to_ascii_uppercase(),
    ] {
        assert!(matches!(
            StartupProviderTrust::from_hex(&public_key),
            Err("invalid_startup_provider_key")
        ));
    }
    assert_eq!(
        StartupKeyRequest::from_hex(
            StartupKeyPurpose::Startup,
            "00",
            &encode_hex(&DEPLOYMENT_ID),
            trust(),
        )
        .err(),
        Some("invalid_startup_credentials_hash")
    );
    for deployment in ["00".into(), encode_hex(&[0; 16])] {
        assert_eq!(
            StartupKeyRequest::from_hex(
                StartupKeyPurpose::Recovery,
                &encode_hex(&CURRENT),
                &deployment,
                trust(),
            )
            .err(),
            Some("invalid_startup_credentials_deployment")
        );
    }
    accept_fresh(StartupKeyPurpose::Recovery);
}
