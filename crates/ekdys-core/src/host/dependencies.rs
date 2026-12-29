//! Dependency metadata and instance bindings, without execution owners.

use super::{Host, HostError, Manifest, Plugin, PluginState};
use std::{collections::HashSet, time::Instant};

#[derive(Default)]
struct Readiness<'a> {
    checked: HashSet<&'a str>,
    pending: Vec<&'a Plugin>,
}

impl<'a> Readiness<'a> {
    fn require(&mut self, provider: &'a Plugin, now: Instant) -> Result<(), HostError> {
        if !self.checked.insert(&provider.manifest.name) {
            return Ok(());
        }
        if provider.state != PluginState::Enabled
            || provider.manifest.permissions.iter().any(|permission| {
                permission.required
                    && (!provider
                        .allowed_capabilities
                        .contains(&permission.capability)
                        || provider
                            .grants
                            .get(&permission.capability)
                            .is_none_or(|grant| now >= grant.expires))
            })
        {
            return Err(HostError::DependencyUnavailable);
        }
        self.pending.push(provider);
        Ok(())
    }
}

impl Host {
    /// Installation may precede providers, but no installed edge may conflict.
    /// Every new cycle must pass through this candidate; optional present edges
    /// participate too. All checks precede generation allocation and insertion.
    pub(super) fn validate_dependency_install(
        &self,
        candidate: &Manifest,
    ) -> Result<(), HostError> {
        for dependency in &candidate.dependencies {
            if let Some(provider) = self.plugins.get(&dependency.name)
                && (dependency.version != provider.manifest.version
                    || candidate.target != provider.manifest.target)
            {
                return Err(HostError::DependencyConflict);
            }
        }
        // No incoming edge means no new cycle, even for a deep provider graph.
        let Some(consumers) = self.consumers.get(&candidate.name) else {
            return Ok(());
        };
        for id in consumers {
            let consumer = &self.plugins[id].manifest;
            if consumer.target != candidate.target
                || consumer.dependencies.iter().any(|dependency| {
                    dependency.name == candidate.name && dependency.version != candidate.version
                })
            {
                return Err(HostError::DependencyConflict);
            }
        }
        if candidate.dependencies.is_empty() {
            return Ok(());
        }
        let mut visited = HashSet::new();
        let mut pending = vec![candidate];
        while let Some(consumer) = pending.pop() {
            for dependency in &consumer.dependencies {
                if dependency.name == candidate.name {
                    return Err(HostError::DependencyCycle);
                }
                if let Some(provider) = self.plugins.get(&dependency.name)
                    && visited.insert(&provider.manifest.name)
                {
                    pending.push(&provider.manifest);
                }
            }
        }
        Ok(())
    }

    /// Binding is explicit and does not enable, approve or retain a provider.
    /// Provider changes invalidate this instance even if it later becomes ready.
    pub(super) fn bind_dependencies(
        &self,
        plugin: &Plugin,
        now: Instant,
    ) -> Result<Vec<u64>, HostError> {
        if self.next_generation.is_none() {
            return Err(HostError::Exhausted);
        }
        let mut generations = Vec::new();
        let mut readiness = Readiness::default();
        for dependency in &plugin.manifest.dependencies {
            let Some(provider) = self.plugins.get(&dependency.name) else {
                if dependency.required {
                    return Err(HostError::DependencyMissing);
                }
                continue;
            };
            if dependency.version != provider.manifest.version
                || plugin.manifest.target != provider.manifest.target
            {
                return Err(HostError::DependencyConflict);
            }
            if dependency.required {
                // Check in declaration order, retaining completed providers
                // across roots so a shared subtree is only traversed once.
                readiness.require(provider, now)?;
                self.check_bindings(&mut readiness, now)?;
                generations.push(provider.generation);
            }
        }
        Ok(generations)
    }

    /// No-dependency calls retain the original constant-time path and allocate
    /// no traversal state. A diamond visits each installed provider at most once.
    pub(super) fn validate_dependencies(
        &self,
        plugin: &Plugin,
        now: Instant,
    ) -> Result<(), HostError> {
        if plugin.dependency_generations.is_empty()
            && !plugin
                .manifest
                .dependencies
                .iter()
                .any(|dependency| dependency.required)
        {
            return Ok(());
        }
        let mut readiness = Readiness::default();
        readiness.pending.push(plugin);
        self.check_bindings(&mut readiness, now)
    }

    fn check_bindings<'a>(
        &'a self,
        readiness: &mut Readiness<'a>,
        now: Instant,
    ) -> Result<(), HostError> {
        while let Some(plugin) = readiness.pending.pop() {
            let mut generations = plugin.dependency_generations.iter();
            for dependency in &plugin.manifest.dependencies {
                if !dependency.required {
                    continue;
                }
                let generation = generations.next().ok_or(HostError::DependencyUnavailable)?;
                let provider = self
                    .plugins
                    .get(&dependency.name)
                    .ok_or(HostError::DependencyUnavailable)?;
                // Even shared providers can have stale incoming bindings.
                if provider.generation != *generation
                    || provider.manifest.version != dependency.version
                    || provider.manifest.target != plugin.manifest.target
                {
                    return Err(HostError::DependencyUnavailable);
                }
                readiness.require(provider, now)?;
            }
            if generations.next().is_some() {
                return Err(HostError::DependencyUnavailable);
            }
        }
        Ok(())
    }
}
