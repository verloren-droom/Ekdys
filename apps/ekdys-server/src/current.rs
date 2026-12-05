//! Independent deployment state. One encrypted record, original private-file transaction.
use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_peer::{
    Control, Service,
    current::{Operation, Request, Selection},
};
use ekdys_private::{
    envelope::ConfidentialKey,
    publication::{Policy, ReadFailure, Target},
};
use std::{
    fs::File,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

pub(crate) mod binding;
pub mod files;
pub mod input;
mod policy;
use policy::FilePolicy;
const DOMAIN: &[u8] = b"Ekdys independent current state\0\x01";
const PLAIN_BYTES: usize = 8 + 1 + 104 + 40;
const ENVELOPE_BYTES: usize = 32 + PLAIN_BYTES + 16;
pub const CIPHERTEXT_BYTES: usize = ENVELOPE_BYTES * 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct State {
    pub generation: u64,
    pub active: bool,
    pub selection: Selection,
    pub pending: Option<Selection>,
}
impl State {
    fn encode(self) -> Zeroizing<Vec<u8>> {
        let mut out = Zeroizing::new(Vec::with_capacity(PLAIN_BYTES));
        out.extend(self.generation.to_be_bytes());
        out.push(u8::from(self.active) | if self.pending.is_some() { 2 } else { 0 });
        out.extend(self.selection.deployment);
        out.extend(self.selection.instance);
        out.extend(self.selection.revision.to_be_bytes());
        out.extend(self.selection.hash);
        if let Some(candidate) = self.pending {
            out.extend(candidate.revision.to_be_bytes());
            out.extend(candidate.hash);
        } else {
            out.resize(PLAIN_BYTES, 0);
        }
        out
    }
    fn decode(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() != PLAIN_BYTES || bytes[8] > 3 {
            return Err("current_record_invalid");
        }
        let selection = Selection {
            deployment: bytes[9..41].try_into().expect("fixed record"),
            instance: bytes[41..73].try_into().expect("fixed record"),
            revision: u64::from_be_bytes(bytes[73..81].try_into().expect("fixed record")),
            hash: bytes[81..113].try_into().expect("fixed record"),
        };
        selection.validate().map_err(|_| "current_record_invalid")?;
        let pending = if bytes[8] & 2 != 0 {
            Some(
                selection
                    .candidate(
                        u64::from_be_bytes(bytes[113..121].try_into().expect("fixed record")),
                        bytes[121..].try_into().expect("fixed record"),
                    )
                    .map_err(|_| "current_record_invalid")?,
            )
        } else {
            if bytes[113..].iter().any(|b| *b != 0) {
                return Err("current_record_invalid");
            }
            None
        };
        let generation = u64::from_be_bytes(bytes[..8].try_into().expect("fixed record"));
        if generation == 0 {
            return Err("current_record_invalid");
        }
        Ok(Self {
            generation,
            active: bytes[8] & 1 != 0,
            selection,
            pending,
        })
    }
}
struct Active {
    target: Target<FilePolicy>,
    path: PathBuf,
    source: File,
    ciphertext: String,
    key: ConfidentialKey,
    state: State,
}
pub struct Authority(Option<Active>);
impl Authority {
    pub fn initialize(
        path: &Path,
        selection: Selection,
        key: Zeroizing<[u8; 32]>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        selection.validate()?;
        check()?;
        let key = checked_key(key)?;
        let target = Target::open(path, FilePolicy)?;
        target.lock()?;
        let state = State {
            generation: 1,
            active: true,
            selection,
            pending: None,
        };
        let ciphertext = seal(&key, state)?;
        target.create_checked(ciphertext.as_bytes(), check)?;
        let source = target.read().and_then(|(file, bytes)| {
            if bytes == ciphertext {
                Ok(file)
            } else {
                Err("current_commit_unknown")
            }
        })?;
        let owner = Self(Some(Active {
            target,
            path: path.into(),
            source,
            ciphertext,
            key,
            state,
        }));
        owner.current(check).map_err(|_| "current_commit_unknown")?;
        Ok(owner)
    }
    pub fn open(
        path: &Path,
        deployment: [u8; 32],
        expected_hash: [u8; 32],
        key: Zeroizing<[u8; 32]>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        check()?;
        let key = checked_key(key)?;
        let target = Target::open(path, FilePolicy)?;
        target.lock()?;
        let (source, ciphertext) = target.read()?;
        if hash(&ciphertext) != expected_hash {
            return Err("current_hash_mismatch");
        }
        let envelope: [u8; ENVELOPE_BYTES] =
            parse_hex(&ciphertext).ok_or("current_record_invalid")?;
        let mut plain = Zeroizing::new(vec![0; ENVELOPE_BYTES - 32]);
        let state = State::decode(
            key.open_payload(DOMAIN, &deployment, &envelope, &mut plain)
                .map_err(|_| "current_authentication_failed")?,
        )?;
        if state.selection.deployment != deployment {
            return Err("current_record_invalid");
        }
        let owner = Self(Some(Active {
            target,
            path: path.into(),
            source,
            ciphertext,
            key,
            state,
        }));
        owner.current(check)?;
        Ok(owner)
    }
    fn active(&self) -> Result<&Active, &'static str> {
        self.0.as_ref().ok_or("current_retired")
    }
    pub fn state(&self) -> Result<State, &'static str> {
        Ok(self.active()?.state)
    }
    pub fn record_hash(&self) -> Result<String, &'static str> {
        Ok(encode_hex(&hash(&self.active()?.ciphertext)))
    }
    fn current(&self, check: &dyn Fn() -> Result<(), &'static str>) -> Result<(), &'static str> {
        check()?;
        let active = self.active()?;
        let observed = Target::open(&active.path, FilePolicy)?;
        let (file, bytes) = observed.read()?;
        if identity(&observed.directory)? != identity(&active.target.directory)?
            || identity(&file)? != identity(&active.source)?
            || bytes != active.ciphertext
        {
            return Err("current_source_changed");
        }
        check()
    }
    fn require_current(
        &mut self,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let result = self.current(check);
        if result.is_err() {
            self.retire()?;
        }
        result
    }
    fn publish(
        &mut self,
        state: State,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let result = (|| {
            self.current(check)?;
            let active = self.active()?;
            let ciphertext = seal(&active.key, state)?;
            active
                .target
                .replace_checked(ciphertext.as_bytes(), &|| self.current(check))?;
            let (source, bytes) = active.target.read().map_err(|_| "current_commit_unknown")?;
            if bytes != ciphertext || check().is_err() {
                return Err("current_commit_unknown");
            }
            let active = self.0.as_mut().expect("retained current owner");
            active.source = source;
            active.ciphertext = ciphertext;
            active.state = state;
            self.current(check).map_err(|_| "current_commit_unknown")
        })();
        if result.is_err() {
            self.retire()
                .map_err(|_| "current_unknown_cleanup_failed")?;
        }
        result
    }
    /// Only trusted local management may activate a fresh instance or resolve a pending publication.
    /// The caller independently verifies the durable directory before selecting old/candidate.
    pub fn activate(
        &mut self,
        expected_generation: u64,
        selection: Selection,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        selection.validate()?;
        self.require_current(check)?;
        let old = self.state()?;
        let matches = |s: Selection| {
            s.deployment == selection.deployment
                && s.revision == selection.revision
                && s.hash == selection.hash
        };
        if old.generation != expected_generation
            || selection.instance == old.selection.instance
            || !(matches(old.selection) || old.pending.is_some_and(matches))
        {
            return Err("current_selection_rejected");
        }
        let generation = old.generation.checked_add(1).ok_or("current_exhausted")?;
        self.publish(
            State {
                generation,
                active: true,
                selection,
                pending: None,
            },
            check,
        )
    }
    pub fn revoke(
        &mut self,
        expected_generation: u64,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.require_current(check)?;
        let old = self.state()?;
        if old.generation != expected_generation {
            return Err("current_selection_rejected");
        }
        self.publish(
            State {
                generation: old.generation.checked_add(1).ok_or("current_exhausted")?,
                active: false,
                ..old
            },
            check,
        )
    }
    pub fn respond(
        &mut self,
        raw: &[u8],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        self.require_current(check)?;
        let request = Request::parse(raw)?;
        let state = self.state()?;
        let exact = state.active && request.selection == state.selection;
        let accepted = match request.operation {
            Operation::Check => exact && state.pending.is_none(),
            Operation::Prepare => {
                if !exact || state.pending.is_some() {
                    false
                } else {
                    self.publish(
                        State {
                            pending: request.candidate,
                            ..state
                        },
                        check,
                    )?;
                    true
                }
            }
            Operation::CheckPrepared => {
                exact && request.candidate.is_some() && request.candidate == state.pending
            }
            Operation::Complete => match request.candidate {
                Some(candidate) if exact && Some(candidate) == state.pending => {
                    self.publish(
                        State {
                            selection: candidate,
                            pending: None,
                            ..state
                        },
                        check,
                    )?;
                    true
                }
                _ => false,
            },
        };
        self.require_current(check)?;
        Ok(request.response(accepted))
    }
    pub fn serve(
        &mut self,
        service: &mut Service<'_>,
        control: &Control<'_>,
    ) -> Result<(), &'static str> {
        if !service.has_scope(ekdys_peer::current::SCOPE) {
            return Err("peer_scope_mismatch");
        }
        // Stopping an idle listener is not a state-source failure. During an
        // actual request, respond still checks cancellation around publication.
        control.check_release()?;
        self.require_current(&|| Ok(()))?;
        service.respond(
            &control.with_limit(ekdys_peer::current::MAX_BYTES),
            |request| self.respond(request, &|| control.check_release()),
        )
    }
    fn retire(&mut self) -> Result<(), &'static str> {
        if let Some(active) = self.0.take() {
            active.target.release()?;
        }
        Ok(())
    }
    pub fn close(mut self) -> Result<(), &'static str> {
        self.retire()
    }
}
fn checked_key(bytes: Zeroizing<[u8; 32]>) -> Result<ConfidentialKey, &'static str> {
    let key = ConfidentialKey::new(bytes);
    if key.matches_key(&[0; 32]) {
        return Err("current_key_invalid");
    }
    Ok(key)
}
fn hash(bytes: &str) -> [u8; 32] {
    ring::digest::digest(&ring::digest::SHA256, bytes.as_bytes())
        .as_ref()
        .try_into()
        .expect("SHA256")
}
fn identity(file: &File) -> Result<(u64, u64), &'static str> {
    let m = file.metadata().map_err(|_| "current_unavailable")?;
    Ok((m.dev(), m.ino()))
}
fn seal(key: &ConfidentialKey, state: State) -> Result<String, &'static str> {
    let mut envelope = [0; ENVELOPE_BYTES];
    key.seal_payload(
        DOMAIN,
        &state.selection.deployment,
        &mut state.encode(),
        &mut envelope,
    )
    .map_err(|_| "current_protection_failed")?;
    Ok(encode_hex(&envelope))
}
#[cfg(test)]
mod tests;
