use crate::{Capability, Manifest};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    fmt,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

static NEXT_HOST: AtomicU64 = AtomicU64::new(1);
const MAX_GRANT: Duration = Duration::from_secs(3600);

mod consent;
mod dependencies;
pub use consent::ConsentRequest;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostError {
    InvalidManifest,
    Conflict,
    Capacity,
    Missing,
    Disabled,
    Undeclared,
    PermissionDenied,
    PolicyDenied,
    InvalidPolicy,
    PolicyNotRestrictive,
    AuthorizationLocked,
    InvalidLifetime,
    StaleTicket,
    CapabilityChanged,
    Exhausted,
    DependencyMissing,
    DependencyConflict,
    DependencyCycle,
    DependencyUnavailable,
}
impl HostError {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidManifest => "invalid_manifest",
            Self::Conflict => "plugin_conflict",
            Self::Capacity => "plugin_limit",
            Self::Missing => "plugin_missing",
            Self::Disabled => "plugin_disabled",
            Self::Undeclared => "capability_undeclared",
            Self::PermissionDenied => "permission_denied",
            Self::PolicyDenied => "policy_denied",
            Self::InvalidPolicy => "invalid_authorization_policy",
            Self::PolicyNotRestrictive => "authorization_update_not_restrictive",
            Self::AuthorizationLocked => "authorization_locked",
            Self::InvalidLifetime => "invalid_lifetime",
            Self::StaleTicket => "stale_ticket",
            Self::CapabilityChanged => "capability_changed",
            Self::Exhausted => "generation_exhausted",
            Self::DependencyMissing => "dependency_missing",
            Self::DependencyConflict => "dependency_conflict",
            Self::DependencyCycle => "dependency_cycle",
            Self::DependencyUnavailable => "dependency_unavailable",
        }
    }
}
impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}
impl std::error::Error for HostError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consent {
    Allow,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginState {
    Installed,
    Enabled,
    Disabled,
}

#[derive(Debug, Serialize)]
pub struct PluginStatus {
    pub id: String,
    pub state: PluginState,
    pub generation: u64,
}

struct Grant {
    expires: Instant,
}
struct Plugin {
    manifest: Manifest,
    state: PluginState,
    generation: u64,
    grants: HashMap<Capability, Grant>,
    // Explicit denials suppress automatic on-use requests, without granting
    // anything to a caller that resets a denial through trusted user control.
    denied: Vec<Capability>,
    // Deployment permission ceilings never constitute user consent.
    allowed_capabilities: Vec<Capability>,
    // Required dependencies only, in their declaration order. Empty allocates
    // nothing; tickets still bind only this plugin's own instance generation.
    dependency_generations: Vec<u64>,
}

/// An opaque process-local instance ID, not an identity proof or authorization.
/// Copying this value does not keep a Host alive or grant access to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostIdentity(u64);

/// An opaque, non-cloneable permit. Only the trusted control plane can obtain it.
#[derive(Debug)]
pub struct CallTicket {
    host: HostIdentity,
    plugin: String,
    generation: u64,
    capability: Capability,
    once_expires: Option<Instant>,
}

pub struct Host {
    identity: HostIdentity,
    authorization_locked: bool,
    // None permanently closes authorization after a failed allocation.
    next_generation: Option<u64>,
    plugin_limit: Option<usize>,
    plugins: HashMap<String, Plugin>,
    // Includes consumers of providers that have not yet been installed.
    consumers: HashMap<String, HashSet<String>>,
}

impl Host {
    pub fn new() -> Result<Self, HostError> {
        let identity = NEXT_HOST
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |x| x.checked_add(1))
            .map_err(|_| HostError::Exhausted)?;
        Ok(Self {
            identity: HostIdentity(identity),
            authorization_locked: false,
            next_generation: Some(1),
            plugin_limit: None,
            plugins: HashMap::new(),
            consumers: HashMap::new(),
        })
    }

    /// A trusted deployment can limit installed plugins without reserving slots.
    /// Zero denies all installations. The default host grows on demand.
    pub fn with_plugin_limit(limit: usize) -> Result<Self, HostError> {
        Ok(Self {
            plugin_limit: Some(limit),
            ..Self::new()?
        })
    }

    /// Stable across moves and plugin lifecycle changes, unique per new Host.
    /// This ID cannot bind a tenant or deployment across process restarts.
    pub fn identity(&self) -> HostIdentity {
        self.identity
    }

