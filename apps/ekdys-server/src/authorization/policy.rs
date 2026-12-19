//! A signed deployment ceiling, separate from each process's explicit consent.

use crate::encoding::parse_hex;
use ekdys_core::{Capability, valid_plugin_id};
use ekdys_package::Package;
use serde::Deserialize;
use serde_json::Value;
use std::fmt;

pub use crate::authorization::sealed::AuthorizationKey;

pub(crate) const MAX_PACKAGES: usize = 2;
pub(crate) const MAX_CAPABILITIES: usize = 8;

/// Verified deployment metadata, either public or separately encrypted.
/// An allowed capability may be requested; it does not represent user consent.
#[derive(PartialEq, Eq)]
pub struct AuthorizationPolicy {
    pub(crate) mode: PolicyMode,
}

#[derive(PartialEq, Eq)]
pub(crate) enum PolicyMode {
    Open(Vec<PackagePolicy>),
    Sealed(Box<[u8; crate::authorization::sealed::ENVELOPE_BYTES]>),
}

impl fmt::Debug for AuthorizationPolicy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AuthorizationPolicy")
            .field("sealed", &self.is_sealed())
            .finish_non_exhaustive()
    }
}

#[derive(PartialEq, Eq)]
pub(crate) struct PackagePolicy {
    pub(crate) id: String,
    pub(crate) package_hash: [u8; 32],
    pub(crate) capabilities: Vec<Capability>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfiguredPackage {
    id: String,
    package_hash: String,
    capabilities: Vec<Capability>,
}

impl AuthorizationPolicy {
    pub(crate) fn from_value(value: Value) -> Result<Self, &'static str> {
        if let Value::Object(mut fields) = value {
            if fields.len() != 1 {
                return Err("invalid_authorization_policy");
            }
            let sealed = fields
                .remove("sealed")
                .ok_or("invalid_authorization_policy")?;
            let sealed = sealed.as_str().ok_or("invalid_authorization_policy")?;
            let envelope = parse_hex(sealed).ok_or("invalid_authorization_policy")?;
            return Ok(Self {
                mode: PolicyMode::Sealed(Box::new(envelope)),
            });
        }
        let configured: Vec<ConfiguredPackage> =
            serde_json::from_value(value).map_err(|_| "invalid_authorization_policy")?;
        if configured.len() > MAX_PACKAGES {
            return Err("invalid_authorization_policy");
        }
        let mut packages: Vec<PackagePolicy> = Vec::with_capacity(configured.len());
        for package in configured {
            let package_hash =
                parse_hex(&package.package_hash).ok_or("invalid_authorization_policy")?;
            if !valid_plugin_id(&package.id)
                || package.capabilities.len() > MAX_CAPABILITIES
                || package
                    .capabilities
                    .iter()
                    .any(|capability| capability.client_only())
                || package
                    .capabilities
                    .iter()
                    .enumerate()
                    .any(|(index, capability)| package.capabilities[..index].contains(capability))
                || packages.iter().any(|previous| {
                    previous.id == package.id || previous.package_hash == package_hash
                })
            {
                return Err("invalid_authorization_policy");
            }
            packages.push(PackagePolicy {
                id: package.id,
                package_hash,
                capabilities: package.capabilities,
            });
        }
        Ok(Self {
            mode: PolicyMode::Open(packages),
        })
    }

    /// Whether a separately supplied key is required before using the policy.
    pub fn is_sealed(&self) -> bool {
        matches!(self.mode, PolicyMode::Sealed(_))
    }

    /// Decrypt a confidential policy without creating any grant. Public policy
    /// remains usable without a key and is not a legacy compatibility format.
    pub fn unlock(self, key: &AuthorizationKey, binding: &[u8; 32]) -> Result<Self, &'static str> {
        if self.is_sealed() {
            key.open(&self, binding)
        } else {
            Ok(self)
        }
    }

    /// Resolve only the exact admitted artifact. Its manifest digest binds the
    /// capability scopes, purposes, attribution and actual source bytes as well.
    /// Absence means deny all; an explicit but different artifact is an error.
    pub fn allowed_capabilities(&self, package: &Package) -> Result<&[Capability], &'static str> {
        if package.manifest().target != "server" {
            return Err("authorization_target_invalid");
        }
        let PolicyMode::Open(packages) = &self.mode else {
            return Err("authorization_key_required");
        };
        let Some(policy) = packages
            .iter()
            .find(|policy| policy.id == package.manifest().name)
        else {
            return Ok(&[]);
        };
        if policy.package_hash != *package.sha256() {
            return Err("authorization_package_mismatch");
        }
        if policy.capabilities.iter().any(|capability| {
            !package
                .manifest()
                .permissions
                .iter()
                .any(|permission| permission.capability == *capability)
        }) {
            return Err("authorization_capability_undeclared");
        }
        Ok(&policy.capabilities)
    }
}

