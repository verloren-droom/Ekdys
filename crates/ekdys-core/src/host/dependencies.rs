//! Bounded dependency metadata and instance bindings, without execution owners.

use super::{Host, HostError, Manifest, Plugin, PluginState};
use std::{collections::HashSet, time::Instant};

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
        for consumer in self.plugins.values() {
            if consumer.manifest.dependencies.iter().any(|dependency| {
                dependency.name == candidate.name
                    && (dependency.version != candidate.version
                        || consumer.manifest.target != candidate.target)
            }) {
                return Err(HostError::DependencyConflict);
            }
        }
        let mut visited = HashSet::new();
        for dependency in &candidate.dependencies {
            if self.dependency_reaches(&dependency.name, &candidate.name, &mut visited) {
                return Err(HostError::DependencyCycle);
            }
        }
        Ok(())
    }

    fn dependency_reaches<'a>(
        &'a self,
        id: &'a str,
        destination: &str,
        visited: &mut HashSet<&'a str>,
    ) -> bool {
        if id == destination {
            return true;
        }
        let Some(plugin) = self.plugins.get(id) else {
            return false;
        };
        if !visited.insert(id) {
            return false;
        }
        plugin
            .manifest
            .dependencies
            .iter()
            .any(|dependency| self.dependency_reaches(&dependency.name, destination, visited))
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
        let mut checked = HashSet::new();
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
                self.dependency_ready(provider, now, &mut checked)?;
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
        self.dependency_bindings_ready(plugin, now, &mut HashSet::new())
    }

    fn dependency_ready<'a>(
        &'a self,
        plugin: &'a Plugin,
        now: Instant,
        checked: &mut HashSet<&'a str>,
    ) -> Result<(), HostError> {
        if !checked.insert(&plugin.manifest.name) {
            return Ok(());
        }
        if plugin.state != PluginState::Enabled
            || self.next_generation.is_none()
            || plugin.manifest.permissions.iter().any(|permission| {
                permission.required
                    && (!plugin.allowed_capabilities.contains(&permission.capability)
                        || plugin
                            .grants
                            .get(&permission.capability)
                            .is_none_or(|grant| now >= grant.expires))
            })
        {
            return Err(HostError::DependencyUnavailable);
        }
        self.dependency_bindings_ready(plugin, now, checked)
    }

    fn dependency_bindings_ready<'a>(
        &'a self,
        plugin: &'a Plugin,
        now: Instant,
        checked: &mut HashSet<&'a str>,
    ) -> Result<(), HostError> {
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
            if provider.generation != *generation
                || provider.manifest.version != dependency.version
                || provider.manifest.target != plugin.manifest.target
            {
                return Err(HostError::DependencyUnavailable);
            }
            self.dependency_ready(provider, now, checked)?;
        }
        if generations.next().is_some() {
            return Err(HostError::DependencyUnavailable);
        }
        Ok(())
    }
}
