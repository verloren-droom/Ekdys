//! One-shot startup key handoff from a trusted pipe controller.
//!
//! An independently pinned signing key authenticates a response for one fresh
//! challenge. The controller owns access policy, secure key custody and the
//! independent current hash; this boundary does not establish those authorities,
//! retain a key, grant Host permission or revoke loaded secrets.

use crate::{authorization::sealed::AuthorizationKey, encoding::parse_hex};
#[cfg(any(unix, test))]
use ring::signature::Ed25519KeyPair;
use ring::{
    digest::{SHA256, digest},
    rand::{SecureRandom, SystemRandom},
    signature::{ED25519, UnparsedPublicKey},
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub const REQUEST_BYTES: usize = 112;
pub const RESPONSE_BYTES: usize = 192;
const REQUEST_MAGIC: &[u8; 8] = b"EKDYSREQ";
#[cfg(any(unix, test))]
const REQUEST_RESERVED: std::ops::Range<usize> = 9..16;
const REQUEST_HASH: std::ops::Range<usize> = 16..48;
const REQUEST_BINDING: std::ops::Range<usize> = 48..80;
const REQUEST_NONCE: std::ops::Range<usize> = 80..REQUEST_BYTES;
const MAGIC: &[u8; 8] = b"EKDYSKEY";
const RESPONSE_DOMAIN: &[u8] = b"ekdys-startup-provider-response\0";
const PURPOSE: usize = 8;
const STATUS: usize = 9;
const RESERVED: std::ops::Range<usize> = 10..16;
const DEPLOYMENT: std::ops::Range<usize> = 16..32;
const HASH: std::ops::Range<usize> = 32..64;
const KEY: std::ops::Range<usize> = 64..96;
const NONCE: std::ops::Range<usize> = 96..128;
const SIGNED_BYTES: usize = 128;
const SIGNATURE: std::ops::Range<usize> = SIGNED_BYTES..RESPONSE_BYTES;

/// Public provider trust, supplied independently of a protected snapshot.
#[derive(Clone, Copy)]
pub struct StartupProviderTrust([u8; 32]);

impl StartupProviderTrust {
    pub fn from_hex(public_key: &str) -> Result<Self, &'static str> {
        parse_hex(public_key)
            .filter(|value| *value != [0; 32])
            .map(Self)
            .ok_or("invalid_startup_provider_key")
    }
}

/// A request's explicit use. None of these values authorizes another use.
#[derive(Clone, Copy, Eq, PartialEq)]
#[repr(u8)]
pub enum StartupKeyPurpose {
    Startup = 1,
    Storage = 2,
    StateRecovery = 3,
    Maintenance = 4,
    Recovery = 5,
}

/// An authenticated, explicitly selected refusal. These values describe the
/// provider's policy, not the operating system's key-custody state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum ProviderRefusal {
    Locked = 2,
    Missing = 3,
    Unavailable = 4,
}

impl ProviderRefusal {
    pub fn parse(status: &str) -> Result<Self, &'static str> {
        match status {
            "locked" => Ok(Self::Locked),
            "missing" => Ok(Self::Missing),
            "unavailable" => Ok(Self::Unavailable),
            _ => Err("invalid_provider_record_status"),
        }
    }
}

#[cfg(any(unix, test))]
enum ProviderResponse<'a> {
    Ready(&'a [u8; 32]),
    Refusal(ProviderRefusal),
}

/// Public request metadata; no supplied key or provider response is retained.
pub struct StartupKeyRequest {
    purpose: StartupKeyPurpose,
    expected_hash: [u8; 32],
    deployment_binding: [u8; 32],
    trust: StartupProviderTrust,
    nonce: [u8; 32],
}

/// An untrusted public selection. The provider's authenticated record must
/// approve its purpose, deployment binding and pin before signing a response.
#[cfg(any(unix, test))]
pub(crate) struct StartupKeyQuery {
    pub(crate) purpose: StartupKeyPurpose,
    pub(crate) expected_hash: [u8; 32],
    pub(crate) deployment_binding: [u8; 32],
    pub(crate) nonce: [u8; 32],
}

