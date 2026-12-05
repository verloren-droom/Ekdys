//! Durable send and verification reservations, owned by the selected mail configuration under its
//! original directory lease. No mailbox/code plaintext or challenge persistence.
use super::configuration::{MailConfigurationKey, MailLimits, stamp};
use crate::{
    accounts::{hash_matches, record_hash},
    current::binding::Binding,
    encoding::{encode_hex, parse_hex},
    private_file::{Role, Target},
};
use ekdys_peer::current::Selection;
use ring::{
    digest::{Context, SHA256},
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    fs::File,
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

const DOMAIN: &[u8] = b"Ekdys SMTP send budget\0\x01";
const MAILBOX_DOMAIN: &[u8] = b"Ekdys SMTP budget mailbox\0\x01";
const VERIFICATION_MAILBOX_DOMAIN: &[u8] = b"Ekdys SMTP verification mailbox\0\x01";
const BYTES: usize = 8192;
const ENVELOPE: usize = BYTES + 48;
pub(crate) const CIPHERTEXT_CHARS: usize = ENVELOPE * 2;
const CAPACITY: usize = 64;
const WINDOW: u64 = 60_000;
const COOLDOWN: u64 = 300_000;
const CHECKS: usize = 64;
const MAILBOX_CHECKS: usize = 5;
const VERIFICATION_OFFSET: usize = 88 + CAPACITY * 40;

pub(super) fn path(record: &Path) -> Result<PathBuf, &'static str> {
    let mut name = record
        .file_name()
        .ok_or("account_invalid_target")?
        .to_os_string();
    name.push(".sends.enc");
    Ok(record.with_file_name(name))
}
pub(super) fn clock() -> Result<u64, &'static str> {
    let now = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "mail_budget_clock_invalid")?
            .as_millis(),
    )
    .map_err(|_| "mail_budget_clock_invalid")?;
    if now == 0 {
        return Err("mail_budget_clock_invalid");
    }
    Ok(now)
}
pub(super) fn bounded_time(
    wall: u64,
    anchor: u64,
    elapsed: u64,
    highest: u64,
) -> Result<u64, &'static str> {
    let projected = anchor
        .checked_add(elapsed)
        .ok_or("mail_budget_clock_invalid")?;
    let now = wall.min(projected);
    if now < highest {
        return Err("mail_budget_clock_regressed");
    }
    Ok(now)
}

