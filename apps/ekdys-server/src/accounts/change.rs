//! One lease-owning credential transaction for passwords and recovery authority.
use super::*;
use std::os::unix::fs::MetadataExt;
use std::time::Instant;

const RECOVERY_DOMAIN: &[u8] = b"Ekdys administrator credential recovery\0\x01";
const AUTHORITY_DOMAIN: &[u8] = b"Ekdys administrator recovery authority rotation\0\x01";

/// In-memory candidate. Dropping or failing delivery never changes the record.
/// Only successful delivery transfers ownership to the commit-capable type.
pub struct PreparedAdministratorChange {
    change: AdministratorChange,
    password: Option<Zeroizing<String>>,
}
impl PreparedAdministratorChange {
    pub(super) fn with_authority(mut self, current: Option<super::current::Current>) -> Self {
        self.change.current_authority = current;
        self
    }
    pub(super) fn expires_at(mut self, expires: Instant) -> Self {
        self.change.expires = Some(expires);
        self
    }
    pub fn deliver(self, output: impl Write) -> Result<AdministratorChange, &'static str> {
        self.change.check(&|| Ok(()))?;
        let previous = encode_hex(&self.change.original_hash);
        let recovery_message = self
            .change
            .recovery
            .as_ref()
            .map(|proof| encode_hex(&proof.message));
        let replacement = self
            .change
            .recovery
            .as_ref()
            .and_then(|proof| proof.keys.replacement.as_ref())
            .map(|key| encode_hex(key));
        deliver_credentials(
            output,
            &self.change.administrator,
            self.password.as_deref().map(String::as_str),
            Some(&previous),
            recovery_message.as_deref(),
            replacement.as_deref(),
            "account_proposal_failed",
        )?;
        Ok(self.change)
    }
}

/// The original directory lease, source descriptor and exact delivered candidate.
/// No password, secret signing key, parallel current selector or authority table.
pub struct AdministratorChange {
    target: Target,
    source: File,
    original_hash: [u8; 32],
    candidate_hash: [u8; 32],
    ciphertext: String,
    administrator: Administrator,
    recovery: Option<RecoveryApproval>,
    expires: Option<Instant>,
    current_authority: Option<super::current::Current>,
}
struct RecoveryApproval {
    keys: RecoveryKeys,
    message: Vec<u8>,
}
struct RecoveryKeys {
    current: [u8; 32],
    replacement: Option<[u8; 32]>,
}
impl AdministratorPlan {
    /// Transfer the selected record's recovery authority with BOTH signatures.
    /// No account password or signing private key is requested or retained.
    pub fn prepare_recovery_rotation(
        &self,
        path: &Path,
        key: AccountKey,
        replacement: RecoveryKey,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<PreparedAdministratorChange, &'static str> {
        let loaded = self.load(path, &key, check)?;
        self.prepare_loaded_recovery_rotation(loaded, &key, replacement, check)
    }

    pub(super) fn prepare_loaded_recovery_rotation(
        &self,
        mut loaded: Loaded,
        key: &AccountKey,
        replacement: RecoveryKey,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<PreparedAdministratorChange, &'static str> {
        let current = loaded.plaintext[RECOVERY].try_into().unwrap();
        if current == replacement.0 {
            return Err("account_recovery_unchanged");
        }
        loaded.plaintext[RECOVERY].copy_from_slice(&replacement.0);
        self.prepare_candidate(
            loaded,
            key,
            false,
            Some(RecoveryKeys {
                current,
                replacement: Some(replacement.0),
            }),
            check,
        )
    }

    /// Some(password) rotates after authentication; None prepares independent
    /// recovery, whose signed approval remains mandatory at final commit.
    pub fn prepare_change(
        &self,
        path: &Path,
        key: AccountKey,
        password: Option<&str>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<PreparedAdministratorChange, &'static str> {
        if let Some(password) = password {
            validate_password(password)?;
        }
        let loaded = self.load(path, &key, check)?;
        self.prepare_loaded_change(loaded, &key, password, check)
    }

    pub(super) fn prepare_loaded_change(
        &self,
        loaded: Loaded,
        key: &AccountKey,
        password: Option<&str>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<PreparedAdministratorChange, &'static str> {
        if let Some(password) = password {
            verify_password(&*loaded.plaintext, password, check)?;
        }
        let recovery = password.is_none().then(|| RecoveryKeys {
            current: loaded.plaintext[RECOVERY].try_into().unwrap(),
            replacement: None,
        });
        self.prepare_candidate(loaded, key, true, recovery, check)
    }

