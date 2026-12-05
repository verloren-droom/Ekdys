//! Trusted lifecycle commands and read-only status projection for the same Engine.
//! Host authority and execution/delivery ownership remain in Engine.

use super::{Engine, RequestControl};
use crate::Policy;
use ekdys_core::{Capability, Consent, PluginState};
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

#[derive(Serialize)]
pub struct Status<'a> {
    authorization_locked: bool,
    execution: crate::timing::Timing,
    rejected: u64,
    application: StatusEntry<'a>,
    extension: Option<StatusEntry<'a>>,
}

#[derive(Serialize)]
struct StatusEntry<'a> {
    id: &'a str,
    state: PluginState,
    call_error: Option<&'static str>,
    #[serde(skip_serializing_if = "is_false")]
    administration: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}
#[derive(Debug, PartialEq, Eq)]
pub enum ControlEffect {
    ApplicationChanged,
    Unchanged,
}

#[derive(Clone, Copy)]
pub enum PluginStorageClear {
    Data(u64),
    Cache,
}

fn storage_usage(data: Option<u64>, revision: Option<u64>, can_clear_cache: bool) -> Value {
    serde_json::json!({
        "state": "storage",
        "dataBytes": data,
        "dataRevision": revision.map(|value| value.to_string()),
        "cacheBytes": 0,
        "canClearCache": can_clear_cache,
    })
}