#[derive(Clone)]
struct Entry {
    time: u64,
    mailbox: Zeroizing<[u8; 32]>,
}
#[derive(Clone)]
struct VerificationEntry {
    mailbox: Zeroizing<[u8; 32]>,
    times: Vec<u64>,
}
#[derive(Clone)]
struct State {
    configuration: [u8; 32],
    key: Zeroizing<[u8; 32]>,
    highest: u64,
    sequence: u64,
    entries: Vec<Entry>,
    verifications: Vec<VerificationEntry>,
}
impl State {
    fn encode(&self) -> Zeroizing<[u8; BYTES]> {
        let mut bytes = Zeroizing::new([0; BYTES]);
        bytes[0] = 1;
        bytes[1] = self.entries.len() as u8;
        bytes[2] = self.verifications.len() as u8;
        bytes[8..16].copy_from_slice(&self.highest.to_be_bytes());
        bytes[16..24].copy_from_slice(&self.sequence.to_be_bytes());
        bytes[24..56].copy_from_slice(&self.configuration);
        bytes[56..88].copy_from_slice(&*self.key);
        for (slot, entry) in bytes[88..88 + CAPACITY * 40]
            .as_chunks_mut::<40>()
            .0
            .iter_mut()
            .zip(&self.entries)
        {
            slot[..8].copy_from_slice(&entry.time.to_be_bytes());
            slot[8..].copy_from_slice(&*entry.mailbox);
        }
        for (slot, entry) in bytes[VERIFICATION_OFFSET..VERIFICATION_OFFSET + CAPACITY * 80]
            .as_chunks_mut::<80>()
            .0
            .iter_mut()
            .zip(&self.verifications)
        {
            slot[..32].copy_from_slice(&*entry.mailbox);
            slot[32] = entry.times.len() as u8;
            for (time, bytes) in entry.times.iter().zip(slot[40..].as_chunks_mut::<8>().0) {
                bytes.copy_from_slice(&time.to_be_bytes());
            }
        }
        bytes
    }
    fn decode(bytes: &[u8], configuration: &[u8; 32]) -> Result<Self, &'static str> {
        let invalid = "mail_budget_invalid";
        if bytes.len() != BYTES
            || bytes[0] != 1
            || usize::from(bytes[1]) > CAPACITY
            || usize::from(bytes[2]) > CAPACITY
            || bytes[3..8] != [0; 5]
            || bytes[24..56] != *configuration
            || bytes[56..88] == [0; 32]
        {
            return Err(invalid);
        }
        let count = usize::from(bytes[1]);
        let checks = usize::from(bytes[2]);
        if bytes[88 + count * 40..VERIFICATION_OFFSET]
            .iter()
            .any(|v| *v != 0)
            || bytes[VERIFICATION_OFFSET + checks * 80..]
                .iter()
                .any(|v| *v != 0)
        {
            return Err(invalid);
        }
        let highest = u64::from_be_bytes(bytes[8..16].try_into().unwrap());
        let sequence = u64::from_be_bytes(bytes[16..24].try_into().unwrap());
        let entries: Vec<_> = bytes[88..88 + count * 40]
            .as_chunks::<40>()
            .0
            .iter()
            .map(|slot| Entry {
                time: u64::from_be_bytes(slot[..8].try_into().unwrap()),
                mailbox: Zeroizing::new(slot[8..].try_into().unwrap()),
            })
            .collect();
        let mut verifications = Vec::with_capacity(checks);
        for slot in bytes[VERIFICATION_OFFSET..VERIFICATION_OFFSET + checks * 80]
            .as_chunks::<80>()
            .0
        {
            let count = usize::from(slot[32]);
            if count == 0
                || count > MAILBOX_CHECKS
                || slot[33..40] != [0; 7]
                || slot[40 + count * 8..].iter().any(|v| *v != 0)
            {
                return Err(invalid);
            }
            let times: Vec<_> = slot[40..40 + count * 8]
                .as_chunks::<8>()
                .0
                .iter()
                .map(|v| u64::from_be_bytes(*v))
                .collect();
            if times
                .iter()
                .any(|t| *t == 0 || *t > highest || highest - *t >= COOLDOWN)
                || times.windows(2).any(|p| p[0] > p[1])
            {
                return Err(invalid);
            }
            verifications.push(VerificationEntry {
                mailbox: Zeroizing::new(slot[..32].try_into().unwrap()),
                times,
            });
        }
        let verification_count: usize = verifications.iter().map(|v| v.times.len()).sum();
        let latest = entries
            .last()
            .map(|e| e.time)
            .into_iter()
            .chain(verifications.iter().filter_map(|e| e.times.last().copied()))
            .max();
        if highest == 0
            || sequence == 0
            || sequence <= (count + verification_count) as u64
            || (latest.is_none() && sequence != 1)
            || entries
                .iter()
                .any(|e| e.time == 0 || e.time > highest || highest - e.time >= COOLDOWN)
            || entries.windows(2).any(|e| e[0].time > e[1].time)
            || latest.is_some_and(|t| t != highest)
            || entries.iter().enumerate().any(|(i, e)| {
                entries[..i].iter().any(|p| {
                    e.time - p.time < WINDOW
                        && bool::from(p.mailbox.as_ref().ct_eq(e.mailbox.as_ref()))
                })
            })
            || verifications.iter().enumerate().any(|(i, e)| {
                verifications[..i]
                    .iter()
                    .any(|p| bool::from(p.mailbox.as_ref().ct_eq(e.mailbox.as_ref())))
            })
            || verifications
                .iter()
                .flat_map(|e| &e.times)
                .filter(|t| highest - **t < WINDOW)
                .count()
                > CHECKS
        {
            return Err(invalid);
        }
        Ok(Self {
            configuration: *configuration,
            key: Zeroizing::new(bytes[56..88].try_into().unwrap()),
            highest,
            sequence,
            entries,
            verifications,
        })
    }
    fn mailbox(&self, deployment: &[u8; 32], recipient: &str) -> Zeroizing<[u8; 32]> {
        self.tag(deployment, recipient, MAILBOX_DOMAIN)
    }
    fn verification_mailbox(&self, deployment: &[u8; 32], recipient: &str) -> Zeroizing<[u8; 32]> {
        self.tag(deployment, recipient, VERIFICATION_MAILBOX_DOMAIN)
    }
    fn tag(&self, deployment: &[u8; 32], recipient: &str, domain: &[u8]) -> Zeroizing<[u8; 32]> {
        // MailMessage is already validated. Canonicalize only its DNS domain;
        // do not fold local-part case or provider aliases.
        let mut recipient = Zeroizing::new(recipient.to_owned());
        let domain_start = recipient.find('@').expect("validated mail recipient") + 1;
        recipient[domain_start..].make_ascii_lowercase();
        let key = hmac::Key::new(hmac::HMAC_SHA256, &*self.key);
        let mut mac = hmac::Context::with_key(&key);
        for part in [
            domain,
            deployment,
            &self.configuration,
            recipient.as_bytes(),
        ] {
            mac.update(part);
        }
        Zeroizing::new(mac.sign().as_ref().try_into().expect("HMAC-SHA256"))
    }
    fn reserve(
        &self,
        now: u64,
        mailbox: Zeroizing<[u8; 32]>,
        limits: MailLimits,
    ) -> Result<Self, &'static str> {
        if now < self.highest {
            return Err("mail_budget_clock_regressed");
        }
        let mut next = self.clone();
        next.prune(now);
        if next.entries.len() >= CAPACITY
            || next
                .entries
                .iter()
                .filter(|e| now - e.time < u64::from(limits.send_window_seconds) * 1000)
                .count()
                >= usize::from(limits.sends_per_window)
            || next.entries.iter().any(|e| {
                now - e.time < u64::from(limits.mailbox_cooldown_seconds) * 1000
                    && bool::from(e.mailbox.as_ref().ct_eq(mailbox.as_ref()))
            })
        {
            return Err("mail_budget_limited");
        }
        next.sequence = next
            .sequence
            .checked_add(1)
            .ok_or("mail_budget_exhausted")?;
        next.highest = now;
        next.entries.push(Entry { time: now, mailbox });
        Ok(next)
    }
    fn prune(&mut self, now: u64) {
        self.entries.retain(|e| now - e.time < COOLDOWN);
        for entry in &mut self.verifications {
            entry.times.retain(|t| now - *t < COOLDOWN);
        }
        self.verifications.retain(|e| !e.times.is_empty());
    }
    fn reserve_verification(
        &self,
        now: u64,
        mailbox: &[u8; 32],
        limits: MailLimits,
    ) -> Result<Self, &'static str> {
        if now < self.highest {
            return Err("mail_budget_clock_regressed");
        }
        let mut next = self.clone();
        next.prune(now);
        if next
            .verifications
            .iter()
            .flat_map(|e| &e.times)
            .filter(|t| now - **t < u64::from(limits.verification_window_seconds) * 1000)
            .count()
            >= usize::from(limits.verifications_per_window)
        {
            return Err("mail_verification_limited");
        }
        if let Some(entry) = next
            .verifications
            .iter_mut()
            .find(|e| bool::from(e.mailbox.as_ref().ct_eq(mailbox)))
        {
            if entry.times.len() >= usize::from(limits.verifications_per_mailbox) {
                return Err("mail_verification_limited");
            }
            entry.times.push(now);
        } else {
            if next.verifications.len() >= CAPACITY {
                return Err("mail_verification_limited");
            }
            next.verifications.push(VerificationEntry {
                mailbox: Zeroizing::new(*mailbox),
                times: vec![now],
            });
        }
        next.sequence = next
            .sequence
            .checked_add(1)
            .ok_or("mail_budget_exhausted")?;
        next.highest = now;
        Ok(next)
    }
    fn seal(
        &self,
        key: &MailConfigurationKey,
        deployment: &[u8; 32],
    ) -> Result<String, &'static str> {
        let mut plain = self.encode();
        let mut envelope = [0; ENVELOPE];
        key.0
            .seal_payload(DOMAIN, deployment, &mut *plain, &mut envelope)
            .map_err(|_| "mail_budget_protection")?;
        Ok(encode_hex(&envelope))
    }
}

