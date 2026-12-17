//! Publisher authentication bound to an independently selected current record.
//! Offline signatures never discover freshness or replace exact admission.
use crate::Package;
use ekdys_core::{
    encoding::{encode_hex, parse_hex},
    parse_json, valid_plugin_id, version_parts,
};
use ring::{
    digest::{SHA256, digest},
    signature::{ED25519, UnparsedPublicKey},
};
use serde::Deserialize;
use std::{
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const MAX_RELEASE_BYTES: usize = 4096;
const DOMAIN: &[u8] = b"Ekdys plugin release\0\x01";
const INVALID: &str = "package_release_invalid";

/// Supplied by the trusted control plane, never by the release being checked.
pub struct ReleaseSelection {
    public_key: [u8; 32],
    hash: [u8; 32],
    sequence: u64,
}
impl ReleaseSelection {
    pub fn new(public_key: &str, record_hash: &str, sequence: &str) -> Result<Self, &'static str> {
        let public_key = parse_hex(public_key)
            .filter(|key| *key != [0; 32])
            .ok_or("package_release_selection_invalid")?;
        let hash = parse_hex(record_hash).ok_or("package_release_selection_invalid")?;
        let parsed = sequence
            .parse::<u64>()
            .map_err(|_| "package_release_selection_invalid")?;
        if parsed == 0 || parsed.to_string() != sequence {
            return Err("package_release_selection_invalid");
        }
        Ok(Self {
            public_key,
            hash,
            sequence: parsed,
        })
    }

    /// Complete authentication precedes parsing. Caller retains original bytes;
    /// neither JSON reserialization nor file-provided keys participate in trust.
    pub fn verify(&self, raw: &str, signature: &str) -> Result<SelectedRelease, &'static str> {
        let started = Instant::now();
        let wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "package_release_clock_invalid")?;
        let mut release = self.verify_at(raw, signature, wall.as_secs(), started)?;
        release.until = started
            .checked_add(
                Duration::from_secs(release.expires_at)
                    .checked_sub(wall)
                    .ok_or("package_release_expired")?,
            )
            .ok_or(INVALID)?;
        release.require_current()?;
        Ok(release)
    }
    fn verify_at(
        &self,
        raw: &str,
        signature: &str,
        now: u64,
        started: Instant,
    ) -> Result<SelectedRelease, &'static str> {
        if raw.len() > MAX_RELEASE_BYTES {
            return Err(INVALID);
        }
        if digest(&SHA256, raw.as_bytes()).as_ref() != self.hash {
            return Err("package_release_reference_mismatch");
        }
        let signature: [u8; 64] =
            parse_hex(signature).ok_or("package_release_signature_invalid")?;
        let mut message = Vec::with_capacity(DOMAIN.len() + 8 + raw.len());
        message.extend_from_slice(DOMAIN);
        message.extend_from_slice(&(raw.len() as u64).to_be_bytes());
        message.extend_from_slice(raw.as_bytes());
        UnparsedPublicKey::new(&ED25519, self.public_key)
            .verify(&message, &signature)
            .map_err(|_| "package_release_signature_invalid")?;
        let value = parse_json(raw).map_err(|_| INVALID)?;
        if !value.is_object() {
            return Err(INVALID);
        }
        let record: Record = serde_json::from_value(value).map_err(|_| INVALID)?;
        if record.version != 1
            || !valid_plugin_id(&record.plugin_id)
            || record.target != "portable-js"
            || version_parts(&record.package_version).is_none()
            || record.sequence == 0
            || record.expires_at <= record.issued_at
            || record.expires_at - record.issued_at > 86400
        {
            return Err(INVALID);
        }
        if record.sequence != self.sequence {
            return Err("package_release_sequence_mismatch");
        }
        if now < record.issued_at || now >= record.expires_at {
            return Err("package_release_expired");
        }
        let Disposition::Active {
            archive_sha256,
            package_sha256,
        } = record.disposition
        else {
            return Err("package_release_revoked");
        };
        if parse_hex::<32>(&archive_sha256).is_none() || parse_hex::<32>(&package_sha256).is_none()
        {
            return Err(INVALID);
        }
        let until = started
            .checked_add(Duration::from_secs(record.expires_at - now))
            .ok_or(INVALID)?;
        Ok(SelectedRelease {
            plugin_id: record.plugin_id,
            package_version: record.package_version,
            archive_sha256,
            package_sha256,
            expires_at: record.expires_at,
            until,
            record_hash: encode_hex(&self.hash),
            sequence: self.sequence,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    version: u8,
    sequence: u64,
    issued_at: u64,
    expires_at: u64,
    plugin_id: String,
    package_version: String,
    target: String,
    disposition: Disposition,
}
#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "camelCase", deny_unknown_fields)]
enum Disposition {
    Active {
        #[serde(rename = "archiveSha256")]
        archive_sha256: String,
        #[serde(rename = "packageSha256")]
        package_sha256: String,
    },
    Revoked,
}

/// One authenticated active release. It grants no execution or Host permission.
pub struct SelectedRelease {
    plugin_id: String,
    package_version: String,
    archive_sha256: String,
    package_sha256: String,
    expires_at: u64,
    until: Instant,
    record_hash: String,
    sequence: u64,
}
impl SelectedRelease {
    pub fn require_current(&self) -> Result<(), &'static str> {
        if Instant::now() >= self.until || epoch()? >= self.expires_at {
            Err("package_release_expired")
        } else {
            Ok(())
        }
    }
    pub fn package_sha256(&self) -> &str {
        &self.package_sha256
    }
    pub fn origin(&self) -> crate::source::Origin {
        crate::source::Origin::SignedArchive {
            sha256: self.archive_sha256.clone(),
            release_sha256: self.record_hash.clone(),
            sequence: self.sequence,
        }
    }
    pub fn verify_package(&self, package: &Package) -> Result<(), &'static str> {
        self.require_current()?;
        package.require_selected_release(self)
    }
    /// Verify the selected release and both exact archive and package bytes.
    pub fn load_archive(
        &self,
        path: &Path,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Package, &'static str> {
        let current = || {
            check()?;
            self.require_current()
        };
        current()?;
        let package = Package::load_archive(path, &self.archive_sha256, &current)?;
        package.require_selected_release(self)?;
        current()?;
        Ok(package)
    }
}
impl Package {
    fn require_selected_release(&self, release: &SelectedRelease) -> Result<(), &'static str> {
        if encode_hex(&self.sha256) != release.package_sha256
            || self.manifest.name != release.plugin_id
            || self.manifest.version != release.package_version
        {
            return Err("package_release_artifact_mismatch");
        }
        Ok(())
    }
}
fn epoch() -> Result<u64, &'static str> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| "package_release_clock_invalid")
}

#[cfg(test)]
mod tests;