    fn prepare_candidate(
        &self,
        mut loaded: Loaded,
        key: &AccountKey,
        change_password: bool,
        recovery: Option<RecoveryKeys>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<PreparedAdministratorChange, &'static str> {
        let next = revision(&*loaded.plaintext)
            .checked_add(1)
            .ok_or("account_revision_exhausted")?;
        loaded.plaintext[REVISION].copy_from_slice(&next.to_be_bytes());
        let password = if change_password {
            Some(replace_password(&mut *loaded.plaintext)?)
        } else {
            None
        };
        check()?;
        // Extract metadata before in-place AEAD replaces plaintext with ciphertext.
        let mut administrator = metadata(&*loaded.plaintext, String::new());
        let id: [u8; 16] = loaded.plaintext[ID].try_into().unwrap();
        let ciphertext = seal(key, &self.deployment, &mut *loaded.plaintext)?;
        let candidate_hash: [u8; 32] = digest(&SHA256, ciphertext.as_bytes())
            .as_ref()
            .try_into()
            .unwrap();
        administrator.record_hash = encode_hex(&candidate_hash);
        let recovery = recovery.map(|keys| {
            let authority = keys.replacement.is_some();
            let domain = if authority {
                AUTHORITY_DOMAIN
            } else {
                RECOVERY_DOMAIN
            };
            let mut message = Vec::with_capacity(domain.len() + if authority { 176 } else { 96 });
            message.extend_from_slice(domain);
            message.extend_from_slice(&self.deployment);
            if authority {
                message.extend_from_slice(&id);
            }
            message.extend_from_slice(&loaded.hash);
            message.extend_from_slice(&candidate_hash);
            if let Some(replacement) = keys.replacement {
                message.extend_from_slice(&keys.current);
                message.extend_from_slice(&replacement);
            }
            RecoveryApproval { keys, message }
        });
        check()?;
        Ok(PreparedAdministratorChange {
            change: AdministratorChange {
                target: loaded.target,
                source: loaded.file,
                original_hash: loaded.hash,
                candidate_hash,
                ciphertext,
                administrator,
                recovery,
                expires: None,
                current_authority: None,
            },
            password,
        })
    }
}
impl AdministratorChange {
    fn check(&self, check: &dyn Fn() -> Result<(), &'static str>) -> Result<(), &'static str> {
        check()?;
        if self
            .expires
            .is_some_and(|expires| Instant::now() >= expires)
        {
            return Err("account_session_expired");
        }
        if let Some(current) = &self.current_authority {
            current.check(check)?;
        }
        Ok(())
    }
    /// Consume one delivered candidate. ACK must identify this exact ciphertext;
    /// recovery additionally binds the independent signature to both selections.
    pub fn commit(
        self,
        acknowledged_hash: &[u8; 32],
        signature: Option<&[u8; 64]>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Administrator, &'static str> {
        self.commit_proofs(acknowledged_hash, signature, None, check)
    }

    /// The current authority approves this exact transfer; the replacement
    /// independently proves possession. Neither proof alone can publish it.
    pub fn commit_recovery_rotation(
        self,
        acknowledged_hash: &[u8; 32],
        current_signature: &[u8; 64],
        replacement_signature: &[u8; 64],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Administrator, &'static str> {
        self.commit_proofs(
            acknowledged_hash,
            Some(current_signature),
            Some(replacement_signature),
            check,
        )
    }

    fn commit_proofs(
        self,
        acknowledged_hash: &[u8; 32],
        signature: Option<&[u8; 64]>,
        replacement_signature: Option<&[u8; 64]>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Administrator, &'static str> {
        self.check(check)?;
        if !bool::from(self.candidate_hash.ct_eq(acknowledged_hash)) {
            return Err("account_confirmation_invalid");
        }
        match (&self.recovery, signature, replacement_signature) {
            (Some(proof), Some(signature), replacement_signature) => {
                match (&proof.keys.replacement, replacement_signature) {
                    (Some(key), Some(signature)) => {
                        UnparsedPublicKey::new(&ED25519, key)
                            .verify(&proof.message, signature)
                            .map_err(|_| "account_recovery_unauthorized")?;
                    }
                    (None, None) => {}
                    _ => return Err("account_confirmation_invalid"),
                }
                UnparsedPublicKey::new(&ED25519, proof.keys.current)
                    .verify(&proof.message, signature)
                    .map_err(|_| "account_recovery_unauthorized")?;
            }
            (None, None, None) => {}
            _ => return Err("account_confirmation_invalid"),
        }
        if let Some(current) = &self.current_authority {
            let candidate = current
                .selected
                .candidate(self.administrator.credential_revision, self.candidate_hash)?;
            current
                .binding
                .prepare(current.selected, candidate, check)?;
        }
        self.target
            .replace_checked(self.ciphertext.as_bytes(), &|| {
                self.check(check)?;
                let (current, ciphertext) = self.target.read()?;
                let original = self.source.metadata().map_err(|_| "account_unavailable")?;
                let current = current.metadata().map_err(|_| "account_unavailable")?;
                if original.dev() != current.dev()
                    || original.ino() != current.ino()
                    || !hash_matches(&ciphertext, &self.original_hash)
                {
                    return Err("account_source_changed");
                }
                self.check(check)
            })?;
        if let Some(current) = &self.current_authority {
            current
                .binding
                .complete(current.selected, check)
                .map_err(|_| "account_delivery_unknown")?;
            let candidate = current
                .selected
                .candidate(self.administrator.credential_revision, self.candidate_hash)?;
            current
                .binding
                .check(candidate, check)
                .map_err(|_| "account_delivery_unknown")?;
        }
        // Completion advances the independent selection. The consumed old
        // session cannot perform another current check against its old hash.
        check().map_err(|_| "account_delivery_unknown")?;
        if self
            .expires
            .is_some_and(|expires| Instant::now() >= expires)
        {
            return Err("account_delivery_unknown");
        }
        Ok(self.administrator)
    }
}
