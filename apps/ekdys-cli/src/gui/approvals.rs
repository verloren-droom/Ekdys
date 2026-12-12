//! Local decisions, with an independently held key and current ciphertext hash.
use ekdys_core::{
    Capability, JsonObject,
    encoding::{decode_hex, encode_hex, parse_hex},
};
use ekdys_executor::local_channel::LocalChannel;
use ekdys_private::{
    envelope::ConfidentialKey,
    publication::{Policy, ReadFailure, Target},
};
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    os::fd::BorrowedFd,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const DOMAIN: &[u8] = b"Ekdys CLI plugin approval decisions\0\x01";
const PLAIN_BYTES: usize = 16384;
const RECORD_BYTES: usize = (PLAIN_BYTES + 48) * 2;
const MAX_DECISIONS: usize = 64;
const ERROR: &str = "gui_permission_state_unavailable";
const INVALID: &str = "gui_permission_state_invalid";

#[derive(Clone, Copy)]
struct PrivateRecord;
impl Policy for PrivateRecord {
    fn invalid_target(self) -> &'static str {
        INVALID
    }
    fn unavailable(self) -> &'static str {
        ERROR
    }
    fn busy(self) -> &'static str {
        "gui_permission_state_busy"
    }
    fn failed(self, _: bool, unknown: bool) -> &'static str {
        if unknown {
            "gui_permission_state_unknown"
        } else {
            ERROR
        }
    }
    fn already_exists(self) -> &'static str {
        "gui_permission_state_changed"
    }
    fn read_error(self, error: ReadFailure) -> &'static str {
        match error {
            ReadFailure::EntryUnavailable => "gui_permission_state_missing",
            _ => INVALID,
        }
    }
    fn max_bytes(self) -> usize {
        RECORD_BYTES
    }
    fn validate_write(self, bytes: &[u8]) -> Result<(), &'static str> {
        if bytes.len() != RECORD_BYTES {
            return Err(INVALID);
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    package: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account: Option<String>,
    capabilities: Vec<Capability>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    #[serde(deserialize_with = "ekdys_core::deserialize_objects")]
    decisions: Vec<Decision>,
}

pub(super) struct Store<'a> {
    target: Target<PrivateRecord>,
    key: ConfidentialKey,
    profile: [u8; 32],
    expected: [u8; 32],
    keeper: LocalChannel<'a>,
    decisions: Vec<Decision>,
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    digest(&SHA256, bytes)
        .as_ref()
        .try_into()
        .expect("SHA-256 size")
}