impl Engine {
    /// Apply a verified deployment restriction; this never grants consent or
    /// recreates a disabled application, session, delivery or expired permit.
    pub fn apply_authorization(
        &mut self,
        policy: impl Policy,
    ) -> Result<ControlEffect, &'static str> {
        if let Some(code) = self.execution_failure() {
            return Err(code);
        }
        let app_capabilities = policy.allowed_capabilities(&self.app)?;
        let extension_capabilities = self
            .extension
            .as_ref()
            .map(|package| policy.allowed_capabilities(package))
            .transpose()?;
        let mut limits = vec![(self.app.manifest().id.as_str(), app_capabilities)];
        if let Some((extension, allowed)) = self.extension.as_ref().zip(extension_capabilities) {
            limits.push((extension.manifest().id.as_str(), allowed));
        }
        self.host
            .restrict_capabilities(&limits)
            .map_err(|error| error.code())?;
        self.prune_uploads();
        self.prune_extension();
        if !app_capabilities.contains(&Capability::AppHandle) {
            let changed = self.view.is_some();
            self.cancel_extension();
            self.state = Value::Null;
            self.view = None;
            return Ok(if changed {
                ControlEffect::ApplicationChanged
            } else {
                ControlEffect::Unchanged
            });
        }
        if self
            .extension
            .as_ref()
            .zip(extension_capabilities)
            .is_some_and(|(package, allowed)| {
                package
                    .manifest()
                    .permissions
                    .iter()
                    .any(|permission| !allowed.contains(&permission.capability))
            })
        {
            self.cancel_extension();
        }
        Ok(ControlEffect::Unchanged)
    }

    /// Observe current lifecycle and call prerequisites without obtaining permits
    /// or touching delivery owners. A successful check reserves no future call.
    pub fn status(&self) -> Result<Status<'_>, &'static str> {
        let app_id = &self.app.manifest().id;
        let app_state = self.host.status(app_id).map_err(|e| e.code())?.state;
        let application_check = self.view().map(|_| ());
        let extension = if let Some(package) = &self.extension {
            let id = &package.manifest().id;
            let state = self.host.status(id).map_err(|e| e.code())?.state;
            Some(StatusEntry {
                id,
                state,
                call_error: self.check_extension_access().and(application_check).err(),
                administration: false,
            })
        } else {
            None
        };
        Ok(Status {
            authorization_locked: self.host.authorization_locked(),
            execution: self.metrics.application_execution,
            rejected: self.metrics.rejected,
            application: StatusEntry {
                id: app_id,
                state: app_state,
                call_error: application_check.err(),
                administration: self.app.manifest().has_administration(),
            },
            extension,
        })
    }

    /// Review the immutable package actually held by this Engine and its live grants.
    pub fn plugin_review(&self, extension: bool) -> Result<Value, &'static str> {
        let package = if extension {
            self.extension.as_ref().ok_or("extension_unavailable")?
        } else {
            &self.app
        };
        let manifest = package.manifest();
        let status = self.host.status(&manifest.id).map_err(|e| e.code())?;
        Ok(serde_json::json!({
            "id": manifest.id, "sha256": ekdys_core::encoding::encode_hex(package.sha256()),
            "generation": status.generation, "enabled": status.state == PluginState::Enabled,
            "lifetimeSeconds": super::SERVER_GRANT_LIFETIME.as_secs(), "permissions": manifest.permissions,
            "granted": self.host.granted_capabilities(&manifest.id).map_err(|e| e.code())?,
        }))
    }

    /// Inspect or maintain the Store actually attached to the selected application.
    pub fn plugin_storage(
        &mut self,
        extension: bool,
        digest: &str,
        clear: Option<PluginStorageClear>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let package = if extension {
            self.extension.as_ref().ok_or("extension_unavailable")?
        } else {
            &self.app
        };
        if ekdys_core::encoding::parse_hex::<32>(digest).as_ref() != Some(package.sha256()) {
            return Err("management_plugin_changed");
        }
        #[cfg(all(feature = "sqlcipher", unix))]
        if !extension && let Some(store) = &mut self.storage {
            let usage = match clear {
                None => store.management_usage(&self.host),
                Some(PluginStorageClear::Cache) => store.clear_page_cache(&self.host, check),
                Some(PluginStorageClear::Data(expected)) => {
                    let generation = self
                        .storage_generation
                        .checked_add(1)
                        .ok_or("storage_generation_exhausted")?;
                    store.delete_records(&self.host, expected, check).map_err(
                        |code| match code {
                            "storage_revision_conflict" => "plugin_storage_in_use_or_changed",
                            _ => code,
                        },
                    )?;
                    self.storage_generation = generation;
                    Ok((0, None))
                }
            };
            return match usage {
                Ok((data, revision)) => Ok(storage_usage(Some(data), revision, true)),
                Err("storage_locked" | "authorization_locked") if clear.is_none() => {
                    Ok(storage_usage(None, None, false))
                }
                Err(error) => Err(error),
            };
        }
        let _ = check;
        if clear.is_some() {
            return Err("plugin_storage_unavailable");
        }
        let has_storage = package.manifest().permissions.iter().any(|permission| {
            matches!(
                permission.capability,
                Capability::StorageRead | Capability::StorageWrite
            )
        });
        Ok(storage_usage((!has_storage).then_some(0), None, false))
    }

    /// Trusted Rust assembly calls this only after explicit approval of this exact capability.
    pub fn approve_application(&mut self, capability: Capability) -> Result<(), &'static str> {
        if let Some(code) = self.execution_failure() {
            return Err(code);
        }
        if !super::application_capability(capability) {
            return Err("invalid_application_capability");
        }
        self.host
            .decide(
                &self.app.manifest().id,
                capability,
                Consent::Allow,
                super::SERVER_GRANT_LIFETIME,
            )
            .map_err(|error| error.code())?;
        self.prune_uploads();
        self.prune_extension();
        Ok(())
    }

    /// Trusted Rust assembly invalidates this exact capability before persistence.
    /// The control owner coordinates persistence; Host owns the grant.
    pub fn revoke_application(
        &mut self,
        capability: Capability,
    ) -> Result<ControlEffect, &'static str> {
        if !super::application_capability(capability) {
            return Err("invalid_application_capability");
        }
        self.host
            .decide(
                &self.app.manifest().id,
                capability,
                Consent::Deny,
                Duration::ZERO,
            )
            .map_err(|error| error.code())?;
        self.prune_uploads();
        self.prune_extension();
        if capability != Capability::AppHandle {
            return Ok(ControlEffect::Unchanged);
        }
        self.cancel_extension();
        self.state = Value::Null;
        self.view = None;
        Ok(ControlEffect::ApplicationChanged)
    }

    /// The trusted entry point calls this only after approving this capability.
    pub fn approve_extension(&mut self, capability: Capability) -> Result<(), &'static str> {
        if let Some(code) = self.execution_failure() {
            return Err(code);
        }
        let id = &self
            .extension
            .as_ref()
            .ok_or("extension_unavailable")?
            .manifest()
            .id;
        self.host
            .decide(id, capability, Consent::Allow, super::SERVER_GRANT_LIFETIME)
            .map_err(|error| error.code())?;
        self.cancel_extension();
        Ok(())
    }

    pub fn control(&mut self, command: &str) -> Result<ControlEffect, &'static str> {
        self.control_checked(command, None)
    }
    pub fn control_checked(
        &mut self,
        command: &str,
        control: Option<&RequestControl<'_>>,
    ) -> Result<ControlEffect, &'static str> {
        if let Some(control) = control {
            control.check_commit()?;
        }
        if let Some(code) = self.execution_failure() {
            return Err(code);
        }
        match command {
            "lock authorization" => {
                self.clear_uploads();
                self.host.lock_authorization();
                self.cancel_extension();
                self.state = Value::Null;
                self.view = None;
                #[cfg(all(feature = "sqlcipher", unix))]
                self.lock_attached_storage()?;
                Ok(ControlEffect::ApplicationChanged)
            }
            "unlock authorization" => {
                self.host
                    .unlock_authorization()
                    .map_err(|error| error.code())?;
                Ok(ControlEffect::ApplicationChanged)
            }
            "stop app" => {
                self.host
                    .disable(&self.app.manifest().id)
                    .map_err(|e| e.code())?;
                self.clear_uploads();
                self.cancel_extension();
                self.state = Value::Null;
                self.view = None;
                Ok(ControlEffect::ApplicationChanged)
            }
            "start app" => {
                if self.view.is_some() {
                    return Err("application_already_running");
                }
                self.host
                    .enable(&self.app.manifest().id)
                    .map_err(|e| e.code())?;
                self.clear_uploads();
                self.state = Value::Null;
                if let Err(error) = self.apply(Value::Null, None, None, control) {
                    self.host
                        .disable(&self.app.manifest().id)
                        .map_err(|e| e.code())?;
                    return Err(error.code());
                }
                Ok(ControlEffect::ApplicationChanged)
            }
            "stop extension" => {
                let id = &self
                    .extension
                    .as_ref()
                    .ok_or("extension_unavailable")?
                    .manifest()
                    .id;
                self.host.disable(id).map_err(|e| e.code())?;
                self.cancel_extension();
                Ok(ControlEffect::Unchanged)
            }
            "start extension" => {
                let id = &self
                    .extension
                    .as_ref()
                    .ok_or("extension_unavailable")?
                    .manifest()
                    .id;
                if self.host.status(id).map_err(|e| e.code())?.state
                    == ekdys_core::PluginState::Enabled
                    && self.check_extension_access() != Err("dependency_unavailable")
                {
                    return Err("extension_already_running");
                }
                self.view()?;
                self.host.enable(id).map_err(|e| e.code())?;
                self.prune_extension();
                Ok(ControlEffect::Unchanged)
            }
            "revoke read" | "revoke subscribe" | "revoke invoke" => {
                let capability = match command {
                    "revoke read" => Capability::EventRead,
                    "revoke subscribe" => Capability::EventSubscribe,
                    _ => Capability::AppInvoke,
                };
                let id = &self
                    .extension
                    .as_ref()
                    .ok_or("extension_unavailable")?
                    .manifest()
                    .id;
                self.host
                    .decide(id, capability, Consent::Deny, Duration::ZERO)
                    .map_err(|e| e.code())?;
                self.cancel_extension();
                Ok(ControlEffect::Unchanged)
            }
            _ => Err("unknown_control"),
        }
    }
}
