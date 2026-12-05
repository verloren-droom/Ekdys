//! One explicit deployment scope for all original control-file owners.
//! The scope stores only independently selected paths and ciphertext hashes;
//! private_file remains the sole publisher and each domain keeps authentication.
use super::binding::Binding;
use crate::private_file::Role;
use ekdys_core::{
    JsonObject,
    encoding::{encode_hex, parse_hex},
};
use ekdys_peer::current::{Client, Selection};
use ring::{
    digest::{Context, SHA256, digest},
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread::ThreadId,
    time::Instant,
};

// Accommodate the original 256-segment authorization archive plus control files.
const MAX_FILES: usize = 512;
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FileSelection {
    path: PathBuf,
    role: Role,
    /// None permits only an explicitly selected, currently absent destination.
    hash: Option<String>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u8,
    files: Vec<FileSelection>,
}
/// Clones share the same monotonic state and do not create another activation.
#[derive(Clone)]
pub struct Files(Arc<Mutex<State>>);
struct State {
    manifest: Manifest,
    selected: Selection,
    binding: Option<Binding>,
    deadline: Instant,
    retired: bool,
    pending: Option<(ThreadId, usize, Option<String>, Selection)>,
}
thread_local! { static ACTIVE:RefCell<Option<Files>>=const { RefCell::new(None) }; }
impl Files {
    pub fn prepare(
        deployment: &str,
        revision: u64,
        expected: &str,
        bytes: &[u8],
        deadline: Instant,
    ) -> Result<Self, &'static str> {
        if bytes.len() > MAX_MANIFEST_BYTES || deadline <= Instant::now() {
            return Err("current_files_invalid");
        }
        let JsonObject(mut manifest): JsonObject<Manifest> =
            serde_json::from_slice(bytes).map_err(|_| "current_files_invalid")?;
        if manifest.version != 1 || manifest.files.is_empty() || manifest.files.len() > MAX_FILES {
            return Err("current_files_invalid");
        }
        for file in &mut manifest.files {
            let path = normalize(&file.path)?;
            if path != file.path
                || file
                    .hash
                    .as_ref()
                    .is_some_and(|h| parse_hex::<32>(h).is_none_or(|v| v == [0; 32]))
            {
                return Err("current_files_invalid");
            }
        }
        manifest.files.sort_by(|a, b| a.path.cmp(&b.path));
        if manifest
            .files
            .windows(2)
            .any(|pair| pair[0].path == pair[1].path)
        {
            return Err("current_files_invalid");
        }
        let hash = manifest_hash(&manifest)?;
        if parse_hex::<32>(expected) != Some(hash) {
            return Err("current_files_mismatch");
        }
        let mut instance = [0; 32];
        SystemRandom::new()
            .fill(&mut instance)
            .map_err(|_| "current_random_failed")?;
        let selected = Selection {
            deployment: parse_hex(deployment).ok_or("current_selection_invalid")?,
            instance,
            revision,
            hash,
        };
        selected.validate()?;
        Ok(Self(Arc::new(Mutex::new(State {
            manifest,
            selected,
            binding: None,
            deadline,
            retired: false,
            pending: None,
        }))))
    }
    pub fn deadline(&self) -> Result<Instant, &'static str> {
        Ok(self.0.lock().map_err(|_| "current_files_retired")?.deadline)
    }
    pub fn selection(&self) -> Result<Selection, &'static str> {
        Ok(self.0.lock().map_err(|_| "current_files_retired")?.selected)
    }
    pub fn bind(&self, client: Client) -> Result<(), &'static str> {
        let mut state = self.0.lock().map_err(|_| "current_files_retired")?;
        if state.binding.is_some() {
            return Err("current_already_bound");
        }
        state.binding = Some(Binding::new(client));
        state.check()
    }
    pub fn check(&self) -> Result<(), &'static str> {
        self.0.lock().map_err(|_| "current_files_retired")?.check()
    }
    pub fn check_until(&self, deadline: Instant) -> Result<(), &'static str> {
        self.0
            .lock()
            .map_err(|_| "current_files_retired")?
            .check_until(deadline)
    }
    pub fn receipt(&self) -> Result<serde_json::Value, &'static str> {
        let mut state = self.0.lock().map_err(|_| "current_files_retired")?;
        state.check()?;
        Ok(
            serde_json::json!({"state":"current-files","instance":encode_hex(&state.selected.instance),"revision":state.selected.revision,"hash":encode_hex(&state.selected.hash),"manifest":state.manifest}),
        )
    }
    /// Install explicitly at a trusted command/thread boundary. Targets capture
    /// this exact owner; nested scopes cannot replace its deployment authority.
    pub fn run<T>(&self, operation: impl FnOnce() -> T) -> Result<T, &'static str> {
        let installed = ACTIVE.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.is_some() {
                false
            } else {
                *slot = Some(self.clone());
                true
            }
        });
        if !installed {
            return Err("current_scope_already_active");
        }
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                ACTIVE.with(|slot| slot.borrow_mut().take());
            }
        }
        let _reset = Reset;
        self.check()?;
        Ok(operation())
    }
    pub(crate) fn target(&self, path: &Path, role: Role) -> Result<FileGuard, &'static str> {
        let path = normalize(path)?;
        let state = self.0.lock().map_err(|_| "current_files_retired")?;
        let index = state
            .manifest
            .files
            .iter()
            .position(|file| file.path == path && file.role == role)
            .ok_or("current_file_unselected")?;
        Ok(FileGuard {
            files: self.clone(),
            index,
        })
    }
}
impl State {
    fn check(&mut self) -> Result<(), &'static str> {
        self.check_until(self.deadline)
    }
    fn check_until(&mut self, deadline: Instant) -> Result<(), &'static str> {
        if self.retired {
            return Err("current_files_retired");
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.0 != std::thread::current().id())
        {
            return Err("current_files_busy");
        }
        let deadline = self.deadline.min(deadline);
        let check = || {
            if Instant::now() < deadline {
                Ok(())
            } else {
                Err("current_files_deadline")
            }
        };
        let result = self
            .binding
            .as_ref()
            .ok_or("current_binding_required")
            .and_then(|binding| binding.check(self.selected, &check));
        if result.is_err() {
            self.retired = true;
        }
        result
    }
}
pub fn active() -> Option<Files> {
    ACTIVE.with(|slot| slot.borrow().clone())
}
pub fn check() -> Result<(), &'static str> {
    active().map_or(Ok(()), |files| files.check())
}
pub(crate) struct FileGuard {
    files: Files,
    index: usize,
}
impl FileGuard {
    pub(crate) fn related(&self, path: &Path, role: Role) -> Result<Self, &'static str> {
        self.files.target(path, role)
    }

    pub fn retire(&self) {
        if let Ok(mut state) = self.files.0.lock() {
            state.retired = true;
        }
    }

    pub fn verify(&self, bytes: Option<&[u8]>) -> Result<(), &'static str> {
        let mut state = self.files.0.lock().map_err(|_| "current_files_retired")?;
        state.check()?;
        let observed = bytes.map(|raw| encode_hex(digest(&SHA256, raw).as_ref()));
        if state.manifest.files[self.index].hash != observed {
            state.retired = true;
            return Err("current_file_mismatch");
        }
        Ok(())
    }
    pub fn publish(
        &self,
        bytes: Option<&[u8]>,
        check: &dyn Fn() -> Result<(), &'static str>,
        write: impl FnOnce(&dyn Fn() -> Result<(), &'static str>) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        check()?;
        {
            let mut state = self.files.0.lock().map_err(|_| "current_files_retired")?;
            state.check()?;
            if state.pending.is_some() {
                return Err("current_files_busy");
            }
            let hash = bytes.map(|raw| encode_hex(digest(&SHA256, raw).as_ref()));
            let previous =
                std::mem::replace(&mut state.manifest.files[self.index].hash, hash.clone());
            let candidate_hash = manifest_hash(&state.manifest);
            state.manifest.files[self.index].hash = previous;
            let candidate = state.selected.candidate(
                state
                    .selected
                    .revision
                    .checked_add(1)
                    .ok_or("current_revision_exhausted")?,
                candidate_hash?,
            )?;
            state.pending = Some((std::thread::current().id(), self.index, hash, candidate));
            let deadline = state.deadline;
            let live = || {
                if Instant::now() < deadline {
                    Ok(())
                } else {
                    Err("current_files_deadline")
                }
            };
            let prepared = state
                .binding
                .as_ref()
                .ok_or("current_binding_required")?
                .prepare(state.selected, candidate, &live);
            if let Err(error) = prepared {
                state.retired = true;
                return Err(error);
            }
        }
        // Never hold the scope mutex while the original owner rechecks files.
        let result = write(&|| {
            check()?;
            self.files.check()
        });
        let mut state = self.files.0.lock().map_err(|_| "current_files_retired")?;
        if let Err(error) = result {
            state.retired = true;
            return Err(if error.contains("cleanup_failed") {
                "current_files_unknown_cleanup_failed"
            } else {
                "current_files_unknown"
            });
        }
        let deadline = state.deadline;
        let live = || {
            if Instant::now() < deadline {
                Ok(())
            } else {
                Err("current_files_deadline")
            }
        };
        let completed = state
            .binding
            .as_ref()
            .ok_or("current_binding_required")?
            .complete(state.selected, &live);
        if completed.is_err() {
            state.retired = true;
            return Err("current_files_unknown");
        }
        let (_, index, hash, candidate) = state.pending.take().ok_or("current_files_retired")?;
        state.manifest.files[index].hash = hash;
        state.selected = candidate;
        state.check().map_err(|_| "current_files_unknown")
    }
}
fn normalize(path: &Path) -> Result<PathBuf, &'static str> {
    let absolute = std::path::absolute(path).map_err(|_| "current_files_invalid")?;
    let parent = absolute.parent().ok_or("current_files_invalid")?;
    let parent = std::fs::canonicalize(parent).map_err(|_| "current_files_invalid")?;
    Ok(parent.join(absolute.file_name().ok_or("current_files_invalid")?))
}
/// Verify that a stopped owner's receipt differs from the selected manifest
/// only at its previously approved authorization file.
pub fn confirmed_authorization_hash(
    receipt: &serde_json::Value,
    previous_manifest: &str,
    path: &Path,
    previous_state: &str,
) -> Option<String> {
    let mut manifest: Manifest = serde_json::from_value(receipt.get("manifest")?.clone()).ok()?;
    if encode_hex(&manifest_hash(&manifest).ok()?) != receipt.get("hash")?.as_str()? {
        return None;
    }
    let path = normalize(path).ok()?;
    let entry = manifest
        .files
        .iter_mut()
        .find(|entry| entry.role == Role::AuthorizationState && entry.path == path)?;
    let next = entry.hash.replace(previous_state.to_owned())?;
    (parse_hex::<32>(&next).is_some()
        && encode_hex(&manifest_hash(&manifest).ok()?) == previous_manifest)
        .then_some(next)
}

fn manifest_hash(manifest: &Manifest) -> Result<[u8; 32], &'static str> {
    let bytes = serde_json::to_vec(manifest).map_err(|_| "current_files_invalid")?;
    let mut context = Context::new(&SHA256);
    context.update(b"Ekdys deployment control files\0\x01");
    context.update(&bytes);
    Ok(context.finish().as_ref().try_into().expect("SHA256"))
}

#[cfg(test)]
mod tests;
