//! One encrypted local pairing, selected independently; never a plugin grant.
mod codec;
mod policy;
use super::{Mode, PairingLease, Selection};
use crate::peers::{
    Control, Pairing,
    device::{DeviceBinding, DeviceDetails},
};
use codec::{Metadata, decode, seal};
use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_private::{envelope::ConfidentialKey, publication::Target};
use policy::PairingPolicy;
use ring::digest::{SHA256, digest};
use serde::Serialize;
use std::{
    fs::File,
    net::SocketAddrV4,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use zeroize::Zeroizing;

pub const RECORD_CHARS: usize = (codec::PLAIN_BYTES + 48) * 2;
pub struct RecordKey(ConfidentialKey);
impl RecordKey {
    pub fn new(bytes: Zeroizing<[u8; 32]>) -> Result<Self, &'static str> {
        let key = ConfidentialKey::new(bytes);
        if key.matches_key(&[0; 32]) {
            return Err("peer_pairing_key_invalid");
        }
        Ok(Self(key))
    }
}
/// Public metadata belongs to the trusted local controller, not worker input.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordDetails<'a> {
    pub record_sha256: String,
    pub pairing_id: String,
    pub revision: u64,
    pub status: &'static str,
    pub peer_sha256: &'a str,
    pub crl_sha256: &'a str,
    pub scope: &'a str,
    pub server_name: &'a str,
    pub device: Option<DeviceDetails>,
}
impl Metadata {
    fn details(&self, record_sha256: String) -> RecordDetails<'_> {
        RecordDetails {
            record_sha256,
            pairing_id: encode_hex(&self.id),
            revision: self.revision,
            status: if self.revoked { "revoked" } else { "active" },
            peer_sha256: &self.peer,
            crl_sha256: &self.crl,
            scope: &self.scope,
            server_name: &self.name,
            device: self.device.as_ref().map(DeviceBinding::details),
        }
    }
}
pub struct RecordMaterial<'a> {
    pub device: Option<DeviceBinding>,
    pub peer_sha256: &'a str,
    pub crl_sha256: &'a str,
    pub scope: &'a str,
    pub server_name: &'a str,
    pub roots: &'a [u8],
    pub crls: &'a [u8],
    pub chain: &'a [u8],
    pub private_key: Zeroizing<Vec<u8>>,
}
fn stamp(file: &File) -> Result<(u64, u64), &'static str> {
    let m = file.metadata().map_err(|_| "peer_pairing_unavailable")?;
    Ok((m.dev(), m.ino()))
}
fn hash(bytes: &[u8]) -> [u8; 32] {
    digest(&SHA256, bytes).as_ref().try_into().expect("SHA256")
}
struct Lifetime(Arc<AtomicBool>);
impl Drop for Lifetime {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
/// Observation only; owns no root, pairing, grant or file lease.
struct RecordLease {
    alive: Arc<AtomicBool>,
    path: PathBuf,
    directory: (u64, u64),
    source: (u64, u64),
    hash: [u8; 32],
}
impl PairingLease for RecordLease {
    fn check(&self) -> Result<(), &'static str> {
        if self.alive.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err("peer_pairing_changed")
        }
    }
    fn current(&self) -> Result<(), &'static str> {
        self.check()?;
        let result = (|| {
            let target = Target::open(&self.path, PairingPolicy)?;
            let (source, bytes) = target.read()?;
            if stamp(&target.directory)? != self.directory
                || stamp(&source)? != self.source
                || hash(bytes.as_bytes()) != self.hash
            {
                return Err("peer_pairing_changed");
            }
            self.check()
        })();
        if result.is_err() {
            self.alive.store(false, Ordering::Release);
        }
        result
    }
}
struct Active {
    target: Target<PairingPolicy>,
    source: Option<File>,
    key: RecordKey,
    profile: [u8; 32],
    path: PathBuf,
    hash: [u8; 32],
    metadata: Metadata,
    pairing: Option<Pairing>,
    lifetime: Lifetime,
}
impl Active {
    fn current(&self, control: &Control<'_>) -> Result<(), &'static str> {
        control.check()?;
        if let Some(source) = &self.source {
            self.lease(source)?.current()?;
        } else if self.target.exists()? {
            return Err("peer_pairing_exists");
        }
        control.check()
    }
    fn lease(&self, source: &File) -> Result<RecordLease, &'static str> {
        Ok(RecordLease {
            alive: self.lifetime.0.clone(),
            path: self.path.clone(),
            directory: stamp(&self.target.directory)?,
            source: stamp(source)?,
            hash: self.hash,
        })
    }
    fn details(&self) -> RecordDetails<'_> {
        self.metadata.details(encode_hex(&self.hash))
    }
}
/// Retains the cooperative directory lease. One TLS selection per opening.
pub struct PairingRecord(Option<Active>);
impl Drop for PairingRecord {
    fn drop(&mut self) {
        if let Some(active) = &self.0 {
            active.lifetime.0.store(false, Ordering::Release);
        }
    }
}
pub struct PreparedRecord {
    record: PairingRecord,
    pairing: Option<Pairing>,
    ciphertext: String,
    metadata: Metadata,
    hash: String,
}
impl PairingRecord {
    pub fn prepare(
        path: &Path,
        profile: &str,
        key: RecordKey,
        material: RecordMaterial<'_>,
        control: &Control<'_>,
    ) -> Result<PreparedRecord, &'static str> {
        control.check()?;
        let profile = parse_hex(profile)
            .filter(|v| *v != [0; 32])
            .ok_or("peer_pairing_profile_invalid")?;
        let target = Target::open(path, PairingPolicy)?;
        target.lock()?;
        if target.exists()? {
            return Err("peer_pairing_exists");
        }
        let (metadata, pairing, mut plain) = codec::create(material)?;
        let ciphertext = seal(&key.0, &profile, &mut plain)?;
        control.check()?;
        let active = Active {
            target,
            source: None,
            key,
            profile,
            path: path.into(),
            hash: hash(ciphertext.as_bytes()),
            metadata: metadata.clone(),
            pairing: None,
            lifetime: Lifetime(Arc::new(AtomicBool::new(true))),
        };
        let hash = encode_hex(&active.hash);
        Ok(PreparedRecord {
            record: Self(Some(active)),
            pairing: Some(pairing),
            ciphertext,
            metadata,
            hash,
        })
    }
    pub fn open(
        path: &Path,
        profile: &str,
        expected: &str,
        key: RecordKey,
        control: &Control<'_>,
    ) -> Result<Self, &'static str> {
        control.check()?;
        let profile = parse_hex(profile)
            .filter(|v| *v != [0; 32])
            .ok_or("peer_pairing_profile_invalid")?;
        let expected = parse_hex(expected).ok_or("peer_pairing_hash_invalid")?;
        let target = Target::open(path, PairingPolicy)?;
        target.lock()?;
        let (source, ciphertext) = target.read()?;
        if hash(ciphertext.as_bytes()) != expected {
            return Err("peer_pairing_hash_mismatch");
        }
        let (metadata, pairing) = decode(&key.0, &profile, &ciphertext)?;
        control.check()?;
        Ok(Self(Some(Active {
            target,
            source: Some(source),
            key,
            profile,
            path: path.into(),
            hash: expected,
            metadata,
            pairing,
            lifetime: Lifetime(Arc::new(AtomicBool::new(true))),
        })))
    }
    pub fn details(&self, control: &Control<'_>) -> Result<RecordDetails<'_>, &'static str> {
        let active = self.0.as_ref().ok_or("peer_pairing_changed")?;
        active.current(control)?;
        Ok(active.details())
    }
    pub fn select(
        &mut self,
        mode: Mode,
        address: SocketAddrV4,
        control: &Control<'_>,
    ) -> Result<Selection, &'static str> {
        let active = self.0.as_mut().ok_or("peer_pairing_changed")?;
        active.current(control)?;
        if active.metadata.revoked {
            return Err("peer_pairing_revoked");
        }
        // Reject pure input and observation failures before transferring the
        // one parsed pairing. A corrected address must not need a new opening.
        crate::peers::validate_address(address, mode == Mode::Listen)?;
        let lease = active.lease(active.source.as_ref().ok_or("peer_pairing_changed")?)?;
        let pairing = active.pairing.take().ok_or("peer_pairing_consumed")?;
        let mut selection = match mode {
            Mode::Connect => Selection::connect(pairing, address, &active.metadata.name)?,
            Mode::Listen => Selection::listen(pairing, address)?,
        };
        selection.record = Some(Box::new(lease));
        selection.device = active.metadata.device.clone();
        Ok(selection)
    }
    /// Explicit local material replacement; no permanent device identity is inferred.
    pub fn prepare_update(
        mut self,
        material: RecordMaterial<'_>,
        control: &Control<'_>,
    ) -> Result<PreparedRecord, &'static str> {
        let active = self.0.as_mut().ok_or("peer_pairing_changed")?;
        active.current(control)?;
        if active.metadata.revoked {
            return Err("peer_pairing_revoked");
        }
        if let Some(device) = &active.metadata.device {
            device.successor(material.device.as_ref())?;
        }
        let revision = active
            .metadata
            .revision
            .checked_add(1)
            .ok_or("peer_pairing_exhausted")?;
        let (metadata, pairing, mut plain) =
            codec::prepare(material, active.metadata.id, revision)?;
        let ciphertext = seal(&active.key.0, &active.profile, &mut plain)?;
        control.check()?;
        active.pairing.take();
        let hash = encode_hex(&hash(ciphertext.as_bytes()));
        Ok(PreparedRecord {
            record: self,
            pairing: Some(pairing),
            ciphertext,
            metadata,
            hash,
        })
    }
    /// Consumes this owner. Dropping a proposed revocation closes its old scope;
    /// no candidate is persisted until exact confirmation and commit.
    pub fn prepare_revocation(self, control: &Control<'_>) -> Result<PreparedRecord, &'static str> {
        let active = self.0.as_ref().ok_or("peer_pairing_changed")?;
        active.current(control)?;
        if active.metadata.revoked {
            return Err("peer_pairing_revoked");
        }
        let mut metadata = active.metadata.clone();
        metadata.revoked = true;
        metadata.revision = metadata
            .revision
            .checked_add(1)
            .ok_or("peer_pairing_exhausted")?;
        let mut plain = codec::tombstone(&metadata)?;
        let ciphertext = seal(&active.key.0, &active.profile, &mut plain)?;
        control.check()?;
        let hash = encode_hex(&hash(ciphertext.as_bytes()));
        Ok(PreparedRecord {
            record: self,
            pairing: None,
            ciphertext,
            metadata,
            hash,
        })
    }
    pub fn close(mut self) -> Result<(), &'static str> {
        if let Some(active) = self.0.take() {
            active.lifetime.0.store(false, Ordering::Release);
            active.target.release()?;
        }
        Ok(())
    }
}
impl PreparedRecord {
    pub fn details(&self) -> RecordDetails<'_> {
        self.metadata.details(self.hash.clone())
    }
    pub fn commit(
        mut self,
        confirmation: &str,
        control: &Control<'_>,
    ) -> Result<PairingRecord, &'static str> {
        if confirmation != self.hash {
            return Err("peer_pairing_confirmation");
        }
        let active = self.record.0.as_mut().ok_or("peer_pairing_changed")?;
        active.current(control)?;
        if active.source.is_some() {
            active
                .target
                .replace_checked(self.ciphertext.as_bytes(), &|| {
                    active.current(control)?;
                    // Invalidate old in-flight observations before publication.
                    // A failed/unknown commit must never revive the former scope.
                    active.lifetime.0.store(false, Ordering::Release);
                    Ok(())
                })?;
        } else {
            active
                .target
                .create_checked(self.ciphertext.as_bytes(), &|| active.current(control))?;
        }
        // After publication, no failure may be reported as definitely uncommitted.
        let result = (|| {
            control.check()?;
            let selected = Target::open(&active.path, PairingPolicy)?;
            if stamp(&selected.directory)? != stamp(&active.target.directory)? {
                return Err("peer_pairing_changed");
            }
            let (source, bytes) = selected.read()?;
            if bytes != self.ciphertext {
                return Err("peer_pairing_changed");
            }
            control.check()?;
            Ok(source)
        })();
        let source = result.map_err(|_| "peer_pairing_unknown")?;
        active.lifetime.0.store(false, Ordering::Release);
        active.pairing = self.pairing.take();
        active.lifetime = Lifetime(Arc::new(AtomicBool::new(true)));
        active.source = Some(source);
        active.hash = parse_hex(&self.hash).expect("own digest");
        active.metadata = self.metadata;
        Ok(self.record)
    }
}
