//! Encrypted reservations under the original directory lease. A reservation is
//! durable before authentication work; closing/reopening never refunds it.
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

const DOMAIN: &[u8] = b"Ekdys ordinary account attempts\0\x01";
const BYTES: usize = 512;
const ENVELOPE: usize = BYTES + 48;
pub(crate) const CIPHERTEXT_CHARS: usize = ENVELOPE * 2;
const RETENTION_MS: u64 = 300_000;
const CAPACITY: usize = 40;
const TIMES_END: usize = 56 + CAPACITY * 8;

fn path(record: &Path) -> Result<PathBuf, &'static str> {
    let mut name = record
        .file_name()
        .ok_or("account_invalid_target")?
        .to_os_string();
    name.push(".attempts.enc");
    Ok(record.with_file_name(name))
}
fn clock() -> Result<u64, &'static str> {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "user_login_clock_invalid")?
            .as_millis(),
    )
    .map_err(|_| "user_login_clock_invalid")
}

fn bounded_time(wall: u64, anchor: u64, elapsed: u64, highest: u64) -> Result<u64, &'static str> {
    if wall < highest {
        return Err("user_login_clock_regressed");
    }
    let projected = anchor
        .checked_add(elapsed)
        .ok_or("user_login_clock_invalid")?;
    Ok(wall.min(projected))
}

#[derive(Clone)]
pub(super) struct State {
    directory: [u8; 32],
    highest: u64,
    sequence: u64,
    times: Vec<u64>,
    pub(super) limits: UserLimits,
}
impl State {
    pub(super) fn sequence(&self) -> u64 {
        self.sequence
    }
    fn encode(&self) -> Zeroizing<[u8; BYTES]> {
        let mut bytes = Zeroizing::new([0; BYTES]);
        bytes[0] = 1;
        bytes[2] = self.limits.login_attempts;
        bytes[4..6].copy_from_slice(&self.limits.login_window_seconds.to_be_bytes());
        bytes[6..8].copy_from_slice(&self.limits.session_lifetime_seconds.to_be_bytes());
        bytes[1] = self.times.len() as u8;
        bytes[8..16].copy_from_slice(&self.highest.to_be_bytes());
        bytes[16..24].copy_from_slice(&self.sequence.to_be_bytes());
        bytes[24..56].copy_from_slice(&self.directory);
        for (slot, time) in bytes[56..TIMES_END]
            .as_chunks_mut::<8>()
            .0
            .iter_mut()
            .zip(&self.times)
        {
            slot.copy_from_slice(&time.to_be_bytes());
        }
        bytes
    }
    fn decode(bytes: &[u8], directory: &[u8; 32]) -> Result<Self, &'static str> {
        let invalid = "user_login_budget_invalid";
        if bytes.len() != BYTES
            || bytes[0] != 1
            || usize::from(bytes[1]) > CAPACITY
            || bytes[3] != 0
            || bytes[24..56] != *directory
            || bytes[TIMES_END..].iter().any(|b| *b != 0)
        {
            return Err(invalid);
        }
        let limits = UserLimits {
            login_attempts: bytes[2],
            login_window_seconds: u16::from_be_bytes(bytes[4..6].try_into().unwrap()),
            session_lifetime_seconds: u16::from_be_bytes(bytes[6..8].try_into().unwrap()),
        }
        .validate()
        .map_err(|_| invalid)?;
        let count = usize::from(bytes[1]);
        let highest = u64::from_be_bytes(bytes[8..16].try_into().expect("fixed time"));
        let sequence = u64::from_be_bytes(bytes[16..24].try_into().expect("fixed sequence"));
        if highest == 0 || sequence == 0 || bytes[56 + count * 8..TIMES_END].iter().any(|b| *b != 0)
        {
            return Err(invalid);
        }
        let times: Vec<u64> = bytes[56..56 + count * 8]
            .as_chunks::<8>()
            .0
            .iter()
            .map(|v| u64::from_be_bytes(*v))
            .collect();
        if times
            .iter()
            .any(|t| *t == 0 || *t > highest || highest - *t >= RETENTION_MS)
            || !times.is_sorted()
            || sequence <= count as u64
            || times.last().is_some_and(|time| *time != highest)
        {
            return Err(invalid);
        }
        Ok(Self {
            directory: *directory,
            highest,
            sequence,
            times,
            limits,
        })
    }
    fn reserve(&self, now: u64) -> Result<Self, &'static str> {
        if now < self.highest {
            return Err("user_login_clock_regressed");
        }
        let mut next = self.clone();
        next.times.retain(|t| now - t < RETENTION_MS);
        if next.times.len() >= CAPACITY
            || next
                .times
                .iter()
                .filter(|t| now - **t < u64::from(next.limits.login_window_seconds) * 1000)
                .count()
                >= usize::from(next.limits.login_attempts)
        {
            return Err("user_login_rate_limited");
        }
        next.sequence = next
            .sequence
            .checked_add(1)
            .ok_or("user_login_budget_exhausted")?;
        next.highest = now;
        next.times.push(now);
        Ok(next)
    }
    pub(super) fn seal(
        &self,
        key: &UserDirectoryKey,
        deployment: &[u8; 32],
    ) -> Result<String, &'static str> {
        let mut plain = self.encode();
        let mut envelope = [0; ENVELOPE];
        key.0
            .seal_payload(DOMAIN, deployment, &mut *plain, &mut envelope)
            .map_err(|_| "user_login_budget_encryption")?;
        Ok(encode_hex(&envelope))
    }
}

