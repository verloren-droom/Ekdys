use ekdys_core::{
    encoding::{encode_hex, parse_hex},
    parse_json, version_parts,
};
use ring::{
    digest::{SHA256, digest},
    signature::{ED25519, UnparsedPublicKey},
};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const TARGET: &str = env!("EKDYS_UPDATE_TARGET");
pub const FLAVOR: &str = if cfg!(feature = "sqlcipher") {
    "sqlcipher"
} else {
    "reference"
};
pub const NAMES: [&str; 4] = [
    "ekdys-cli",
    "ekdys-server",
    "ekdys-worker",
    "ekdys-key-provider",
];
pub const MAX_RELEASE_BYTES: usize = 4096;
pub const MAX_FILE_BYTES: usize = 64 * 1024 * 1024;
pub(crate) const DOMAIN: &[u8] = b"Ekdys native release\0\x01";
const INVALID: &str = "update_release_invalid";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    format: u8,
    version: String,
    sequence: u64,
    target: String,
    source_revision: String,
    flavor: String,
    issued_at: u64,
    expires_at: u64,
    files: Vec<Artifact>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub name: String,
    pub bytes: usize,
    pub sha256: String,
}
/// Only the installation backend retains the authenticated bytes for publication.
pub struct Release {
    record: Record,
    #[cfg(unix)]
    raw: Vec<u8>,
    #[cfg(unix)]
    signature: String,
    hash: String,
    until: Option<Instant>,
}
impl Release {
    pub fn verify(
        raw: &[u8],
        signature: &str,
        public_key: &str,
        fresh: bool,
    ) -> Result<Self, &'static str> {
        if raw.is_empty() || raw.len() > MAX_RELEASE_BYTES {
            return Err(INVALID);
        }
        let key: [u8; 32] = parse_hex(public_key)
            .filter(|k| *k != [0; 32])
            .ok_or("update_key_invalid")?;
        let sig: [u8; 64] = parse_hex(signature).ok_or("update_signature_invalid")?;
        let mut message = Vec::with_capacity(DOMAIN.len() + 8 + raw.len());
        message.extend_from_slice(DOMAIN);
        message.extend_from_slice(&(raw.len() as u64).to_be_bytes());
        message.extend_from_slice(raw);
        UnparsedPublicKey::new(&ED25519, key)
            .verify(&message, &sig)
            .map_err(|_| "update_signature_invalid")?;
        let text = std::str::from_utf8(raw).map_err(|_| INVALID)?;
        let record: Record =
            serde_json::from_value(parse_json(text).map_err(|_| INVALID)?).map_err(|_| INVALID)?;
        if record.format != 1
            || version_parts(&record.version).is_none()
            || record.sequence == 0
            || record.target != TARGET
            || record.flavor != FLAVOR
            || (record.source_revision != "working-tree"
                && parse_hex::<20>(&record.source_revision).is_none())
            || record.expires_at <= record.issued_at
            || record.expires_at - record.issued_at > 31_536_000
            || record.files.len() != 4
        {
            return Err(INVALID);
        }
        let mut total = 0usize;
        for name in NAMES {
            let mut matches = record.files.iter().filter(|f| f.name == name);
            let f = matches.next().ok_or(INVALID)?;
            if matches.next().is_some()
                || f.bytes == 0
                || f.bytes > MAX_FILE_BYTES
                || parse_hex::<32>(&f.sha256).is_none()
            {
                return Err(INVALID);
            }
            total = total
                .checked_add(f.bytes)
                .filter(|v| *v <= 128 * 1024 * 1024)
                .ok_or(INVALID)?;
        }
        let mut release = Self {
            record,
            #[cfg(unix)]
            raw: raw.to_vec(),
            #[cfg(unix)]
            signature: signature.into(),
            hash: encode_hex(digest(&SHA256, raw).as_ref()),
            until: None,
        };
        if fresh {
            let wall = epoch()?;
            release.until = Some(
                Instant::now()
                    .checked_add(Duration::from_secs(
                        release
                            .record
                            .expires_at
                            .checked_sub(wall)
                            .ok_or("update_release_expired")?,
                    ))
                    .ok_or(INVALID)?,
            );
            release.require_fresh()?;
        }
        Ok(release)
    }
    pub fn hash(&self) -> &str {
        &self.hash
    }
    pub fn sequence(&self) -> u64 {
        self.record.sequence
    }
    pub fn version(&self) -> &str {
        &self.record.version
    }
    pub fn files(&self) -> &[Artifact] {
        &self.record.files
    }
    pub fn require_fresh(&self) -> Result<(), &'static str> {
        let now = epoch()?;
        if self.until.is_none_or(|u| Instant::now() >= u)
            || now < self.record.issued_at
            || now >= self.record.expires_at
        {
            Err("update_release_expired")
        } else {
            Ok(())
        }
    }
    #[cfg(unix)]
    pub(crate) fn raw(&self) -> &[u8] {
        &self.raw
    }
    #[cfg(unix)]
    pub(crate) fn signature(&self) -> &[u8] {
        self.signature.as_bytes()
    }
    #[cfg(any(unix, test))]
    pub(crate) fn require_newer(&self, current: Option<&Self>) -> Result<bool, &'static str> {
        if let Some(current) = current {
            if self.sequence() < current.sequence()
                || version_parts(self.version()) < version_parts(current.version())
                || self.sequence() == current.sequence() && self.hash() != current.hash()
            {
                return Err("update_rollback_rejected");
            }
            Ok(self.hash() != current.hash())
        } else {
            Ok(true)
        }
    }
}
fn epoch() -> Result<u64, &'static str> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| "update_clock_invalid")
}
#[cfg(any(unix, test))]
pub(crate) fn matches(bytes: &[u8], file: &Artifact) -> bool {
    bytes.len() == file.bytes && encode_hex(digest(&SHA256, bytes).as_ref()) == file.sha256
}
#[cfg(test)]
pub(crate) mod tests;