pub(super) struct Clock {
    pub(super) wall: u64,
    pub(super) started: Instant,
}
pub(super) struct Budget<'a> {
    target: Target,
    source: File,
    hash: [u8; 32],
    state: State,
    authority: Option<BudgetAuthority<'a>>,
}
struct BudgetAuthority<'a> {
    binding: &'a Binding,
    snapshot: MailSnapshot,
}

/// Immutable configuration commitment; the budget remains the only mutable ledger.
#[derive(Clone, Copy)]
pub(super) struct MailSnapshot {
    pub deployment: [u8; 32],
    pub instance: [u8; 32],
    pub revision: u64,
    pub hash: [u8; 32],
}
impl MailSnapshot {
    fn selection(self, sequence: u64, hash: [u8; 32]) -> Result<Selection, &'static str> {
        let revision = self
            .revision
            .checked_add(sequence)
            .ok_or("current_exhausted")?;
        let mut digest = Context::new(&SHA256);
        digest.update(b"Ekdys mail current snapshot\0\x01");
        digest.update(&self.deployment);
        digest.update(&self.revision.to_be_bytes());
        digest.update(&self.hash);
        digest.update(&sequence.to_be_bytes());
        digest.update(&hash);
        Ok(Selection {
            deployment: self.deployment,
            instance: self.instance,
            revision,
            hash: digest.finish().as_ref().try_into().expect("SHA256 size"),
        })
    }
}
impl<'a> Budget<'a> {
    pub(super) fn selection(&self, snapshot: MailSnapshot) -> Result<Selection, &'static str> {
        snapshot.selection(self.state.sequence, self.hash)
    }
    pub(super) fn bind(&mut self, binding: &'a Binding, snapshot: MailSnapshot) {
        self.authority = Some(BudgetAuthority { binding, snapshot });
    }
    fn target(record: &Path, account: &Target) -> Result<Target, &'static str> {
        let target = Target::open(&path(record)?, Role::MailBudget)?;
        if stamp(&target.directory)? != stamp(&account.directory)? {
            return Err("mail_configuration_changed");
        }
        Ok(target)
    }
    pub(super) fn ensure_missing(record: &Path, account: &Target) -> Result<(), &'static str> {
        if Self::target(record, account)?.exists()? {
            return Err("account_exists");
        }
        Ok(())
    }
    pub(super) fn open(
        record: &Path,
        account: &Target,
        key: &MailConfigurationKey,
        deployment: &[u8; 32],
        configuration: &[u8; 32],
    ) -> Result<Self, &'static str> {
        let target = Self::target(record, account)?;
        let (source, ciphertext) = target.read()?;
        let envelope: [u8; ENVELOPE] = parse_hex(&ciphertext).ok_or("mail_budget_invalid")?;
        let mut plain = Zeroizing::new([0; BYTES + 16]);
        let bytes = key
            .0
            .open_payload(DOMAIN, deployment, &envelope, &mut *plain)
            .map_err(|_| "mail_budget_integrity")?;
        let state = State::decode(bytes, configuration)?;
        if clock()? < state.highest {
            return Err("mail_budget_clock_regressed");
        }
        Ok(Self {
            target,
            source,
            hash: parse_hex(&record_hash(&ciphertext)).expect("own hash"),
            state,
            authority: None,
        })
    }
    pub(super) fn create(
        record: &Path,
        account: &Target,
        key: &MailConfigurationKey,
        deployment: &[u8; 32],
        configuration: &[u8; 32],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let target = Self::target(record, account)?;
        let mut secret = Zeroizing::new([0; 32]);
        SystemRandom::new()
            .fill(&mut *secret)
            .map_err(|_| "mail_budget_random")?;
        if *secret == [0; 32] {
            return Err("mail_budget_random");
        }
        let state = State {
            configuration: *configuration,
            key: secret,
            highest: clock()?,
            sequence: 1,
            entries: Vec::new(),
            verifications: Vec::new(),
        };
        let ciphertext = state.seal(key, deployment)?;
        target.create_checked(ciphertext.as_bytes(), check)?;
        let budget = Self::open(record, account, key, deployment, configuration)?;
        if !hash_matches(&ciphertext, &budget.hash) {
            return Err("mail_budget_unknown");
        }
        budget.confirm_empty()?;
        budget.current(check)
    }
    pub(super) fn confirm_empty(&self) -> Result<(), &'static str> {
        if self.state.sequence != 1
            || !self.state.entries.is_empty()
            || !self.state.verifications.is_empty()
        {
            return Err("mail_budget_initialization_rejected");
        }
        Ok(())
    }
    pub(super) fn current(
        &self,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        check()?;
        let (file, bytes) = self.target.read()?;
        if stamp(&file)? != stamp(&self.source)? || !hash_matches(&bytes, &self.hash) {
            return Err("mail_budget_changed");
        }
        if let Some(authority) = &self.authority {
            authority
                .binding
                .check(self.selection(authority.snapshot)?, check)?;
        }
        check()
    }
    pub(super) fn reserve(
        &mut self,
        key: &MailConfigurationKey,
        deployment: &[u8; 32],
        recipient: &str,
        clock: &Clock,
        limits: MailLimits,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.current(check)?;
        let elapsed = u64::try_from(clock.started.elapsed().as_millis())
            .map_err(|_| "mail_budget_clock_invalid")?;
        let now = bounded_time(self::clock()?, clock.wall, elapsed, self.state.highest)?;
        let next = self
            .state
            .reserve(now, self.state.mailbox(deployment, recipient), limits)?;
        self.publish(next, key, deployment, check)
    }
    pub(super) fn verification_mailbox(
        &self,
        deployment: &[u8; 32],
        recipient: &str,
    ) -> Zeroizing<[u8; 32]> {
        self.state.verification_mailbox(deployment, recipient)
    }
    pub(super) fn reserve_verification(
        &mut self,
        key: &MailConfigurationKey,
        deployment: &[u8; 32],
        mailbox: &[u8; 32],
        clock: &Clock,
        limits: MailLimits,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.current(check)?;
        let elapsed = u64::try_from(clock.started.elapsed().as_millis())
            .map_err(|_| "mail_budget_clock_invalid")?;
        let now = bounded_time(self::clock()?, clock.wall, elapsed, self.state.highest)?;
        let next = self.state.reserve_verification(now, mailbox, limits)?;
        self.publish(next, key, deployment, check)
    }
    fn publish(
        &mut self,
        next: State,
        key: &MailConfigurationKey,
        deployment: &[u8; 32],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let ciphertext = next.seal(key, deployment)?;
        let hash = parse_hex(&record_hash(&ciphertext)).expect("own hash");
        let selected = self
            .authority
            .as_ref()
            .map(|authority| {
                let selected = self.selection(authority.snapshot)?;
                let candidate = authority.snapshot.selection(next.sequence, hash)?;
                authority.binding.prepare(selected, candidate, check)?;
                Ok::<_, &'static str>(selected)
            })
            .transpose()?;
        let verify = || self.current(check);
        self.target
            .replace_checked(ciphertext.as_bytes(), &verify)
            .map_err(|e| match e {
                "account_cleanup_failed" | "account_unknown_cleanup_failed" => {
                    "mail_budget_unknown_cleanup_failed"
                }
                _ => "mail_budget_unknown",
            })?;
        let (file, bytes) = self.target.read().map_err(|_| "mail_budget_unknown")?;
        if !hash_matches(&bytes, &hash) {
            return Err("mail_budget_unknown");
        }
        self.source = file;
        self.hash = hash;
        self.state = next;
        if let (Some(authority), Some(selected)) = (&self.authority, selected) {
            authority
                .binding
                .complete(selected, check)
                .map_err(|_| "mail_budget_unknown")?;
        }
        self.current(check).map_err(|_| "mail_budget_unknown")
    }
}

#[cfg(test)]
mod tests;
