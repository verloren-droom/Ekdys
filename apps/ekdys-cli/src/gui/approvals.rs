//! Local decisions, with an independently held key and current ciphertext hash.
use ekdys_core::{
    Capability, JsonObject, MAX_JSON_BYTES,
    encoding::{decode_hex, encode_hex, parse_hex},
};
use ekdys_executor::local_channel::LocalChannel;
use ekdys_private::{
    envelope::{ConfidentialKey, OVERHEAD_BYTES, SALT_BYTES},
    publication::{Policy, ReadFailure, Target},
};
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    io::{Read, Write},
    os::fd::BorrowedFd,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const DOMAIN: &[u8] = b"Ekdys CLI plugin approval decisions\0\x01";
// The file length reveals only the page count. The host's JSON budget
// includes the length prefix and bounds reads before authentication.
const PAGE_BYTES: usize = 16 * 1024;
const LENGTH_BYTES: usize = size_of::<u32>();
const MAX_PLAIN_BYTES: usize = MAX_JSON_BYTES / PAGE_BYTES * PAGE_BYTES;
const MAX_RECORD_CHARS: usize = (MAX_PLAIN_BYTES + OVERHEAD_BYTES) * 2;
const LIMIT: &str = "gui_permission_state_limit";
const ERROR: &str = "gui_permission_state_unavailable";
const INVALID: &str = "gui_permission_state_invalid";

#[derive(Clone, Copy)]
struct PrivateRecord;

fn valid_record_size(chars: usize) -> bool {
    let overhead = OVERHEAD_BYTES * 2;
    (overhead + 2 * PAGE_BYTES..=MAX_RECORD_CHARS).contains(&chars)
        && (chars - overhead).is_multiple_of(2 * PAGE_BYTES)
}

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
        MAX_RECORD_CHARS
    }
    fn validate_write(self, bytes: &[u8]) -> Result<(), &'static str> {
        if !valid_record_size(bytes.len()) {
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

fn valid_selection(account: Option<&str>, capabilities: &[Capability]) -> bool {
    account.is_none_or(|value| parse_hex::<32>(value).is_some())
        && !capabilities.is_empty()
        && capabilities
            .iter()
            .enumerate()
            .all(|(i, capability)| !capabilities[..i].contains(capability))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    #[serde(deserialize_with = "ekdys_core::deserialize_objects")]
    decisions: Vec<Decision>,
}

impl Record {
    fn decode(body: &[u8]) -> Result<Self, &'static str> {
        let (length, payload) = body.split_first_chunk::<LENGTH_BYTES>().ok_or(INVALID)?;
        let length = u32::from_be_bytes(*length) as usize;
        let (json, padding) = payload.split_at_checked(length).ok_or(INVALID)?;
        if padding.len() >= PAGE_BYTES || padding.iter().any(|byte| *byte != 0) {
            return Err(INVALID);
        }
        let JsonObject(record) =
            serde_json::from_slice::<JsonObject<Self>>(json).map_err(|_| INVALID)?;
        let mut seen = HashSet::with_capacity(record.decisions.len());
        if record.version != 1
            || record.decisions.iter().any(|decision| {
                parse_hex::<32>(&decision.package).is_none()
                    || !valid_selection(decision.account.as_deref(), &decision.capabilities)
                    || !seen.insert((&decision.package, &decision.account))
            })
        {
            return Err(INVALID);
        }
        Ok(record)
    }

    fn seal(&self, key: &ConfidentialKey, profile: &[u8; 32]) -> Result<String, &'static str> {
        // A fixed scratch allocation avoids reallocating and abandoning plaintext.
        // Commit only the pages occupied by this revision, even after revocation.
        let mut envelope = Zeroizing::new(vec![0; MAX_PLAIN_BYTES + OVERHEAD_BYTES]);
        let plain = &mut envelope[SALT_BYTES..SALT_BYTES + MAX_PLAIN_BYTES];
        let mut output = &mut plain[LENGTH_BYTES..];
        serde_json::to_writer(&mut output, self)
            .map_err(|error| if error.is_io() { LIMIT } else { INVALID })?;
        let used = MAX_PLAIN_BYTES - output.len();
        plain[..LENGTH_BYTES].copy_from_slice(&((used - LENGTH_BYTES) as u32).to_be_bytes());
        let record = &mut envelope[..used.next_multiple_of(PAGE_BYTES) + OVERHEAD_BYTES];
        key.seal_record(DOMAIN, profile, record)
            .map_err(|_| INVALID)?;
        Ok(encode_hex(record))
    }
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
            let mut envelope = Zeroizing::new(vec![0; source.len() / 2]);
            decode_hex(&source, &mut envelope).ok_or(INVALID)?;
            drop(source);
            let body = store
                .key
                .open_record(DOMAIN, &profile, &mut envelope)
                .map_err(|_| INVALID)?;
            store.decisions = Record::decode(body)?.decisions;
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
        if !valid_record_size(bytes.len()) || sha256(bytes.as_bytes()) != self.expected {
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
            if !valid_selection(account, capabilities) {
                return Err(INVALID);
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
        let hashes: HashSet<_> = packages.iter().map(|package| encode_hex(package)).collect();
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
        let sealed = record.seal(&self.key, &self.profile)?;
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
    fn for_account(&self, scope: &str) -> Result<super::account::Selections, &'static str> {
        self.with(|store| {
            store
                .decisions
                .drain(..)
                .filter(|decision| decision.account.as_deref() == Some(scope))
                .map(|decision| {
                    Ok((
                        parse_hex(&decision.package).ok_or(INVALID)?,
                        decision.capabilities,
                    ))
                })
                .collect()
        })
    }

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
mod tests;