impl<'a> Store<'a> {
    fn load(
        target: Target<PrivateRecord>,
        mut keeper: LocalChannel<'a>,
    ) -> Result<Self, &'static str> {
        let mut key = Zeroizing::new([0; 32]);
        let mut profile = [0; 32];
        let mut expected = [0; 32];
        keeper.read_exact(key.as_mut()).map_err(|_| ERROR)?;
        keeper.read_exact(&mut profile).map_err(|_| ERROR)?;
        keeper.read_exact(&mut expected).map_err(|_| ERROR)?;
        if *key == [0; 32] || profile == [0; 32] || *key == profile || !keeper.peer_is_idle() {
            return Err(INVALID);
        }
        let mut store = Self {
            target,
            key: ConfidentialKey::new(key),
            profile,
            expected,
            keeper,
            decisions: Vec::new(),
        };
        if let Some(source) = store.current()? {
            let mut ciphertext = vec![0; source.len() / 2];
            decode_hex(&source, &mut ciphertext).ok_or(INVALID)?;
            let mut scratch = Zeroizing::new(vec![0; PLAIN_BYTES + 16]);
            let body = store
                .key
                .open_payload(DOMAIN, &profile, &ciphertext, &mut scratch)
                .map_err(|_| INVALID)?;
            let (length, payload) = body.split_first_chunk::<4>().ok_or(INVALID)?;
            let length = u32::from_be_bytes(*length) as usize;
            let (json, padding) = payload.split_at_checked(length).ok_or(INVALID)?;
            if padding.iter().any(|byte| *byte != 0) {
                return Err(INVALID);
            }
            let JsonObject(record) =
                serde_json::from_slice::<JsonObject<Record>>(json).map_err(|_| INVALID)?;
            if record.version != 1
                || record.decisions.len() > MAX_DECISIONS
                || record
                    .decisions
                    .iter()
                    .enumerate()
                    .any(|(index, decision)| {
                        parse_hex::<32>(&decision.package).is_none()
                            || decision
                                .account
                                .as_deref()
                                .is_some_and(|value| parse_hex::<32>(value).is_none())
                            || decision.capabilities.is_empty()
                            || decision.capabilities.len() > 64
                            || decision
                                .capabilities
                                .iter()
                                .enumerate()
                                .any(|(i, capability)| {
                                    decision.capabilities[..i].contains(capability)
                                })
                            || record.decisions[..index].iter().any(|other| {
                                other.package == decision.package
                                    && other.account == decision.account
                            })
                    })
            {
                return Err(INVALID);
            }
            store.decisions = record.decisions;
        }
        Ok(store)
    }

    fn current(&self) -> Result<Option<String>, &'static str> {
        if !self.keeper.peer_is_idle() {
            return Err(ERROR);
        }
        if self.expected == [0; 32] && !self.target.exists()? {
            return Ok(None);
        }
        let (_, bytes) = self.target.read()?;
        if bytes.len() != RECORD_BYTES || sha256(bytes.as_bytes()) != self.expected {
            return Err("gui_permission_state_changed");
        }
        Ok(Some(bytes))
    }

    fn get(&self, package: &[u8; 32], account: Option<&str>) -> Option<Vec<Capability>> {
        let package = encode_hex(package);
        self.decisions
            .iter()
            .find(|entry| entry.package == package && entry.account.as_deref() == account)
            .map(|entry| entry.capabilities.clone())
    }

    fn commit(
        &mut self,
        package: &[u8; 32],
        capabilities: &[Capability],
        account: Option<&str>,
    ) -> Result<(), &'static str> {
        let existing = self.current()?.is_some();
        let package = encode_hex(package);
        let mut decisions = self.decisions.clone();
        decisions.retain(|entry| entry.package != package || entry.account.as_deref() != account);
        if capabilities.is_empty() && decisions.len() == self.decisions.len() {
            return Ok(());
        }
        if !capabilities.is_empty() {
            if decisions.len() == MAX_DECISIONS {
                return Err("gui_permission_state_limit");
            }
            decisions.push(Decision {
                package,
                account: account.map(str::to_owned),
                capabilities: capabilities.to_vec(),
            });
        }
        self.persist(existing, decisions)
    }

    fn revoke_packages(&mut self, packages: &[[u8; 32]]) -> Result<(), &'static str> {
        let existing = self.current()?.is_some();
        let hashes: Vec<_> = packages.iter().map(|package| encode_hex(package)).collect();
        let mut remaining = self.decisions.clone();
        remaining.retain(|entry| !hashes.contains(&entry.package));
        if remaining.len() == self.decisions.len() {
            return Ok(());
        }
        self.persist(existing, remaining)
    }

    fn persist(&mut self, existing: bool, decisions: Vec<Decision>) -> Result<(), &'static str> {
        let record = Record {
            version: 1,
            decisions,
        };
        let body = Zeroizing::new(serde_json::to_vec(&record).map_err(|_| INVALID)?);
        if body.len() > PLAIN_BYTES - 4 {
            return Err("gui_permission_state_limit");
        }
        let mut plain = Zeroizing::new(vec![0; PLAIN_BYTES]);
        plain[..4].copy_from_slice(&(body.len() as u32).to_be_bytes());
        plain[4..4 + body.len()].copy_from_slice(&body);
        let mut sealed = vec![0; PLAIN_BYTES + 48];
        self.key
            .seal_payload(DOMAIN, &self.profile, &mut plain, &mut sealed)
            .map_err(|_| INVALID)?;
        let sealed = encode_hex(&sealed);
        let candidate = sha256(sealed.as_bytes());
        self.keeper.deadline = Instant::now() + Duration::from_secs(2);
        self.keeper
            .write_all(&[1])
            .and_then(|()| self.keeper.write_all(&candidate))
            .map_err(|_| ERROR)?;
        let mut confirmed = [0; 32];
        self.keeper.read_exact(&mut confirmed).map_err(|_| ERROR)?;
        if confirmed != candidate {
            return Err("gui_permission_state_unconfirmed");
        }
        let check = || {
            if Instant::now() >= self.keeper.deadline {
                return Err(ERROR);
            }
            self.current().map(|_| ())
        };
        let publication = if existing {
            self.target.replace_checked(sealed.as_bytes(), &check)
        } else {
            self.target.create_checked(sealed.as_bytes(), &check)
        };
        // Custody has already selected the candidate. Any publication failure
        // after that point requires reconciliation, including a failed fsync.
        publication.map_err(|_| "gui_permission_state_unknown")?;
        self.expected = candidate;
        self.decisions = record.decisions;
        self.keeper
            .write_all(&[2])
            .and_then(|()| self.keeper.write_all(&candidate))
            .map_err(|_| "gui_permission_state_unknown")?;
        Ok(())
    }

    pub(super) fn close(self) -> Result<(), &'static str> {
        self.target.release()
    }
}