#[cfg(any(unix, test))]
impl StartupKeyQuery {
    pub(crate) fn parse(bytes: &[u8; REQUEST_BYTES]) -> Result<Self, &'static str> {
        let purpose = match bytes[PURPOSE] {
            1 => StartupKeyPurpose::Startup,
            2 => StartupKeyPurpose::Storage,
            3 => StartupKeyPurpose::StateRecovery,
            4 => StartupKeyPurpose::Maintenance,
            5 => StartupKeyPurpose::Recovery,
            _ => return Err("invalid_startup_provider_request"),
        };
        if &bytes[..REQUEST_MAGIC.len()] != REQUEST_MAGIC || bytes[REQUEST_RESERVED] != [0; 7] {
            return Err("invalid_startup_provider_request");
        }
        let mut expected_hash = [0; 32];
        expected_hash.copy_from_slice(&bytes[REQUEST_HASH]);
        let mut deployment_binding = [0; 32];
        deployment_binding.copy_from_slice(&bytes[REQUEST_BINDING]);
        let mut nonce = [0; 32];
        nonce.copy_from_slice(&bytes[REQUEST_NONCE]);
        Ok(Self {
            purpose,
            expected_hash,
            deployment_binding,
            nonce,
        })
    }

    /// Only the provider record owner calls this after authenticating its
    /// independent selection and approving this query. It does not confer a
    /// caller identity or authenticate the query by itself.
    pub(crate) fn response(
        &self,
        deployment: &[u8; 16],
        seed: &[u8; 32],
        root: &[u8; 32],
    ) -> Result<Zeroizing<[u8; RESPONSE_BYTES]>, &'static str> {
        self.sign_response(deployment, seed, ProviderResponse::Ready(root))
    }

    /// The same authenticated request policy is required for a refusal. An
    /// unreadable record or unavailable master cannot authenticate its signer.
    pub(crate) fn refusal(
        &self,
        deployment: &[u8; 16],
        seed: &[u8; 32],
        refusal: ProviderRefusal,
    ) -> Result<Zeroizing<[u8; RESPONSE_BYTES]>, &'static str> {
        self.sign_response(deployment, seed, ProviderResponse::Refusal(refusal))
    }

    fn sign_response(
        &self,
        deployment: &[u8; 16],
        seed: &[u8; 32],
        decision: ProviderResponse<'_>,
    ) -> Result<Zeroizing<[u8; RESPONSE_BYTES]>, &'static str> {
        let pair = Ed25519KeyPair::from_seed_unchecked(seed)
            .map_err(|_| "startup_provider_signing_failed")?;
        let mut response = Zeroizing::new([0; RESPONSE_BYTES]);
        response[..MAGIC.len()].copy_from_slice(MAGIC);
        response[PURPOSE] = self.purpose as u8;
        response[DEPLOYMENT].copy_from_slice(deployment);
        match decision {
            ProviderResponse::Ready(root) => {
                response[STATUS] = 1;
                response[HASH].copy_from_slice(&self.expected_hash);
                response[KEY].copy_from_slice(root);
            }
            ProviderResponse::Refusal(refusal) => response[STATUS] = refusal as u8,
        }
        response[NONCE].copy_from_slice(&self.nonce);
        let mut message = Zeroizing::new([0; RESPONSE_DOMAIN.len() + SIGNED_BYTES]);
        message[..RESPONSE_DOMAIN.len()].copy_from_slice(RESPONSE_DOMAIN);
        message[RESPONSE_DOMAIN.len()..].copy_from_slice(&response[..SIGNED_BYTES]);
        response[SIGNATURE].copy_from_slice(pair.sign(&message[..]).as_ref());
        Ok(response)
    }
}

/// Shared deployment binding for protected snapshots and their pipe handoff.
pub(crate) fn deployment_binding(deployment_id: &str) -> Result<[u8; 32], &'static str> {
    let id: [u8; 16] = parse_hex(deployment_id)
        .filter(|value| *value != [0; 16])
        .ok_or("invalid_startup_credentials_deployment")?;
    Ok(bind_deployment(&id))
}

pub(crate) fn bind_deployment(deployment_id: &[u8]) -> [u8; 32] {
    let mut binding = [0; 32];
    binding.copy_from_slice(digest(&SHA256, deployment_id).as_ref());
    binding
}

