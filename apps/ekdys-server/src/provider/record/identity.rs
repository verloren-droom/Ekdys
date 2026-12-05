//! Preserve one authenticated record's data policy while replacing its signing identities.
//! New selection and provider trust remain independent external responsibilities.

use super::{
    CALLER, PLAINTEXT_BYTES, ProviderRecordReceipt, ROOT, RecordChange, RecordStatus, SEED, STATUS,
    array, encode_hex, parse_caller, parse_reference, public_key, transfer, validate_keys,
};
use crate::authorization::sealed::AuthorizationKey;
use std::path::Path;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

/// Independently selected source and replacement caller. This plan owns no key
/// material, and cannot change deployment, snapshot, purposes, status or root.
pub struct ProviderIdentityPlan {
    expected: [u8; 32],
    deployment: [u8; 16],
    caller: [u8; 32],
}

impl ProviderIdentityPlan {
    pub fn from_hex(
        source_hash: &str,
        deployment_id: &str,
        caller_public_key: &str,
    ) -> Result<Self, &'static str> {
        let (expected, deployment) = parse_reference(source_hash, deployment_id)?;
        Ok(Self {
            expected,
            deployment,
            caller: parse_caller(caller_public_key)?,
        })
    }

    /// Change the external master and at least one bound signing identity without
    /// returning the existing root or requiring the controller to supply it.
    /// The source remains usable; no current selection or trust is published.
    pub fn store(
        &self,
        source: &Path,
        source_master: &AuthorizationKey,
        destination: &Path,
        destination_master: Zeroizing<[u8; 32]>,
        signing_seed: Zeroizing<[u8; 32]>,
    ) -> Result<ProviderRecordReceipt, &'static str> {
        if bool::from(signing_seed.as_ref().ct_eq(&[0; 32])) {
            return Err("provider_record_key_invalid");
        }
        transfer(
            source,
            (&self.expected, &self.deployment),
            source_master,
            destination,
            destination_master,
            RecordChange::Identity(IdentityChange {
                caller: self.caller,
                seed: signing_seed,
            }),
        )
    }
}

pub(super) struct IdentityChange {
    caller: [u8; 32],
    seed: Zeroizing<[u8; 32]>,
}

impl IdentityChange {
    pub(super) fn apply(
        self,
        source_master: &AuthorizationKey,
        destination_master: &AuthorizationKey,
        plaintext: &mut [u8; PLAINTEXT_BYTES],
    ) -> Result<String, &'static str> {
        if source_master.matches_key(&self.seed) {
            return Err("provider_record_key_reuse");
        }
        validate_keys(
            destination_master,
            &self.seed,
            array(&plaintext[ROOT])?,
            RecordStatus::parse(plaintext[STATUS])?,
        )?;
        let previous_provider = public_key(array(&plaintext[SEED])?)?;
        let provider_public_key = public_key(&self.seed)?;
        let previous_caller = encode_hex(&plaintext[CALLER]);
        let caller = encode_hex(&self.caller);
        // Both previous public identities are known. Reusing one for the other
        // role would retain a potentially exposed identity after replacement.
        if caller == previous_provider
            || provider_public_key == previous_caller
            || caller == provider_public_key
        {
            return Err("provider_record_key_reuse");
        }
        if caller == previous_caller && provider_public_key == previous_provider {
            return Err("provider_record_identity_unchanged");
        }
        plaintext[SEED].copy_from_slice(self.seed.as_ref());
        plaintext[CALLER].copy_from_slice(&self.caller);
        Ok(provider_public_key)
    }
}
