use crate::{KeyOwner, ProtectionError, key::MemoryKey};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_KEY_OWNER: AtomicU64 = AtomicU64::new(1);

impl KeyOwner {
    /// Create a fresh locked key. Creation never grants Host authorization.
    pub fn new() -> Result<Self, ProtectionError> {
        let identity = NEXT_KEY_OWNER
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| ProtectionError::GenerationExhausted)?;
        Ok(Self {
            identity,
            key: MemoryKey::new()?,
            bound: false,
            unlocked: false,
            epoch: 0,
        })
    }

    /// Trusted control-plane operation, never exposed to a plugin.
    pub fn unlock(&mut self) -> Result<(), ProtectionError> {
        if !self.unlocked {
            self.epoch = self
                .epoch
                .checked_add(1)
                .ok_or(ProtectionError::GenerationExhausted)?;
            self.unlocked = true;
        }
        Ok(())
    }

    /// Refuse new operations and pending results; retain the same key and nonce sequence.
    pub fn lock(&mut self) {
        self.unlocked = false;
    }
}
