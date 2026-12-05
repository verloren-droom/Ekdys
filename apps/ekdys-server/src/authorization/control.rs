//! One startup proof for the administrator from the verified configuration.

use crate::encoding::{SignatureProof, encode_hex, parse_hex, valid_identity_id};
use ekdys_core::parse_json;
use ring::{
    rand::{SecureRandom, SystemRandom},
    signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey},
};
use serde::Deserialize;

const CONTROL_DOMAIN: &[u8] = b"Ekdys control authentication\0";
pub const MAX_CONTROL_REQUEST_BYTES: usize = 512;

/// Public administrator bindings; only verified bootstrap parsing constructs it.
pub struct ControlIdentity {
    id: String,
    public_key: [u8; 32],
    configuration_hash: [u8; 32],
}

impl ControlIdentity {
    pub(crate) fn from_configuration(
        id: String,
        public_key: [u8; 32],
        configuration_hash: [u8; 32],
    ) -> Self {
        Self {
            id,
            public_key,
            configuration_hash,
        }
    }

    pub(crate) fn same_administrator(&self, other: &Self) -> bool {
        self.id == other.id && self.public_key == other.public_key
    }
}

/// Own one fresh challenge. Verification consumes it on success and failure.
pub struct ControlChallenge {
    identity: ControlIdentity,
    nonce: [u8; 32],
}

impl ControlChallenge {
    pub fn new(identity: ControlIdentity) -> Result<Self, &'static str> {
        let mut nonce = [0; 32];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| "control_random_unavailable")?;
        Ok(Self { identity, nonce })
    }

    pub fn request_json(&self) -> String {
        serde_json::json!({
            "administrator": self.identity.id,
            "nonce": encode_hex(&self.nonce),
            "configurationHash": encode_hex(&self.identity.configuration_hash),
        })
        .to_string()
    }

    pub fn verify(self, proof: &str) -> Result<ControlIdentity, &'static str> {
        let signature: [u8; 64] = parse_hex(proof).ok_or("invalid_control_proof")?;
        let message = control_message(
            &self.identity.id,
            &self.nonce,
            &self.identity.configuration_hash,
        );
        UnparsedPublicKey::new(&ED25519, self.identity.public_key.as_slice())
            .verify(&message, &signature)
            .map_err(|_| "control_authentication_failed")?;
        Ok(self.identity)
    }
}

/// A bounded, validated public signing request; this is not an identity proof.
pub struct ControlRequest {
    administrator: String,
    nonce: [u8; 32],
    configuration_hash: [u8; 32],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EncodedRequest {
    administrator: String,
    nonce: String,
    configuration_hash: String,
}

impl ControlRequest {
    pub fn from_json(raw: &str) -> Result<Self, &'static str> {
        if raw.len() > MAX_CONTROL_REQUEST_BYTES {
            return Err("invalid_control_request");
        }
        let request: EncodedRequest =
            serde_json::from_value(parse_json(raw).map_err(|_| "invalid_control_request")?)
                .map_err(|_| "invalid_control_request")?;
        if !valid_administrator_id(&request.administrator) {
            return Err("invalid_control_request");
        }
        Ok(Self {
            administrator: request.administrator,
            nonce: parse_hex(&request.nonce).ok_or("invalid_control_request")?,
            configuration_hash: parse_hex(&request.configuration_hash)
                .ok_or("invalid_control_request")?,
        })
    }
}

/// Sign public challenge material with a seed owned and protected by the caller.
pub fn sign_control(seed: &[u8; 32], request: &str) -> Result<SignatureProof, &'static str> {
    let request = ControlRequest::from_json(request)?;
    let pair = Ed25519KeyPair::from_seed_unchecked(seed).map_err(|_| "control_signing_failed")?;
    let message = control_message(
        &request.administrator,
        &request.nonce,
        &request.configuration_hash,
    );
    Ok(SignatureProof {
        public_key: encode_hex(pair.public_key().as_ref()),
        signature: encode_hex(pair.sign(&message).as_ref()),
    })
}

pub(crate) fn valid_administrator_id(value: &str) -> bool {
    valid_identity_id(value, "administrator:")
}

fn control_message(
    administrator: &str,
    nonce: &[u8; 32],
    configuration_hash: &[u8; 32],
) -> Vec<u8> {
    let mut message = Vec::with_capacity(CONTROL_DOMAIN.len() + 65 + administrator.len());
    message.extend_from_slice(CONTROL_DOMAIN);
    message.extend_from_slice(nonce);
    message.extend_from_slice(configuration_hash);
    // Both construction paths validate the ASCII ID and its 64-byte bound.
    message.push(administrator.len() as u8);
    message.extend_from_slice(administrator.as_bytes());
    message
}

#[cfg(test)]
mod tests;
