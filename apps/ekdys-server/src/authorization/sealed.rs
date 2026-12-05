//! Bounded confidential administrator policy, separate from user consent.
//!
//! Every seal derives an independent subkey from a fresh random salt. It never
//! imports the process-local record key or resets its nonce sequence on restart.
use ekdys_private::envelope::ConfidentialKey;

use crate::{
    authorization::policy::{
        AuthorizationPolicy, MAX_CAPABILITIES, MAX_PACKAGES, PackagePolicy, PolicyMode,
    },
    encoding::encode_hex,
};
use ekdys_core::{Capability, valid_plugin_id};
use zeroize::Zeroizing;

const DOMAIN: &[u8] = b"Ekdys confidential administrator authorization\0\x01";
const PLAINTEXT_BYTES: usize = 1024;
const SALT_BYTES: usize = 32;
const TAG_BYTES: usize = 16;
const MAX_ID_BYTES: usize = 128;
pub(crate) const ENVELOPE_BYTES: usize = SALT_BYTES + PLAINTEXT_BYTES + TAG_BYTES;

/// An externally supplied authorization key. It is never cloned, displayed,
/// serialized, or shared with a worker, package or network client.
pub struct AuthorizationKey {
    key: ConfidentialKey,
}

impl AuthorizationKey {
    pub fn new(bytes: Zeroizing<[u8; 32]>) -> Self {
        Self {
            key: ConfidentialKey::new(bytes),
        }
    }

    /// Check key separation without exporting or retaining another key copy.
    pub(crate) fn matches_key(&self, candidate: &[u8; 32]) -> bool {
        self.key.matches_key(candidate)
    }

    /// Seal one explicit plaintext policy. A fresh salt is consumed for every
    /// attempt; no failed candidate, publication or response is retried here.
    pub fn seal(
        &self,
        policy: &AuthorizationPolicy,
        binding: &[u8; 32],
        revision: u64,
    ) -> Result<String, &'static str> {
        let mut plaintext = encode_policy(policy, revision)?;
        let mut envelope = [0; ENVELOPE_BYTES];
        self.seal_payload(DOMAIN, binding, &mut *plaintext, &mut envelope)?;
        Ok(encode_hex(&envelope))
    }

    /// Internal bounded AEAD primitive shared by independently versioned
    /// administrator policy and runtime state. Callers own zeroizing plaintext
    /// and fixed-size envelopes; each purpose supplies a distinct domain.
    pub(crate) fn seal_payload(
        &self,
        domain: &[u8],
        binding: &[u8; 32],
        plaintext: &mut [u8],
        envelope: &mut [u8],
    ) -> Result<(), &'static str> {
        self.key
            .seal_payload(domain, binding, plaintext, envelope)
            .map_err(|_| "authorization_encryption_failed")
    }

    /// Fully authenticate before parsing any capability or package metadata.
    pub fn open(
        &self,
        policy: &AuthorizationPolicy,
        binding: &[u8; 32],
    ) -> Result<AuthorizationPolicy, &'static str> {
        self.open_revision(policy, binding)
            .map(|(policy, _)| policy)
    }

    pub(crate) fn open_revision(
        &self,
        policy: &AuthorizationPolicy,
        binding: &[u8; 32],
    ) -> Result<(AuthorizationPolicy, u64), &'static str> {
        let PolicyMode::Sealed(envelope) = &policy.mode else {
            return Err("invalid_authorization_policy");
        };
        // Authentication may change bytes even on failure. All temporary bytes
        // stay zeroizing; the only retained plaintext is the validated policy.
        let mut plaintext = Zeroizing::new([0; PLAINTEXT_BYTES + TAG_BYTES]);
        let authenticated =
            self.open_payload(DOMAIN, binding, envelope.as_ref(), &mut *plaintext)?;
        decode_policy(authenticated)
    }

    pub(crate) fn open_payload<'a>(
        &self,
        domain: &[u8],
        binding: &[u8; 32],
        envelope: &[u8],
        plaintext: &'a mut [u8],
    ) -> Result<&'a [u8], &'static str> {
        self.key
            .open_payload(domain, binding, envelope, plaintext)
            .map_err(|_| "authorization_integrity")
    }
}

fn encode_policy(
    policy: &AuthorizationPolicy,
    revision: u64,
) -> Result<Zeroizing<[u8; PLAINTEXT_BYTES]>, &'static str> {
    let PolicyMode::Open(packages) = &policy.mode else {
        return Err("invalid_authorization_policy");
    };
    if revision == 0 {
        return Err("authorization_revision_invalid");
    }
    // Policies are privately constructed with these invariants. Keep the wire
    // budget explicit before writing the fixed buffer, without truncating IDs.
    if packages.len() > MAX_PACKAGES
        || packages.iter().any(|package| {
            package.id.len() > MAX_ID_BYTES || package.capabilities.len() > MAX_CAPABILITIES
        })
    {
        return Err("invalid_authorization_policy");
    }
    let mut bytes = Zeroizing::new([0; PLAINTEXT_BYTES]);
    bytes[0] = 1;
    bytes[1..9].copy_from_slice(&revision.to_be_bytes());
    bytes[9] = packages.len() as u8;
    let mut offset = 10;
    for package in packages {
        bytes[offset] = package.id.len() as u8;
        offset += 1;
        bytes[offset..offset + package.id.len()].copy_from_slice(package.id.as_bytes());
        offset += package.id.len();
        bytes[offset..offset + 32].copy_from_slice(&package.package_hash);
        offset += 32;
        bytes[offset] = package.capabilities.len() as u8;
        offset += 1;
        for capability in &package.capabilities {
            bytes[offset] = encode_capability(*capability)?;
            offset += 1;
        }
    }
    Ok(bytes)
}

