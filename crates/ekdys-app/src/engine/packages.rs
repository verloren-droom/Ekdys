//! Preflight for the admitted application and optional consumer snapshots.

use super::{EXTENSION_CAPS, application_capability};
use crate::Policy;
use ekdys_core::{Capability, Host, HostError};
use ekdys_package::Package;

pub(super) struct PreparedPackage {
    pub(super) package: Package,
    pub(super) allowed: Vec<Capability>,
}

/// Trusted assembly's exact admitted snapshots with their installed, ungranted Host.
pub struct PreparedPlugins {
    pub(super) host: Host,
    pub(super) app: PreparedPackage,
    pub(super) extension: Option<PreparedPackage>,
}

impl PreparedPlugins {
    /// Validate roles, the exact deployment policy binding and the dependency graph
    /// before any grant or worker execution. Policy authentication belongs to the caller.
    pub fn new(
        app: Package,
        extension: Option<Package>,
        policy: impl Policy,
    ) -> Result<Self, &'static str> {
        let manifest = app.manifest();
        if manifest.target != "server"
            || !manifest
                .permissions
                .iter()
                .any(|permission| permission.capability == Capability::AppHandle)
            || manifest.permissions.iter().any(|permission| {
                permission.scope != "self"
                    || !application_capability(permission.capability)
                    || (permission.capability == Capability::MediaDecode
                        && !cfg!(feature = "media"))
                    || (permission.capability != Capability::AppHandle && permission.required)
                    || (!cfg!(feature = "sqlcipher")
                        && matches!(
                            permission.capability,
                            Capability::StorageRead | Capability::StorageWrite
                        ))
            })
        {
            return Err("invalid_application_package");
        }
        if let Some(extension) = &extension {
            let scope = format!("app:{}/main", manifest.name);
            let consumer = extension.manifest();
            let compatible = if let Some(import) = consumer.api_import() {
                cfg!(feature = "sqlcipher")
                    && consumer.permissions.len() == 1
                    && manifest.api_export(import).is_some()
            } else {
                consumer.permissions.len() == EXTENSION_CAPS.len()
                    && EXTENSION_CAPS.iter().all(|capability| {
                        consumer.permissions.iter().any(|permission| {
                            permission.capability == *capability && permission.scope == scope
                        })
                    })
            };
            if consumer.target != "server" || !compatible {
                return Err("invalid_extension_package");
            }
        }

        let app_allowed = policy.allowed_capabilities(&app)?;
        let extension_allowed = extension
            .as_ref()
            .map(|package| policy.allowed_capabilities(package))
            .transpose()?;
        let mut host = Host::new().map_err(HostError::code)?;
        for package in std::iter::once(&app).chain(extension.iter()) {
            host.install(package.manifest().clone())
                .map_err(HostError::code)?;
        }
        let app_limit = (manifest.name.as_str(), app_allowed);
        match extension.as_ref().zip(extension_allowed) {
            Some((extension, allowed)) => host
                .restrict_capabilities(&[app_limit, (extension.manifest().name.as_str(), allowed)]),
            None => host.restrict_capabilities(&[app_limit]),
        }
        .map_err(HostError::code)?;
        Ok(Self {
            host,
            app: PreparedPackage {
                package: app,
                allowed: app_allowed.to_vec(),
            },
            extension: extension
                .zip(extension_allowed)
                .map(|(package, allowed)| PreparedPackage {
                    package,
                    allowed: allowed.to_vec(),
                }),
        })
    }

    pub fn application(&self) -> (&Package, &[Capability]) {
        (&self.app.package, &self.app.allowed)
    }

    pub fn extension(&self) -> Option<(&Package, &[Capability])> {
        self.extension
            .as_ref()
            .map(|prepared| (&prepared.package, prepared.allowed.as_slice()))
    }

    /// Drop the ungranted optional slot after a temporary startup declines it.
    pub fn omit_extension(&mut self) {
        if let Some(extension) = self.extension.take() {
            self.host
                .uninstall(&extension.package.manifest().name)
                .expect("preflight installed the selected extension");
        }
    }

    /// An explicitly selected candidate must be able to start with the current
    /// ceiling and app-first startup order once it obtains fresh consent.
    pub fn require_candidate_capabilities(&self) -> Result<(), &'static str> {
        let (app, app_allowed) = self.application();
        let extension = self.extension();
        if !app_allowed.contains(&Capability::AppHandle)
            || extension.is_some_and(|(package, allowed)| {
                package
                    .manifest()
                    .permissions
                    .iter()
                    .any(|permission| !allowed.contains(&permission.capability))
            })
        {
            return Err(HostError::PolicyDenied.code());
        }
        // The installed graph has at most these two slots and cannot contain
        // self edges or cycles. An app dependency cannot be enabled before the
        // app itself; the extension can only depend on the app as a provider.
        if let Some(dependency) = app.manifest().dependencies.iter().find(|dep| dep.required) {
            return Err(
                if extension.is_some_and(|(package, _)| package.manifest().name == dependency.name) {
                    HostError::DependencyUnavailable.code()
                } else {
                    HostError::DependencyMissing.code()
                },
            );
        }
        if extension.is_some_and(|(package, _)| {
            package
                .manifest()
                .dependencies
                .iter()
                .any(|dep| dep.required && dep.name != app.manifest().name)
        }) {
            return Err(HostError::DependencyMissing.code());
        }
        Ok(())
    }
}
