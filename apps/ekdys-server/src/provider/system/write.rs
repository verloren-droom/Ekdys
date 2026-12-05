//! Explicit TPM policy and one locked encrypted-credential publication.

use super::{SystemCredentialPlan, validate_path};
use crate::{encoding::parse_hex, provider::record::parse_reference};
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Instant,
};
use zeroize::Zeroizing;

/// One independently selected provider record and explicit literal PCR policy.
/// The source plan and public selection own no plaintext keys or open files.
pub struct SystemCredentialWritePlan<'a> {
    source: &'a SystemCredentialPlan,
    record: PathBuf,
    record_hash: [u8; 32],
    deployment: [u8; 16],
    pcrs: String,
    pcr_mask: u64,
    expected: Option<[u8; 32]>,
}

/// Public receipt for the exact installed system credential and provider record.
pub struct SystemCredentialReceipt {
    pub credential_hash: String,
    pub record_hash: String,
}

impl SystemCredentialPlan {
    /// Prepare create-only installation or authenticated same-content confirmation.
    pub fn prepare_initial(
        &self,
        record_path: &Path,
        record_hash: &str,
        deployment_id: &str,
        pcrs: &str,
    ) -> Result<SystemCredentialWritePlan<'_>, &'static str> {
        self.prepare_write(record_path, record_hash, deployment_id, pcrs, None)
    }

    /// Prepare one explicit CAS update. The old ciphertext hash is independently
    /// selected; a completed update can be confirmed using these same inputs.
    pub fn prepare_update(
        &self,
        record_path: &Path,
        record_hash: &str,
        deployment_id: &str,
        pcrs: &str,
        expected_current_hash: &str,
    ) -> Result<SystemCredentialWritePlan<'_>, &'static str> {
        let expected = parse_hex(expected_current_hash)
            .filter(|value| *value != [0; 32])
            .ok_or("invalid_system_credentials_hash")?;
        self.prepare_write(
            record_path,
            record_hash,
            deployment_id,
            pcrs,
            Some(expected),
        )
    }

    fn prepare_write(
        &self,
        record_path: &Path,
        record_hash: &str,
        deployment_id: &str,
        pcrs: &str,
        expected: Option<[u8; 32]>,
    ) -> Result<SystemCredentialWritePlan<'_>, &'static str> {
        validate_path(record_path)?;
        let (record_hash, deployment) = parse_reference(record_hash, deployment_id)?;
        let pcr_mask = parse_pcrs(pcrs)?;
        Ok(SystemCredentialWritePlan {
            source: self,
            record: record_path.to_owned(),
            record_hash,
            deployment,
            pcrs: pcrs.to_owned(),
            pcr_mask,
            expected,
        })
    }
}

fn parse_pcrs(pcrs: &str) -> Result<u64, &'static str> {
    let mut mask = 0_u64;
    let mut previous = None;
    for field in pcrs.split('+') {
        if field.is_empty()
            || field.len() > 2
            || !field.bytes().all(|byte| byte.is_ascii_digit())
            || (field.len() > 1 && field.starts_with('0'))
        {
            return Err("invalid_system_credentials_pcrs");
        }
        let pcr = field
            .parse::<u8>()
            .map_err(|_| "invalid_system_credentials_pcrs")?;
        if pcr > 23 || previous.is_some_and(|value| pcr <= value) {
            return Err("invalid_system_credentials_pcrs");
        }
        mask |= 1_u64 << pcr;
        previous = Some(pcr);
    }
    Ok(mask)
}