fn decode_policy(bytes: &[u8]) -> Result<(AuthorizationPolicy, u64), &'static str> {
    if bytes.len() != PLAINTEXT_BYTES || bytes[0] != 1 {
        return Err("invalid_authorization_policy");
    }
    let revision = u64::from_be_bytes(
        bytes[1..9]
            .try_into()
            .map_err(|_| "invalid_authorization_policy")?,
    );
    if revision == 0 {
        return Err("authorization_revision_invalid");
    }
    let count = usize::from(bytes[9]);
    if count > MAX_PACKAGES {
        return Err("invalid_authorization_policy");
    }
    let mut packages: Vec<PackagePolicy> = Vec::with_capacity(count);
    let mut reader = PolicyReader { bytes, offset: 10 };
    for _ in 0..count {
        let length = usize::from(reader.byte()?);
        if length == 0 || length > MAX_ID_BYTES {
            return Err("invalid_authorization_policy");
        }
        let id = std::str::from_utf8(reader.take(length)?)
            .map_err(|_| "invalid_authorization_policy")?;
        if !valid_plugin_id(id) {
            return Err("invalid_authorization_policy");
        }
        let package_hash = reader
            .take(32)?
            .try_into()
            .map_err(|_| "invalid_authorization_policy")?;
        let count = usize::from(reader.byte()?);
        if count > MAX_CAPABILITIES
            || packages
                .iter()
                .any(|previous| previous.id == id || previous.package_hash == package_hash)
        {
            return Err("invalid_authorization_policy");
        }
        let mut capabilities = Vec::with_capacity(count);
        for _ in 0..count {
            let capability = decode_capability(reader.byte()?)?;
            if capabilities.contains(&capability) {
                return Err("invalid_authorization_policy");
            }
            capabilities.push(capability);
        }
        packages.push(PackagePolicy {
            id: id.to_owned(),
            package_hash,
            capabilities,
        });
    }
    if bytes[reader.offset..].iter().any(|byte| *byte != 0) {
        return Err("invalid_authorization_policy");
    }
    Ok((
        AuthorizationPolicy {
            mode: PolicyMode::Open(packages),
        },
        revision,
    ))
}

struct PolicyReader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> PolicyReader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], &'static str> {
        let end = self
            .offset
            .checked_add(length)
            .ok_or("invalid_authorization_policy")?;
        let field = self
            .bytes
            .get(self.offset..end)
            .ok_or("invalid_authorization_policy")?;
        self.offset = end;
        Ok(field)
    }

    fn byte(&mut self) -> Result<u8, &'static str> {
        Ok(self.take(1)?[0])
    }
}

fn encode_capability(capability: Capability) -> Result<u8, &'static str> {
    Ok(match capability {
        Capability::Echo => 0,
        Capability::Status => 1,
        Capability::AppHandle => 2,
        Capability::EventSubscribe => 3,
        Capability::EventRead => 4,
        Capability::AppInvoke => 5,
        Capability::RecordRead => 6,
        Capability::RecordWrite => 7,
        Capability::StorageRead => 8,
        Capability::StorageWrite => 9,
        Capability::MediaDecode
        | Capability::ClipboardRead
        | Capability::ClipboardWrite
        | Capability::PeerConnect
        | Capability::PeerListen
        | Capability::CameraCapture
        | Capability::MicrophoneRecord
        | Capability::BluetoothScan
        | Capability::NfcRead
        | Capability::HapticsPulse
        | Capability::LocationApproximate
        | Capability::HttpsRequest
        | Capability::NotificationShow
        | Capability::AccountInvoke => {
            return Err("invalid_authorization_policy");
        }
    })
}

fn decode_capability(value: u8) -> Result<Capability, &'static str> {
    match value {
        0 => Ok(Capability::Echo),
        1 => Ok(Capability::Status),
        2 => Ok(Capability::AppHandle),
        3 => Ok(Capability::EventSubscribe),
        4 => Ok(Capability::EventRead),
        5 => Ok(Capability::AppInvoke),
        6 => Ok(Capability::RecordRead),
        7 => Ok(Capability::RecordWrite),
        8 => Ok(Capability::StorageRead),
        9 => Ok(Capability::StorageWrite),
        _ => Err("invalid_authorization_policy"),
    }
}

#[cfg(test)]
mod tests;
