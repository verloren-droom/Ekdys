//! Independently selected device key authorizes one exact TLS certificate.
//! Public proofs never confer Host permissions or global freshness authority.
use ekdys_core::encoding::{encode_hex, parse_hex};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Serialize;

const DOMAIN: &[u8] = b"Ekdys peer device certificate\0\x01";

/// Public, verified certificate binding; contains no device private key.
#[derive(Clone)]
pub struct DeviceBinding {
    pub(crate) key: [u8; 32],
    pub(crate) revision: u64,
    pub(crate) certificate: [u8; 32],
    #[cfg(unix)]
    pub(crate) proof: [u8; 64],
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceDetails {
    pub public_key: String,
    pub certificate_revision: String,
}
impl DeviceBinding {
    pub fn validate_reference(public_key: &str, revision: &str) -> Result<(), &'static str> {
        Self::reference(public_key, revision).map(|_| ())
    }
    /// Public expectations are independent input, never learned from a proof.
    pub fn new(
        public_key: &str,
        revision: &str,
        certificate_sha256: &str,
        proof: &[u8; 64],
    ) -> Result<Self, &'static str> {
        let (key, revision) = Self::reference(public_key, revision)?;
        let certificate = parse_hex(certificate_sha256).ok_or("peer_reference_invalid")?;
        Self::verify(key, revision, certificate, *proof)
    }
    pub(crate) fn reference(key: &str, revision: &str) -> Result<([u8; 32], u64), &'static str> {
        let key = parse_hex(key)
            .filter(|k| *k != [0; 32])
            .ok_or("peer_device_reference_invalid")?;
        let number = revision
            .parse::<u64>()
            .ok()
            .filter(|n| *n != 0 && n.to_string() == revision)
            .ok_or("peer_device_reference_invalid")?;
        Ok((key, number))
    }
    pub(crate) fn verify(
        key: [u8; 32],
        revision: u64,
        certificate: [u8; 32],
        proof: [u8; 64],
    ) -> Result<Self, &'static str> {
        if key == [0; 32] || revision == 0 {
            return Err("peer_device_reference_invalid");
        }
        let mut message = Vec::with_capacity(DOMAIN.len() + 72);
        message.extend_from_slice(DOMAIN);
        message.extend_from_slice(&key);
        message.extend_from_slice(&revision.to_be_bytes());
        message.extend_from_slice(&certificate);
        UnparsedPublicKey::new(&ED25519, key)
            .verify(&message, &proof)
            .map_err(|_| "peer_device_proof_invalid")?;
        Ok(Self {
            key,
            revision,
            certificate,
            #[cfg(unix)]
            proof,
        })
    }
    pub fn details(&self) -> DeviceDetails {
        DeviceDetails {
            public_key: encode_hex(&self.key),
            certificate_revision: self.revision.to_string(),
        }
    }
    pub(crate) fn matches(&self, peer: &str) -> Result<(), &'static str> {
        if parse_hex(peer) != Some(self.certificate) {
            return Err("peer_device_certificate_mismatch");
        }
        Ok(())
    }
    #[cfg(unix)]
    pub(crate) fn successor(&self, next: Option<&Self>) -> Result<(), &'static str> {
        let next = next.ok_or("peer_device_required")?;
        if next.key != self.key {
            return Err("peer_device_mismatch");
        }
        if next.revision < self.revision
            || (next.revision == self.revision && next.certificate != self.certificate)
        {
            return Err("peer_device_rollback");
        }
        Ok(())
    }
}
