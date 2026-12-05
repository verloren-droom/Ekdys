//! One bounded exchange with an explicitly selected trusted provider process.
//! The controller owns the child's pipes and its independent public policy;
//! final response authentication and credential ownership stay with the Host.

mod child;

use crate::{
    bootstrap::provider::{REQUEST_BYTES, RESPONSE_BYTES},
    encoding::parse_hex,
    provider::record::{ProviderCallPlan, ProviderCallPolicy, ProviderRecordPlan},
};
use ring::signature::{Ed25519KeyPair, KeyPair};
use std::{
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

/// Independently selected executable, encrypted record, caller and request
/// ceiling. No secret, process, open file or response is retained by this plan.
pub struct ProviderProcessPlan {
    executable: PathBuf,
    record: PathBuf,
    record_hash: String,
    deployment: String,
    caller_public_key: String,
    caller: [u8; 32],
    policy: ProviderCallPolicy,
}

impl ProviderProcessPlan {
    /// Check the application-independent public inputs before unlocking system
    /// keys. The current record hash is supplied later by its protected owner.
    pub fn validate_inputs(
        executable: &Path,
        record: &Path,
        deployment: &str,
        snapshot: &str,
        purposes: &str,
        caller_public_key: &str,
    ) -> Result<(), &'static str> {
        ProviderRecordPlan::from_hex(deployment, snapshot, purposes, caller_public_key)?;
        validate_paths(executable, record)
    }

    pub fn from_hex(
        executable: &Path,
        record: &Path,
        record_hash: &str,
        deployment: &str,
        snapshot: &str,
        purposes: &str,
        caller_public_key: &str,
    ) -> Result<Self, &'static str> {
        let policy = ProviderCallPolicy::from_hex(record_hash, deployment, snapshot, purposes)?;
        ProviderCallPlan::from_hex(record_hash, deployment, caller_public_key)?;
        let caller = parse_hex(caller_public_key).ok_or("invalid_provider_call_key")?;
        validate_paths(executable, record)?;
        Ok(Self {
            executable: executable.to_owned(),
            record: record.to_owned(),
            record_hash: record_hash.to_owned(),
            deployment: deployment.to_owned(),
            caller_public_key: caller_public_key.to_owned(),
            caller,
            policy,
        })
    }

    /// Answer this original request through one fresh fetch challenge. The
    /// deadline and cancellation owner cover preparation, exchange and cleanup.
    /// The response stays zeroizing until the original Host consumes it; this
    /// relay does not unwrap its root, authenticate an OS recipient or publish
    /// current selection. No retry or cached key can supply a failed exchange.
    pub fn exchange(
        &self,
        request: &[u8; REQUEST_BYTES],
        caller_seed: Zeroizing<[u8; 32]>,
        master: Zeroizing<[u8; 32]>,
        deadline: Instant,
        cancelled: &AtomicBool,
    ) -> Result<Zeroizing<[u8; RESPONSE_BYTES]>, &'static str> {
        check_control(deadline, cancelled)?;
        self.policy.validate_request(request)?;
        if bool::from(caller_seed.as_ref().ct_eq(&[0; 32])) {
            return Err("invalid_provider_call_key");
        }
        if bool::from(master.as_ref().ct_eq(&[0; 32])) {
            return Err("provider_record_key_invalid");
        }
        if bool::from(caller_seed.as_ref().ct_eq(master.as_ref())) {
            return Err("provider_record_key_reuse");
        }
        let caller_matches = {
            let caller = Ed25519KeyPair::from_seed_unchecked(caller_seed.as_ref())
                .map_err(|_| "invalid_provider_call_key")?;
            bool::from(caller.public_key().as_ref().ct_eq(&self.caller))
        };
        if !caller_matches {
            return Err("provider_call_identity");
        }
        check_control(deadline, cancelled)?;
        let mut command = Command::new(&self.executable);
        command
            .arg("--fetch")
            .arg(&self.record)
            .arg(&self.record_hash)
            .arg(&self.deployment)
            .arg(&self.caller_public_key)
            .env_clear()
            .current_dir("/");
        child::ProviderChild::spawn(command, deadline, cancelled)?.exchange(
            request,
            &self.policy,
            caller_seed,
            master,
            deadline,
            cancelled,
        )
    }
}

fn validate_paths(executable: &Path, record: &Path) -> Result<(), &'static str> {
    for path in [executable, record] {
        let raw = path.as_os_str().as_bytes();
        if !path.is_absolute()
            || path.file_name().is_none()
            || raw.contains(&0)
            || raw.ends_with(b"/")
            || raw.ends_with(b"/.")
            || raw.ends_with(b"/..")
        {
            return Err("invalid_provider_process_path");
        }
    }
    if !executable.is_file() {
        return Err("invalid_provider_process_path");
    }
    Ok(())
}

fn check_control(deadline: Instant, cancelled: &AtomicBool) -> Result<(), &'static str> {
    if cancelled.load(Ordering::Relaxed) {
        return Err("provider_process_cancelled");
    }
    if Instant::now() >= deadline {
        return Err("provider_process_timeout");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