    /// Whether the trusted control plane has suspended all protected calls.
    /// This state is independent of session, key and operating-system locks.
    pub fn authorization_locked(&self) -> bool {
        self.authorization_locked
    }

    /// Revoke every grant and disable enabled plugins without allocating a
    /// generation. This remains available after generation exhaustion.
    /// Callers own cancellation and cleanup of work outside this Host.
    pub fn lock_authorization(&mut self) {
        if self.authorization_locked {
            return;
        }
        self.authorization_locked = true;
        for plugin in self.plugins.values_mut() {
            plugin.grants.clear();
            if plugin.state == PluginState::Enabled {
                plugin.state = PluginState::Disabled;
            }
        }
    }

    /// Permit new explicit decisions and lifecycle changes. Previous grants
    /// and enabled states remain revoked; exhaustion requires a new Host.
    pub fn unlock_authorization(&mut self) -> Result<(), HostError> {
        if self.next_generation.is_none() {
            return Err(HostError::Exhausted);
        }
        self.authorization_locked = false;
        Ok(())
    }

    fn allocate_generation(&mut self) -> Result<u64, HostError> {
        let current = self.next_generation.ok_or(HostError::Exhausted)?;
        self.next_generation = current.checked_add(1);
        self.next_generation
            .map(|_| current)
            .ok_or(HostError::Exhausted)
    }

    pub fn install(&mut self, manifest: Manifest) -> Result<(), HostError> {
        manifest
            .validate()
            .map_err(|_| HostError::InvalidManifest)?;
        self.install_validated(manifest)
    }

    /// The GUI host uses Echo internally to render a registered client widget.
    /// The installed package and its user-selectable permissions remain unmodified.
    pub fn install_widget(&mut self, mut manifest: Manifest) -> Result<(), HostError> {
        manifest
            .validate()
            .map_err(|_| HostError::InvalidManifest)?;
        if manifest.has_client_widget() {
            manifest.permissions.push(crate::Permission {
                capability: Capability::Echo,
                scope: "self".into(),
                purpose: "Render the widget view".into(),
                required: true,
            });
        }
        self.install_validated(manifest)
    }

    fn install_validated(&mut self, manifest: Manifest) -> Result<(), HostError> {
        if self.plugins.contains_key(&manifest.name) {
            return Err(HostError::Conflict);
        }
        if self
            .plugin_limit
            .is_some_and(|limit| self.plugins.len() >= limit)
        {
            return Err(HostError::Capacity);
        }
        self.validate_dependency_install(&manifest)?;
        let generation = self.allocate_generation()?;
        for dependency in &manifest.dependencies {
            self.consumers
                .entry(dependency.name.clone())
                .or_default()
                .insert(manifest.name.clone());
        }
        self.plugins.insert(
            manifest.name.clone(),
            Plugin {
                allowed_capabilities: manifest.permissions.iter().map(|p| p.capability).collect(),
                manifest,
                state: PluginState::Installed,
                generation,
                grants: HashMap::new(),
                denied: Vec::new(),
                dependency_generations: Vec::new(),
            },
        );
        Ok(())
    }

    /// Narrow deployment ceilings as one transaction, without granting consent.
    /// Every target is validated before spending one generation or changing any
    /// plugin. Callers retain ownership of cancellation and external resources.
    pub fn restrict_capabilities(
        &mut self,
        limits: &[(&str, &[Capability])],
    ) -> Result<(), HostError> {
        if limits.len() > self.plugins.len() {
            return Err(HostError::InvalidPolicy);
        }
        let mut changed = false;
        let mut seen = HashSet::new();
        for &(id, allowed) in limits {
            if limits.len() > 1 && !seen.insert(id) {
                return Err(HostError::InvalidPolicy);
            }
            let plugin = self.plugins.get(id).ok_or(HostError::Missing)?;
            for (index, capability) in allowed.iter().enumerate() {
                if allowed[..index].contains(capability) {
                    return Err(HostError::InvalidPolicy);
                }
                if !plugin
                    .manifest
                    .permissions
                    .iter()
                    .any(|p| p.capability == *capability)
                {
                    return Err(HostError::Undeclared);
                }
                if !plugin.allowed_capabilities.contains(capability) {
                    return Err(HostError::PolicyNotRestrictive);
                }
            }
            changed |= allowed.len() != plugin.allowed_capabilities.len();
        }
        if !changed {
            return Ok(());
        }
        // Tickets also bind plugin ID, so a shared generation for this atomic
        // batch cannot make one plugin's ticket valid for another plugin.
        let generation = self.allocate_generation()?;
        for (id, allowed) in limits {
            let plugin = self
                .plugins
                .get_mut(*id)
                .expect("validated plugin must exist");
            if allowed.len() == plugin.allowed_capabilities.len() {
                continue;
            }
            plugin.generation = generation;
            plugin.allowed_capabilities.clear();
            plugin.allowed_capabilities.extend_from_slice(allowed);
            plugin
                .grants
                .retain(|capability, _| allowed.contains(capability));
            if plugin
                .manifest
                .permissions
                .iter()
                .any(|p| p.required && !allowed.contains(&p.capability))
            {
                plugin.state = PluginState::Disabled;
            }
        }
        Ok(())
    }

