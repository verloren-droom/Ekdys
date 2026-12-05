//! Offline package publication composes the existing owners without granting
//! authority. The state lease spans the original checkpoint/file transaction.

use crate::{
    authorization::policy::AuthorizationKey,
    authorization::state::{AuthorizationStateStore, validate_location},
    bootstrap::credentials::BootstrapConfiguration,
    bootstrap::publication::{ChangeKind, CredentialPublication},
    encoding::parse_hex,
    engine::PreparedPlugins,
};
use ekdys_package::Package;
use std::path::Path;

/// An explicit replacement of an already pinned persistent deployment.
/// Packages must come from the trusted admission policy. Publication changes
/// only the signed ceiling; a later process still needs fresh trusted consent.
pub struct PackagePublication<'a> {
    publication: CredentialPublication<'a>,
    packages: Option<(Package, Option<Package>)>,
    state: &'a Path,
    expected_state_hash: &'a str,
    key: &'a AuthorizationKey,
}

impl<'a> PackagePublication<'a> {
    pub fn new(
        publication: CredentialPublication<'a>,
        packages: Option<(Package, Option<Package>)>,
        state: &'a Path,
        expected_state_hash: &'a str,
        key: &'a AuthorizationKey,
    ) -> Result<Self, &'static str> {
        publication.require_changed_configuration()?;
        parse_hex::<32>(expected_state_hash).ok_or("invalid_authorization_state_hash")?;
        Ok(Self {
            publication,
            packages,
            state,
            expected_state_hash,
            key,
        })
    }

    /// Validate the full candidate before pending, and hold the unchanged state
    /// lease until the existing writer has completed or reported uncertainty.
    pub fn publish(
        self,
        configuration: &Path,
        checkpoint: &Path,
        raw: &str,
    ) -> Result<(), &'static str> {
        validate_location(self.state, configuration, checkpoint)?;
        let Self {
            publication,
            packages,
            state,
            expected_state_hash,
            key,
        } = self;
        publication.publish_change(
            configuration,
            checkpoint,
            raw,
            ChangeKind::Packages,
            move |previous, proposed| {
                prepare(
                    previous,
                    proposed,
                    packages,
                    state,
                    expected_state_hash,
                    key,
                )
            },
        )
    }

    /// Recover forward using the same retained candidate, independent pins and
    /// admitted packages. Already installed candidates still undergo preflight.
    pub fn recover(
        self,
        configuration: &Path,
        checkpoint: &Path,
        raw: &str,
    ) -> Result<(), &'static str> {
        validate_location(self.state, configuration, checkpoint)?;
        let Self {
            publication,
            packages,
            state,
            expected_state_hash,
            key,
        } = self;
        publication.recover_change(
            configuration,
            checkpoint,
            raw,
            ChangeKind::Packages,
            Some(key),
            move |previous, proposed| {
                prepare(
                    previous,
                    proposed,
                    packages,
                    state,
                    expected_state_hash,
                    key,
                )
            },
        )
    }
}

fn prepare(
    previous: Option<BootstrapConfiguration>,
    proposed: BootstrapConfiguration,
    packages: Option<(Package, Option<Package>)>,
    state: &Path,
    expected_state_hash: &str,
    key: &AuthorizationKey,
) -> Result<AuthorizationStateStore, &'static str> {
    if let Some(previous) = previous {
        proposed.require_package_transition(&previous, key)?;
    }
    let binding = proposed
        .authorization_state_binding()
        .ok_or("authorization_state_required")?;
    let store = AuthorizationStateStore::load(state, expected_state_hash, key, &binding)?;
    let (_, _, policy) = proposed.unlock_authorization(key)?.into_parts();
    if let Some((application, extension)) = packages {
        policy.require_selected_packages(Some(&application), extension.as_ref())?;
        PreparedPlugins::new(application, extension, policy)?.require_candidate_capabilities()?;
    } else {
        policy.require_selected_packages(None, None)?;
    }
    Ok(store)
}