/// A native supervisor can serve both the GUI CLI and an authenticated account
/// CLI. Each operation locks the exact record before requesting its current
/// selection. An interrupted commit leaves the independently selected digest
/// ahead of the file and prevents reuse of the old decision.
pub struct SharedDecisions<'a> {
    path: PathBuf,
    keeper: BorrowedFd<'a>,
}

impl super::account::Decisions for SharedDecisions<'_> {
    fn get(
        &self,
        package: &[u8; 32],
        scope: &str,
    ) -> Result<Option<Vec<Capability>>, &'static str> {
        self.get_scoped(package, Some(scope))
    }

    fn update(
        &self,
        package: &[u8; 32],
        scope: &str,
        capabilities: &[Capability],
    ) -> Result<(), &'static str> {
        self.update_scoped(package, capabilities, Some(scope))
    }
}

impl<'a> SharedDecisions<'a> {
    pub fn new(library: &Path, keeper: BorrowedFd<'a>) -> Result<Self, &'static str> {
        use nix::fcntl::{FcntlArg, FdFlag, fcntl};
        let _ = LocalChannel::new(keeper)?;
        fcntl(keeper, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC)).map_err(|_| ERROR)?;
        let store = Self {
            path: super::library::approvals_path(library)?,
            keeper,
        };
        store.with(|_| Ok(()))?;
        Ok(store)
    }

    fn with<T>(
        &self,
        operation: impl FnOnce(&mut Store<'_>) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        let target = Target::open(&self.path, PrivateRecord)?;
        target.lock()?;
        let mut channel = LocalChannel::new(self.keeper)?;
        channel.deadline = Instant::now() + Duration::from_secs(2);
        channel.write_all(&[0]).map_err(|_| ERROR)?;
        let mut store = Store::load(target, channel)?;
        let result = operation(&mut store);
        store.close()?;
        result
    }

    pub(super) fn get(&self, package: &[u8; 32]) -> Result<Option<Vec<Capability>>, &'static str> {
        self.get_scoped(package, None)
    }