#[cfg(unix)]
impl AuthorizationPolicy {
    /// A cold package publication reviews every selected allowance; hidden
    /// entries cannot pre-authorize an unreviewed later package selection.
    pub(crate) fn require_selected_packages(
        &self,
        application: Option<&Package>,
        extension: Option<&Package>,
    ) -> Result<(), &'static str> {
        let PolicyMode::Open(packages) = &self.mode else {
            return Err("authorization_key_required");
        };
        for policy in packages {
            if !application.into_iter().chain(extension).any(|package| {
                package.manifest().name == policy.id && *package.sha256() == policy.package_hash
            }) {
                return Err("authorization_package_selection_mismatch");
            }
        }
        for package in application.into_iter().chain(extension) {
            self.allowed_capabilities(package)?;
        }
        Ok(())
    }

    /// An explicitly signed cold replacement may change the package ceiling,
    /// while retaining confidential policy protection and revision ordering.
    pub(crate) fn require_package_transition(
        &self,
        previous: &Self,
        key: &AuthorizationKey,
        binding: &[u8; 32],
    ) -> Result<(), &'static str> {
        match (&self.mode, &previous.mode) {
            (PolicyMode::Open(_), PolicyMode::Open(_)) => Ok(()),
            (PolicyMode::Open(_), PolicyMode::Sealed(_)) => {
                Err("authorization_confidentiality_required")
            }
            (PolicyMode::Sealed(_), PolicyMode::Open(_)) => {
                key.open(self, binding)?;
                Ok(())
            }
            (PolicyMode::Sealed(_), PolicyMode::Sealed(_)) => {
                let (_, revision) = key.open_revision(self, binding)?;
                let (_, previous_revision) = key.open_revision(previous, binding)?;
                if self != previous && revision <= previous_revision {
                    return Err("authorization_revision_invalid");
                }
                Ok(())
            }
        }
    }
}

// Publication is Unix-only. The restriction checks also run in portable tests.
#[cfg(any(unix, test))]
impl AuthorizationPolicy {
    /// Offline publication may remove capabilities or entire package entries.
    /// Rebinding an artifact or restoring an allowance uses the separate cold
    /// package publication, new process and fresh consent, never this update.
    pub(crate) fn require_restriction_of(&self, previous: &Self) -> Result<(), &'static str> {
        let (PolicyMode::Open(packages), PolicyMode::Open(previous_packages)) =
            (&self.mode, &previous.mode)
        else {
            return if self == previous {
                Ok(())
            } else {
                Err("authorization_key_required")
            };
        };
        for candidate in packages {
            let Some(original) = previous_packages
                .iter()
                .find(|original| original.id == candidate.id)
            else {
                return Err("authorization_update_not_restrictive");
            };
            if original.package_hash != candidate.package_hash
                || candidate
                    .capabilities
                    .iter()
                    .any(|capability| !original.capabilities.contains(capability))
            {
                return Err("authorization_update_not_restrictive");
            }
        }
        Ok(())
    }

    /// Confidential publication must authenticate both policies before checking
    /// their semantic restriction. A changed envelope also advances revision.
    pub(crate) fn require_restriction_with_key(
        &self,
        previous: &Self,
        key: &AuthorizationKey,
        binding: &[u8; 32],
    ) -> Result<(), &'static str> {
        match (&self.mode, &previous.mode) {
            (PolicyMode::Open(_), PolicyMode::Open(_)) => self.require_restriction_of(previous),
            (PolicyMode::Open(_), PolicyMode::Sealed(_)) => {
                Err("authorization_update_not_restrictive")
            }
            (PolicyMode::Sealed(_), PolicyMode::Open(_)) => {
                let (candidate, _) = key.open_revision(self, binding)?;
                candidate.require_restriction_of(previous)
            }
            (PolicyMode::Sealed(_), PolicyMode::Sealed(_)) => {
                let (candidate, revision) = key.open_revision(self, binding)?;
                let (original, previous_revision) = key.open_revision(previous, binding)?;
                if self != previous && revision <= previous_revision {
                    return Err("authorization_revision_invalid");
                }
                candidate.require_restriction_of(&original)
            }
        }
    }
}

#[cfg(test)]
mod tests;

impl ekdys_app::Policy for AuthorizationPolicy {
    fn allowed_capabilities<'a>(
        &'a self,
        package: &Package,
    ) -> Result<&'a [Capability], &'static str> {
        AuthorizationPolicy::allowed_capabilities(self, package)
    }
}