    /// Trusted host decision, deliberately not exposed to JavaScript.
    pub fn decide(
        &mut self,
        id: &str,
        capability: Capability,
        consent: Consent,
        ttl: Duration,
    ) -> Result<(), HostError> {
        let p = self.plugins.get(id).ok_or(HostError::Missing)?;
        let required = p
            .manifest
            .permissions
            .iter()
            .find(|p| p.capability == capability)
            .ok_or(HostError::Undeclared)?
            .required;
        let expires = if consent == Consent::Allow {
            if ttl.is_zero() || ttl > MAX_GRANT {
                return Err(HostError::InvalidLifetime);
            }
            Some(
                Instant::now()
                    .checked_add(ttl)
                    .ok_or(HostError::InvalidLifetime)?,
            )
        } else {
            None
        };
        if consent == Consent::Allow && self.authorization_locked {
            return Err(HostError::AuthorizationLocked);
        }
        if consent == Consent::Allow && !p.allowed_capabilities.contains(&capability) {
            return Err(HostError::PolicyDenied);
        }
        let generation = self.allocate_generation()?;
        let p = self.plugins.get_mut(id).ok_or(HostError::Missing)?;
        p.generation = generation;
        match expires {
            Some(expires) => {
                p.denied.retain(|denied| *denied != capability);
                p.grants.insert(capability, Grant { expires });
            }
            None => {
                p.grants.remove(&capability);
                if capability.client_only() && !p.denied.contains(&capability) {
                    p.denied.push(capability);
                }
                if required && p.state == PluginState::Enabled {
                    p.state = PluginState::Disabled;
                }
            }
        }
        Ok(())
    }

    pub fn enable(&mut self, id: &str) -> Result<(), HostError> {
        let p = self.plugins.get(id).ok_or(HostError::Missing)?;
        if self.authorization_locked {
            return Err(HostError::AuthorizationLocked);
        }
        if p.manifest
            .permissions
            .iter()
            .any(|r| r.required && !p.allowed_capabilities.contains(&r.capability))
        {
            return Err(HostError::PolicyDenied);
        }
        let now = Instant::now();
        if p.manifest.permissions.iter().any(|request| {
            request.required
                && p.grants
                    .get(&request.capability)
                    .is_none_or(|g| now >= g.expires)
        }) {
            return Err(HostError::PermissionDenied);
        }
        let dependency_generations = self.bind_dependencies(p, now)?;
        let generation = self.allocate_generation()?;
        let p = self.plugins.get_mut(id).ok_or(HostError::Missing)?;
        p.generation = generation;
        p.state = PluginState::Enabled;
        p.dependency_generations = dependency_generations;
        Ok(())
    }

    pub fn disable(&mut self, id: &str) -> Result<(), HostError> {
        if !self.plugins.contains_key(id) {
            return Err(HostError::Missing);
        }
        let generation = self.allocate_generation()?;
        let p = self.plugins.get_mut(id).ok_or(HostError::Missing)?;
        p.generation = generation;
        p.state = PluginState::Disabled;
        Ok(())
    }

    pub fn uninstall(&mut self, id: &str) -> Result<(), HostError> {
        let plugin = self.plugins.remove(id).ok_or(HostError::Missing)?;
        for dependency in plugin.manifest.dependencies {
            let consumers = self
                .consumers
                .get_mut(&dependency.name)
                .expect("indexed dependency");
            consumers.remove(id);
            if consumers.is_empty() {
                self.consumers.remove(&dependency.name);
            }
        }
        Ok(())
    }

