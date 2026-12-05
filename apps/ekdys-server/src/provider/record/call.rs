//! One fresh provider challenge authorizes one exact, independently selected call.

use super::{parse_caller, parse_purposes, parse_reference};
use crate::{
    bootstrap::provider::{REQUEST_BYTES, StartupKeyQuery, bind_deployment},
    encoding::parse_hex,
};
use ring::{
    rand::{SecureRandom, SystemRandom},
    signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey},
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub const CALL_CHALLENGE_BYTES: usize = 240;
const MAGIC: &[u8; 8] = b"EKDYSCAL";
const RESERVED: std::ops::Range<usize> = 8..16;
const RECORD: std::ops::Range<usize> = 16..48;
const DEPLOYMENT: std::ops::Range<usize> = 48..64;
const REQUEST: std::ops::Range<usize> = 64..176;
const NONCE: std::ops::Range<usize> = 176..208;
const CALLER: std::ops::Range<usize> = 208..240;
const PROOF_DOMAIN: &[u8] = b"Ekdys provider caller proof\0\x01";

/// Public trust and selection supplied by the provider's trusted controller.
pub struct ProviderCallPlan {
    expected: [u8; 32],
    deployment: [u8; 16],
    caller: [u8; 32],
}

/// One process-local challenge. Success and refusal both consume its authority.
pub struct PendingProviderCall {
    plan: ProviderCallPlan,
    query: StartupKeyQuery,
    challenge: [u8; CALL_CHALLENGE_BYTES],
}

/// Proof for one exact query; only a consumed provider challenge can create it.
/// It owns public metadata, never a master, signing seed or supplied root.
pub struct AuthorizedProviderCall {
    pub(super) expected: [u8; 32],
    pub(super) deployment: [u8; 16],
    pub(super) caller: [u8; 32],
    pub(super) query: StartupKeyQuery,
}

/// The caller's independent record, deployment, snapshot and purpose ceiling.
/// A challenge never becomes the source of any of these expectations.
pub struct ProviderCallPolicy {
    expected: [u8; 32],
    deployment: [u8; 16],
    snapshot: [u8; 32],
    purposes: u8,
}

impl ProviderCallPlan {
    pub fn from_hex(
        record_hash: &str,
        deployment_id: &str,
        caller_public_key: &str,
    ) -> Result<Self, &'static str> {
        let (expected, deployment) = parse_reference(record_hash, deployment_id)?;
        Ok(Self {
            expected,
            deployment,
            caller: parse_caller(caller_public_key)?,
        })
    }

    /// Validate the public request before producing a fresh provider nonce.
    /// This performs no record I/O and does not receive a master key.
    pub fn challenge(
        &self,
        request: &[u8; REQUEST_BYTES],
    ) -> Result<PendingProviderCall, &'static str> {
        let query = StartupKeyQuery::parse(request)?;
        if !bool::from(
            query
                .deployment_binding
                .ct_eq(&bind_deployment(&self.deployment)),
        ) || query.expected_hash == [0; 32]
        {
            return Err("provider_record_request");
        }
        let mut challenge = [0; CALL_CHALLENGE_BYTES];
        challenge[..MAGIC.len()].copy_from_slice(MAGIC);
        challenge[RECORD].copy_from_slice(&self.expected);
        challenge[DEPLOYMENT].copy_from_slice(&self.deployment);
        challenge[REQUEST].copy_from_slice(request);
        SystemRandom::new()
            .fill(&mut challenge[NONCE])
            .map_err(|_| "provider_call_random")?;
        challenge[CALLER].copy_from_slice(&self.caller);
        Ok(PendingProviderCall {
            plan: Self {
                expected: self.expected,
                deployment: self.deployment,
                caller: self.caller,
            },
            query,
            challenge,
        })
    }
}

impl PendingProviderCall {
    pub fn challenge(&self) -> &[u8; CALL_CHALLENGE_BYTES] {
        &self.challenge
    }