    pub(super) fn update(
        &self,
        package: &[u8; 32],
        capabilities: &[Capability],
    ) -> Result<(), &'static str> {
        self.update_scoped(package, capabilities, None)
    }

    pub(super) fn get_scoped(
        &self,
        package: &[u8; 32],
        account: Option<&str>,
    ) -> Result<Option<Vec<Capability>>, &'static str> {
        self.with(|store| Ok(store.get(package, account)))
    }

    pub(super) fn revoke_packages(&self, packages: &[[u8; 32]]) -> Result<(), &'static str> {
        self.with(|store| store.revoke_packages(packages))
    }

    pub(super) fn update_scoped(
        &self,
        package: &[u8; 32],
        capabilities: &[Capability],
        account: Option<&str>,
    ) -> Result<(), &'static str> {
        self.with(|store| store.commit(package, capabilities, account))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::{SecureRandom, SystemRandom};
    use std::{
        fs,
        os::{fd::AsFd, unix::net::UnixStream},
        sync::Mutex,
    };

    // Two independent CLI channels share the platform's current selection.
    // Capture it while the writer still holds the record lock.
    fn supervise(mut peer: UnixStream, current: &Mutex<[u8; 32]>) {
        let mut command = [0];
        while peer.read_exact(&mut command).is_ok() {
            match command[0] {
                0 => {
                    peer.write_all(&[9; 32]).unwrap();
                    peer.write_all(&[7; 32]).unwrap();
                    peer.write_all(&*current.lock().unwrap()).unwrap();
                }
                1 => {
                    let mut digest = [0; 32];
                    peer.read_exact(&mut digest).unwrap();
                    *current.lock().unwrap() = digest;
                    peer.write_all(&digest).unwrap();
                }
                2 => {
                    let mut receipt = [0; 32];
                    peer.read_exact(&mut receipt).unwrap();
                }
                other => panic!("unexpected custody command {other}"),
            }
        }
    }

    #[test]
    fn local_and_signed_in_workspaces_share_storage_but_not_decisions() {
        let mut nonce = [0; 16];
        SystemRandom::new().fill(&mut nonce).unwrap();
        let directory =
            std::env::temp_dir().join(format!("ekdys-approval-test-{}", encode_hex(&nonce)));
        let digest = [1; 32];
        let a = encode_hex(&[2; 32]);
        let b = encode_hex(&[3; 32]);
        let current = Mutex::new([0; 32]);
        std::thread::scope(|threads| {
            let (first, peer) = UnixStream::pair().unwrap();
            threads.spawn(|| supervise(peer, &current));
            let (second, peer) = UnixStream::pair().unwrap();
            threads.spawn(|| supervise(peer, &current));
            let local = SharedDecisions::new(&directory, first.as_fd()).unwrap();
            let signed_in = SharedDecisions::new(&directory, second.as_fd()).unwrap();

            local.update(&digest, &[Capability::Echo]).unwrap();
            signed_in
                .update_scoped(&digest, &[Capability::Status], Some(&a))
                .unwrap();
            assert_eq!(signed_in.get_scoped(&digest, Some(&b)).unwrap(), None);
            signed_in
                .update_scoped(&digest, &[Capability::AccountInvoke], Some(&b))
                .unwrap();
            local.update(&digest, &[]).unwrap();
            assert_eq!(local.get(&digest).unwrap(), None);
            assert_eq!(
                local.get_scoped(&digest, Some(&a)).unwrap(),
                Some(vec![Capability::Status])
            );
            signed_in.update_scoped(&digest, &[], Some(&a)).unwrap();
            assert_eq!(local.get_scoped(&digest, Some(&a)).unwrap(), None);
            assert_eq!(
                local.get_scoped(&digest, Some(&b)).unwrap(),
                Some(vec![Capability::AccountInvoke])
            );
            let replacement = [4; 32];
            let unrelated = [5; 32];
            for package in [digest, replacement, unrelated] {
                local.update(&package, &[Capability::Echo]).unwrap();
                for account in [&a, &b] {
                    signed_in
                        .update_scoped(&package, &[Capability::Status], Some(account))
                        .unwrap();
                }
            }
            local.revoke_packages(&[digest, replacement]).unwrap();
            let reopened = SharedDecisions::new(&directory, second.as_fd()).unwrap();
            for account in [None, Some(a.as_str()), Some(b.as_str())] {
                for package in [digest, replacement] {
                    assert_eq!(reopened.get_scoped(&package, account).unwrap(), None);
                }
                assert!(reopened.get_scoped(&unrelated, account).unwrap().is_some());
            }
        });
        fs::remove_dir_all(directory).unwrap();
    }
}