    pub fn status(&self, id: &str) -> Result<PluginStatus, HostError> {
        let p = self.plugins.get(id).ok_or(HostError::Missing)?;
        Ok(PluginStatus {
            id: id.to_owned(),
            state: p.state,
            generation: p.generation,
        })
    }

    /// Currently unexpired grants for trusted management. These do not reserve a call.
    pub fn granted_capabilities(&self, id: &str) -> Result<Vec<Capability>, HostError> {
        let plugin = self.plugins.get(id).ok_or(HostError::Missing)?;
        let now = Instant::now();
        Ok(plugin
            .manifest
            .permissions
            .iter()
            .filter_map(|p| {
                plugin
                    .grants
                    .get(&p.capability)
                    .filter(|grant| grant.expires > now)
                    .map(|_| p.capability)
            })
            .collect())
    }

    /// Metadata from the installed manifest only. The owning package controls reads.
    pub fn resource_size(&self, id: &str, name: &str) -> Option<usize> {
        self.plugins
            .get(id)?
            .manifest
            .resources
            .iter()
            .find(|resource| resource.name == name)
            .map(|resource| resource.bytes)
    }

    pub fn plugin_count(&self) -> usize {
        self.plugins.len()
    }

    fn authorized(
        &self,
        id: &str,
        capability: Capability,
        once: bool,
    ) -> Result<&Plugin, HostError> {
        let p = self.plugins.get(id).ok_or(HostError::Missing)?;
        if self.authorization_locked {
            return Err(HostError::AuthorizationLocked);
        }
        if p.manifest.permissions.iter().any(|r| {
            !p.allowed_capabilities.contains(&r.capability)
                && (r.required || r.capability == capability)
        }) {
            return Err(HostError::PolicyDenied);
        }
        if p.state != PluginState::Enabled {
            return Err(HostError::Disabled);
        }
        if !p
            .manifest
            .permissions
            .iter()
            .any(|r| r.capability == capability)
        {
            return Err(HostError::Undeclared);
        }
        if self.next_generation.is_none() {
            return Err(HostError::Exhausted);
        }
        let now = Instant::now();
        if p.manifest
            .permissions
            .iter()
            .any(|r| r.required && p.grants.get(&r.capability).is_none_or(|g| now >= g.expires))
            || (!once && p.grants.get(&capability).is_none_or(|g| now >= g.expires))
        {
            return Err(HostError::PermissionDenied);
        }
        self.validate_dependencies(p, now)?;
        Ok(p)
    }

    /// Check current call prerequisites without issuing a ticket.
    /// Success does not reserve permission for later execution or commit.
    pub fn check_call(&self, id: &str, capability: Capability) -> Result<(), HostError> {
        self.authorized(id, capability, false).map(|_| ())
    }

    pub fn begin_call(&self, id: &str, capability: Capability) -> Result<CallTicket, HostError> {
        let p = self.authorized(id, capability, false)?;
        Ok(CallTicket {
            host: self.identity,
            plugin: id.to_owned(),
            generation: p.generation,
            capability,
            once_expires: None,
        })
    }

    pub fn finish_call(
        &self,
        id: &str,
        ticket: CallTicket,
        actual: Capability,
    ) -> Result<(), HostError> {
        self.validate_call(id, &ticket, actual)
    }

    /// Check a trusted caller's retained lease without consuming it.
    /// This is a freshness check, not a commit or a promise of future validity.
    pub fn validate_call(
        &self,
        id: &str,
        ticket: &CallTicket,
        actual: Capability,
    ) -> Result<(), HostError> {
        if ticket.host != self.identity || ticket.plugin != id {
            return Err(HostError::StaleTicket);
        }
        let p = self.plugins.get(id).ok_or(HostError::StaleTicket)?;
        if ticket.generation != p.generation {
            return Err(HostError::StaleTicket);
        }
        if actual != ticket.capability {
            return Err(HostError::CapabilityChanged);
        }
        if ticket
            .once_expires
            .is_some_and(|expires| Instant::now() >= expires)
        {
            return Err(HostError::PermissionDenied);
        }
        self.authorized(id, actual, ticket.once_expires.is_some())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