    pub fn authorize(self, proof: &[u8; 64]) -> Result<AuthorizedProviderCall, &'static str> {
        UnparsedPublicKey::new(&ED25519, self.plan.caller)
            .verify(&proof_message(&self.challenge), proof)
            .map_err(|_| "provider_call_signature")?;
        Ok(AuthorizedProviderCall {
            expected: self.plan.expected,
            deployment: self.plan.deployment,
            caller: self.plan.caller,
            query: self.query,
        })
    }
}

impl ProviderCallPolicy {
    pub fn from_hex(
        record_hash: &str,
        deployment_id: &str,
        snapshot_hash: &str,
        purposes: &str,
    ) -> Result<Self, &'static str> {
        let (expected, deployment) = parse_reference(record_hash, deployment_id)?;
        Ok(Self {
            expected,
            deployment,
            snapshot: parse_hex(snapshot_hash)
                .filter(|value| *value != [0; 32])
                .ok_or("invalid_provider_record_snapshot")?,
            purposes: parse_purposes(purposes)?,
        })
    }

    /// Check the controller's independently selected request before starting
    /// a provider process or supplying any key. A provider challenge cannot
    /// establish this selection for the controller.
    pub(crate) fn validate_request(
        &self,
        request: &[u8; REQUEST_BYTES],
    ) -> Result<(), &'static str> {
        let query =
            StartupKeyQuery::parse(request).map_err(|_| "invalid_provider_call_challenge")?;
        let requested = 1 << (query.purpose as u8 - 1);
        if !bool::from(query.expected_hash.ct_eq(&self.snapshot))
            || !bool::from(
                query
                    .deployment_binding
                    .ct_eq(&bind_deployment(&self.deployment)),
            )
            || self.purposes & requested == 0
        {
            return Err("provider_call_selection");
        }
        Ok(())
    }

    /// Sign only after all independent expectations and the cryptographic caller key match.
    /// The seed is consumed here; this does not retain a signer or publish current.
    pub fn authorize(
        &self,
        seed: Zeroizing<[u8; 32]>,
        challenge: &[u8; CALL_CHALLENGE_BYTES],
    ) -> Result<Zeroizing<[u8; 64]>, &'static str> {
        if &challenge[..MAGIC.len()] != MAGIC || challenge[RESERVED] != [0; 8] {
            return Err("invalid_provider_call_challenge");
        }
        let request: &[u8; REQUEST_BYTES] = challenge[REQUEST]
            .try_into()
            .map_err(|_| "invalid_provider_call_challenge")?;
        self.validate_request(request)?;
        if !bool::from(challenge[RECORD].ct_eq(&self.expected))
            || !bool::from(challenge[DEPLOYMENT].ct_eq(&self.deployment))
            || challenge[NONCE] == [0; 32]
        {
            return Err("provider_call_selection");
        }
        if bool::from(seed.as_ref().ct_eq(&[0; 32])) {
            return Err("invalid_provider_call_key");
        }
        let signer = Ed25519KeyPair::from_seed_unchecked(seed.as_ref())
            .map_err(|_| "invalid_provider_call_key")?;
        drop(seed);
        if !bool::from(signer.public_key().as_ref().ct_eq(&challenge[CALLER])) {
            return Err("provider_call_identity");
        }
        let signed = signer.sign(&proof_message(challenge));
        let mut proof = Zeroizing::new([0; 64]);
        proof.copy_from_slice(signed.as_ref());
        Ok(proof)
    }
}

fn proof_message(
    challenge: &[u8; CALL_CHALLENGE_BYTES],
) -> [u8; PROOF_DOMAIN.len() + CALL_CHALLENGE_BYTES] {
    let mut message = [0; PROOF_DOMAIN.len() + CALL_CHALLENGE_BYTES];
    message[..PROOF_DOMAIN.len()].copy_from_slice(PROOF_DOMAIN);
    message[PROOF_DOMAIN.len()..].copy_from_slice(challenge);
    message
}