impl SystemCredentialWritePlan<'_> {
    /// Authenticate the selected record, then create or explicitly replace one
    /// system credential. No plaintext file, fallback or automatic retry exists.
    pub fn store(
        &self,
        caller_seed: Zeroizing<[u8; 32]>,
        master: Zeroizing<[u8; 32]>,
        deadline: Instant,
        cancelled: &AtomicBool,
    ) -> Result<SystemCredentialReceipt, &'static str> {
        #[cfg(target_os = "linux")]
        {
            self.store_once(caller_seed, master, deadline, cancelled)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (
                &self.source,
                &self.record,
                &self.record_hash,
                &self.deployment,
                &self.pcrs,
                self.pcr_mask,
                &self.expected,
                caller_seed,
                master,
                deadline,
                cancelled,
            );
            Err("system_credentials_unsupported")
        }
    }

    #[cfg(any(target_os = "linux", test))]
    fn store_once(
        &self,
        caller_seed: Zeroizing<[u8; 32]>,
        master: Zeroizing<[u8; 32]>,
        deadline: Instant,
        cancelled: &AtomicBool,
    ) -> Result<SystemCredentialReceipt, &'static str> {
        use super::{SUPPLY_BYTES, process, validate_frame};
        use crate::{
            authorization::sealed::AuthorizationKey,
            private_file::{Role, Target},
            provider::record::verify_supply,
        };
        use subtle::ConstantTimeEq;

        process::check_control(deadline, cancelled)?;
        let mut frame = Zeroizing::new([0; SUPPLY_BYTES]);
        frame[..32].copy_from_slice(caller_seed.as_ref());
        frame[32..64].copy_from_slice(master.as_ref());
        frame[64..].copy_from_slice(&self.record_hash);
        validate_frame(&frame[..])?;
        let master = AuthorizationKey::new(master);
        verify_supply(
            &self.record,
            &self.record_hash,
            &self.deployment,
            &caller_seed,
            &master,
        )?;
        drop(master);
        drop(caller_seed);
        process::check_control(deadline, cancelled)?;

        let target = Target::open(&self.source.encrypted, Role::SystemCredentials)?;
        let record_directory = crate::private_file::open_directory(
            self.record
                .parent()
                .ok_or("invalid_system_credentials_path")?,
            Role::ProviderRecord,
        )?;
        target.require_separate_directory(&record_directory)?;
        drop(record_directory);
        target.lock()?;
        let exists = target.exists()?;
        if exists {
            let (file, encrypted) = target.read()?;
            super::validate_encryption(encrypted.as_bytes())?;
            let installed = self.decrypt(encrypted.as_bytes(), deadline, cancelled)?;
            let identical = bool::from(installed.as_ref().ct_eq(frame.as_ref()))
                && self.validate_policy(encrypted.as_bytes()).is_ok();
            drop(installed);
            if identical {
                process::check_control(deadline, cancelled)?;
                target
                    .synchronize(&file)
                    .map_err(|_| "system_credentials_unknown")?;
                process::check_control(deadline, cancelled)
                    .map_err(|_| "system_credentials_unknown")?;
                return Ok(self.receipt(encrypted.as_bytes()));
            }
            let expected = self.expected.as_ref().ok_or("system_credentials_exists")?;
            if !bool::from(fingerprint(encrypted.as_bytes()).ct_eq(expected)) {
                return Err("system_credentials_changed");
            }
        } else if self.expected.is_some() {
            return Err("system_credentials_missing");
        }

        let candidate = self.encrypt(&frame, deadline, cancelled)?;
        self.validate_policy(&candidate)?;
        let authenticated = self.decrypt(&candidate, deadline, cancelled)?;
        if !bool::from(authenticated.as_ref().ct_eq(frame.as_ref())) {
            return Err("system_credentials_integrity");
        }
        drop(authenticated);
        drop(frame);
        process::check_control(deadline, cancelled)?;
        // File preparation may outlive the helper result or be cancelled
        // during fsync. Keep the original control at the publication boundary.
        let check = || process::check_control(deadline, cancelled);
        if exists {
            target.replace_checked(&candidate, &check)?;
        } else {
            target.create_checked(&candidate, &check)?;
        }
        process::check_control(deadline, cancelled).map_err(|_| "system_credentials_unknown")?;
        Ok(self.receipt(&candidate))
    }

    #[cfg(any(target_os = "linux", test))]
    fn decrypt(
        &self,
        encrypted: &[u8],
        deadline: Instant,
        cancelled: &AtomicBool,
    ) -> Result<Zeroizing<[u8; super::SUPPLY_BYTES]>, &'static str> {
        let mut output = Zeroizing::new([0; super::SUPPLY_BYTES + 1]);
        let size = super::process::run(
            self.source.decrypt_command(),
            encrypted,
            &mut output[..],
            deadline,
            cancelled,
        )?;
        super::validate_frame(&output[..size])?;
        let mut frame = Zeroizing::new([0; super::SUPPLY_BYTES]);
        frame.copy_from_slice(&output[..size]);
        Ok(frame)
    }

    #[cfg(any(target_os = "linux", test))]
    fn encrypt(
        &self,
        frame: &[u8; super::SUPPLY_BYTES],
        deadline: Instant,
        cancelled: &AtomicBool,
    ) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        let mut command = std::process::Command::new(&self.source.helper);
        command
            .args(["--no-ask-password", "--quiet", "--no-pager"])
            .arg(format!("--name={}", self.source.name))
            .args(["--with-key=tpm2", "--tpm2-device=auto"])
            .arg(format!("--tpm2-pcrs={}", self.pcrs))
            .args(["encrypt", "-", "-"])
            .env_clear()
            .current_dir("/");
        let mut output = Zeroizing::new(Vec::new());
        output
            .try_reserve_exact(super::MAX_ENCRYPTED_BYTES as usize + 1)
            .map_err(|_| "system_credentials_unavailable")?;
        output.resize(super::MAX_ENCRYPTED_BYTES as usize + 1, 0);
        let size = super::process::run(command, frame, &mut output[..], deadline, cancelled)?;
        output.truncate(size);
        std::str::from_utf8(&output).map_err(|_| "system_credentials_encryption")?;
        Ok(output)
    }

    #[cfg(any(target_os = "linux", test))]
    fn validate_policy(&self, encrypted: &[u8]) -> Result<(), &'static str> {
        // Public v262.2 packed headers only. Systemd subsequently authenticates
        // every header byte and the encrypted payload; this is no TPM parser.
        let header = super::decode_prefix::<58>(encrypted)?;
        if header[..16] != super::TPM_PINNED_SRK
            || header[16..20] != 32_u32.to_le_bytes()
            || header[20..24] != 1_u32.to_le_bytes()
            || header[24..28] != 12_u32.to_le_bytes()
            || header[28..32] != 16_u32.to_le_bytes()
            || header[44..48] != [0; 4]
            || header[48..56] != self.pcr_mask.to_le_bytes()
            || header[56..58] != 0x000b_u16.to_le_bytes()
        {
            return Err("system_credentials_policy");
        }
        Ok(())
    }

    #[cfg(any(target_os = "linux", test))]
    fn receipt(&self, encrypted: &[u8]) -> SystemCredentialReceipt {
        SystemCredentialReceipt {
            credential_hash: crate::encoding::encode_hex(&fingerprint(encrypted)),
            record_hash: crate::encoding::encode_hex(&self.record_hash),
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn fingerprint(encrypted: &[u8]) -> [u8; 32] {
    let mut value = [0; 32];
    value.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, encrypted).as_ref());
    value
}

#[cfg(test)]
#[path = "write_tests.rs"]
mod tests;