impl StartupKeyRequest {
    pub fn from_hex(
        purpose: StartupKeyPurpose,
        expected_hash: &str,
        deployment_id: &str,
        trust: StartupProviderTrust,
    ) -> Result<Self, &'static str> {
        Self::new(
            purpose,
            parse_hex(expected_hash).ok_or("invalid_startup_credentials_hash")?,
            deployment_binding(deployment_id)?,
            trust,
        )
    }

    fn new(
        purpose: StartupKeyPurpose,
        expected_hash: [u8; 32],
        deployment_binding: [u8; 32],
        trust: StartupProviderTrust,
    ) -> Result<Self, &'static str> {
        let mut nonce = [0; 32];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| "startup_provider_random")?;
        Ok(Self {
            purpose,
            expected_hash,
            deployment_binding,
            trust,
            nonce,
        })
    }

    /// Reuse the original authenticated startup selection without retaining
    /// another deployment identifier or accepting a runtime selection change.
    #[cfg(any(test, all(feature = "sqlcipher", unix)))]
    pub(crate) fn for_storage(
        expected_hash: [u8; 32],
        deployment_binding: [u8; 32],
        trust: StartupProviderTrust,
    ) -> Result<Self, &'static str> {
        Self::new(
            StartupKeyPurpose::Storage,
            expected_hash,
            deployment_binding,
            trust,
        )
    }

    /// One canonical public request, including the original independent
    /// selection and a fresh challenge. This contains no supplied root.
    pub fn encode(&self) -> [u8; REQUEST_BYTES] {
        let mut bytes = [0; REQUEST_BYTES];
        bytes[..REQUEST_MAGIC.len()].copy_from_slice(REQUEST_MAGIC);
        bytes[PURPOSE] = self.purpose as u8;
        bytes[REQUEST_HASH].copy_from_slice(&self.expected_hash);
        bytes[REQUEST_BINDING].copy_from_slice(&self.deployment_binding);
        bytes[REQUEST_NONCE].copy_from_slice(&self.nonce);
        bytes
    }

    /// The canonical public pipe request, encoded as lowercase hexadecimal.
    pub fn to_hex(&self) -> String {
        crate::encoding::encode_hex(&self.encode())
    }

    /// Consume one exact response. The original fixed buffer is erased on all
    /// returns; a successful key moves directly to the original credential owner.
    pub fn accept(
        self,
        response: Zeroizing<[u8; RESPONSE_BYTES]>,
    ) -> Result<AuthorizationKey, &'static str> {
        if &response[..MAGIC.len()] != MAGIC
            || response[RESERVED] != [0; 6]
            || !(1..=4).contains(&response[STATUS])
            || !(1..=5).contains(&response[PURPOSE])
        {
            return Err("invalid_startup_provider_response");
        }
        if !bool::from(response[NONCE].ct_eq(&self.nonce)) {
            return Err("startup_provider_challenge");
        }
        // The signed body includes a secret root. Reserve its whole bounded
        // message before copying, and erase it on successful and failed verify.
        let mut message = Zeroizing::new([0; RESPONSE_DOMAIN.len() + SIGNED_BYTES]);
        message[..RESPONSE_DOMAIN.len()].copy_from_slice(RESPONSE_DOMAIN);
        message[RESPONSE_DOMAIN.len()..].copy_from_slice(&response[..SIGNED_BYTES]);
        UnparsedPublicKey::new(&ED25519, self.trust.0)
            .verify(&message[..], &response[SIGNATURE])
            .map_err(|_| "startup_provider_signature")?;
        drop(message);
        if response[PURPOSE] != self.purpose as u8 {
            return Err("startup_provider_purpose");
        }
        let deployment = &response[DEPLOYMENT];
        if deployment == [0; 16]
            || !bool::from(bind_deployment(deployment).ct_eq(&self.deployment_binding))
        {
            return Err("startup_provider_deployment");
        }
        if response[STATUS] != 1 {
            if response[HASH] != [0; 32] || response[KEY] != [0; 32] {
                return Err("invalid_startup_provider_response");
            }
            return Err(match response[STATUS] {
                2 => "startup_provider_locked",
                3 => "startup_provider_missing",
                4 => "startup_provider_unavailable",
                _ => unreachable!("provider status was validated"),
            });
        }
        if !bool::from(response[HASH].ct_eq(&self.expected_hash)) {
            return Err("startup_provider_mismatch");
        }
        if bool::from(response[KEY].ct_eq(&[0; 32])) {
            return Err("startup_provider_key_invalid");
        }
        let mut key = Zeroizing::new([0; 32]);
        key.copy_from_slice(&response[KEY]);
        Ok(AuthorizationKey::new(key))
    }
}

#[cfg(test)]
mod tests;