pub(super) struct Budget {
    target: Target,
    source: File,
    path: PathBuf,
    hash: [u8; 32],
    pub(super) state: State,
    started: Instant,
    wall: u64,
}
impl Budget {
    pub(super) fn selection(&self) -> (u64, [u8; 32]) {
        (self.state.sequence, self.hash)
    }
    pub(super) fn ensure_missing(record: &Path) -> Result<(), &'static str> {
        if Target::open(&path(record)?, Role::UserAttempts)?.exists()? {
            return Err("account_exists");
        }
        Ok(())
    }
    pub(super) fn open(
        record: &Path,
        account: &Target,
        key: &UserDirectoryKey,
        deployment: &[u8; 32],
        directory: &[u8; 32],
    ) -> Result<Self, &'static str> {
        let path = path(record)?;
        let target = Target::open(&path, Role::UserAttempts)?;
        if identity(&target.directory)? != identity(&account.directory)? {
            return Err("account_source_changed");
        }
        let (source, ciphertext) = target.read()?;
        let envelope: [u8; ENVELOPE] = parse_hex(&ciphertext).ok_or("user_login_budget_invalid")?;
        let mut plain = Zeroizing::new([0; ENVELOPE - 32]);
        let bytes = key
            .0
            .open_payload(DOMAIN, deployment, &envelope, &mut *plain)
            .map_err(|_| "user_login_budget_authentication")?;
        let state = State::decode(bytes, directory)?;
        let wall = clock()?;
        if wall < state.highest {
            return Err("user_login_clock_regressed");
        }
        Ok(Self {
            target,
            source,
            path,
            hash: parse_hex(&record_hash(&ciphertext)).expect("own hash"),
            state,
            started: Instant::now(),
            wall,
        })
    }
    pub(super) fn create(
        record: &Path,
        account: &Target,
        key: &UserDirectoryKey,
        deployment: &[u8; 32],
        directory: &[u8; 32],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        let target = Target::open(&path(record)?, Role::UserAttempts)?;
        if identity(&target.directory)? != identity(&account.directory)? {
            return Err("account_source_changed");
        }
        let state = State {
            directory: *directory,
            highest: clock()?,
            sequence: 1,
            times: Vec::new(),
            limits: UserLimits::default(),
        };
        let ciphertext = state.seal(key, deployment)?;
        check()?;
        target.create_checked(ciphertext.as_bytes(), check)?;
        let budget = Self::open(record, account, key, deployment, directory)?;
        if budget.state.sequence != 1
            || !budget.state.times.is_empty()
            || record_hash(&ciphertext) != encode_hex(&budget.hash)
        {
            return Err("user_login_budget_unknown");
        }
        budget.current(check)?;
        Ok(budget)
    }
    pub(super) fn finish_initialization(
        record: &Path,
        account: &Target,
        key: &UserDirectoryKey,
        deployment: &[u8; 32],
        directory: &[u8; 32],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        check()?;
        let target = Target::open(&path(record)?, Role::UserAttempts)?;
        if target.exists()? {
            let budget = Self::open(record, account, key, deployment, directory)?;
            budget.confirm_empty(check)?;
            Ok(budget)
        } else {
            Self::create(record, account, key, deployment, directory, check)
                .map_err(initialization_error)
        }
    }
    pub(super) fn now(&self) -> Result<u64, &'static str> {
        let elapsed = u64::try_from(self.started.elapsed().as_millis())
            .map_err(|_| "user_login_clock_invalid")?;
        bounded_time(clock()?, self.wall, elapsed, self.state.highest)
    }
    pub(super) fn current(
        &self,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        check_record(
            &self.target,
            &self.source,
            &self.path,
            &self.hash,
            Role::UserAttempts,
            check,
        )?;
        self.now().map(|_| ())
    }
    pub(super) fn prepare_charge(
        &self,
        key: &UserDirectoryKey,
        deployment: &[u8; 32],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(State, String), &'static str> {
        self.current(check)?;
        let next = self.state.reserve(self.now()?)?;
        let ciphertext = next.seal(key, deployment)?;
        Ok((next, ciphertext))
    }
    pub(super) fn prepare_limits(
        &self,
        limits: UserLimits,
        key: &UserDirectoryKey,
        deployment: &[u8; 32],
    ) -> Result<(State, String), &'static str> {
        let mut next = self.state.clone();
        next.limits = limits.validate()?;
        next.sequence = next
            .sequence
            .checked_add(1)
            .ok_or("user_login_budget_exhausted")?;
        let ciphertext = next.seal(key, deployment)?;
        Ok((next, ciphertext))
    }
    pub(super) fn publish(
        &mut self,
        next: State,
        ciphertext: String,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        // Once replacement begins, any loss of observation may have consumed a
        // slot. Fail closed before KDF/signing; never restore or refund it.
        let result = (|| {
            self.target
                .replace_checked(ciphertext.as_bytes(), &|| self.current(check))?;
            let (source, actual) = self.target.read()?;
            if actual != ciphertext {
                return Err("user_login_budget_unknown");
            }
            self.source = source;
            self.hash = parse_hex(&record_hash(&ciphertext)).expect("own hash");
            self.state = next;
            self.current(check)
        })();
        result.map_err(|error| {
            if error.contains("cleanup_failed") {
                "user_login_budget_unknown_cleanup_failed"
            } else {
                "user_login_budget_unknown"
            }
        })
    }
    pub(super) fn confirm_empty(
        &self,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        if self.state.sequence != 1 || !self.state.times.is_empty() {
            return Err("user_login_budget_not_initial");
        }
        self.current(check)?;
        self.target
            .synchronize(&self.source)
            .map_err(|_| "user_login_budget_unknown")?;
        self.current(check)
    }
}

impl UserDirectory {
    pub(super) fn login_attempt(&mut self, control: &MailControl<'_>) -> Result<(), &'static str> {
        let active = self.0.as_mut().ok_or("user_directory_retired")?;
        let result = (|| {
            let (next, ciphertext) =
                active
                    .budget
                    .prepare_charge(&active.key, &active.deployment, &|| check(control))?;
            active.publish_budget(next, ciphertext, &|| check(control))
        })();
        match result {
            Err("user_login_rate_limited") => result,
            Err(_) => self.retire_on_failure(result),
            Ok(()) if Arc::strong_count(&self.active()?.instance) > 64 => Err("user_sessions_full"),
            Ok(()) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
