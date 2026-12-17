//! Immutable admitted client sources beside their single Host authority.
//! Worker calculations produce requests, never grants or network resources.
use super::peers::{Pending, Selection};
use crate::peers::{Control, EXCHANGE_TIMEOUT};
use ekdys_core::{Capability, Consent, Host};
use ekdys_executor::{ExecutionReport, WorkerCommand};
use ekdys_package::Package;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub struct ClientPlugins {
    host: Host,
    packages: HashMap<String, Package>,
}
/// Trusted invocation context, not a deserializable plugin message.
pub struct PeerCall<'context, 'cancel> {
    pub plugin: &'context str,
    pub selection: Selection,
    pub input: &'context str,
    pub started: Instant,
    pub cancelled: &'cancel dyn Fn() -> bool,
}
impl ClientPlugins {
    pub fn new() -> Result<Self, &'static str> {
        Ok(Self {
            host: Host::new().map_err(|e| e.code())?,
            packages: HashMap::new(),
        })
    }
    /// Read-only authority for existing Pending/Prepared consumers. No source
    /// replacement can bypass this owner's install/uninstall lifecycle.
    pub fn host(&self) -> &Host {
        &self.host
    }
    /// Admission is separate from installation, activation and user consent.
    pub fn install(&mut self, package: Package) -> Result<(), &'static str> {
        if package.manifest().target != "client" {
            return Err("client_package_required");
        }
        self.host
            .install(package.manifest().clone())
            .map_err(|e| e.code())?;
        self.packages
            .insert(package.manifest().name.clone(), package);
        Ok(())
    }
    pub fn enable(&mut self, plugin: &str) -> Result<(), &'static str> {
        self.host.enable(plugin).map_err(|e| e.code())
    }
    pub fn disable(&mut self, plugin: &str) -> Result<(), &'static str> {
        self.host.disable(plugin).map_err(|e| e.code())
    }
    pub fn uninstall(&mut self, plugin: &str) -> Result<(), &'static str> {
        self.host.uninstall(plugin).map_err(|e| e.code())?;
        self.packages.remove(plugin);
        Ok(())
    }
    pub fn restrict_capabilities(
        &mut self,
        limits: &[(&str, &[Capability])],
    ) -> Result<(), &'static str> {
        self.host
            .restrict_capabilities(limits)
            .map_err(|e| e.code())
    }
    pub fn reset_consent(
        &mut self,
        plugin: &str,
        capability: Capability,
    ) -> Result<(), &'static str> {
        self.host
            .reset_consent(plugin, capability)
            .map_err(|e| e.code())
    }
    pub fn decide<'a>(
        &mut self,
        pending: Pending<'a>,
        consent: Consent,
    ) -> Result<super::peers::Prepared<'a>, &'static str> {
        pending.decide(&mut self.host, consent)
    }
    /// Bind an already computed SDK request to the original installed package.
    /// Trusted runtime assembly supplies this context, never plugin JSON.
    pub fn bind_peer<'a>(&self, call: PeerCall<'_, 'a>) -> Result<Pending<'a>, &'static str> {
        if !self.packages.contains_key(call.plugin) {
            return Err("plugin_missing");
        }
        Pending::new(
            &self.host,
            call.plugin,
            call.input,
            call.selection,
            call.started,
            call.cancelled,
        )
    }
    /// Trusted caller supplies the actual plugin, selection, worker and original
    /// start/cancellation. Neither input nor output can select another source.
    /// Executor owns and joins a fresh process/VM before returning any request.
    pub fn request_peer<'a>(
        &self,
        call: PeerCall<'_, 'a>,
        command: WorkerCommand,
        report: &mut ExecutionReport,
    ) -> Result<Pending<'a>, &'static str> {
        let PeerCall {
            plugin,
            selection,
            input,
            started,
            cancelled,
        } = call;
        *report = ExecutionReport::default();
        let control = Control::new(started, cancelled);
        control.check()?;
        selection.current()?;
        let package = self.packages.get(plugin).ok_or("plugin_missing")?;
        let mode = selection.mode();
        let consent = self
            .host
            .request_once(plugin, mode.capability(), started + EXCHANGE_TIMEOUT)
            .map_err(|e| e.code())?;
        let timeout = (started + EXCHANGE_TIMEOUT)
            .checked_duration_since(Instant::now())
            .filter(|v| !v.is_zero())
            .ok_or("peer_deadline_exceeded")?
            .min(Duration::from_secs(1));
        let stopping = || {
            control.check().is_err()
                || selection.check().is_err()
                || self.host.inspect_consent(&consent).is_err()
        };
        let output = ekdys_executor::execute(
            command,
            package.program(),
            input,
            timeout,
            &stopping,
            report,
        );
        // Finish observation even on a worker failure; never grant or retry.
        let current = control.check().and_then(|()| {
            self.host
                .inspect_consent(&consent)
                .map(|_| ())
                .map_err(|e| e.code())
        });
        let output = Zeroizing::new(output.map_err(|e| e.code())?);
        current?;
        Pending::evaluated(&self.host, selection, consent, &output, started, cancelled)
    }
}

impl ClientPlugins {
    /// Run the actual async plugin in its own worker. The trusted caller alone
    /// supplies approval and readiness, never serialized function names or grants.
    pub fn exchange_peer(
        &mut self,
        call: PeerCall<'_, '_>,
        command: WorkerCommand,
        report: &mut ExecutionReport,
        approve: impl FnOnce(&super::peers::Details<'_>) -> Result<Consent, &'static str>,
        ready: impl FnOnce(std::net::SocketAddrV4) -> Result<(), &'static str>,
    ) -> Result<ekdys_core::JsonText, &'static str> {
        *report = ExecutionReport::default();
        let PeerCall {
            plugin,
            selection,
            input,
            started,
            cancelled,
        } = call;
        Control::new(started, cancelled).check()?;
        selection.current()?;
        let package = self.packages.get(plugin).ok_or("plugin_missing")?;
        // A disabled/denied/undeclared plugin must not execute just to discover
        // that it cannot request this operation. Retain the original Host
        // request across computation; it is not consent or a reusable grant.
        let consent = self
            .host
            .request_once(
                plugin,
                selection.mode().capability(),
                started + EXCHANGE_TIMEOUT,
            )
            .map_err(|e| e.code())?;
        let mut completed = None;
        let stopping = || cancelled();
        let output = ekdys_executor::execute_interactive(
            command,
            package.program(),
            input,
            started + EXCHANGE_TIMEOUT,
            &stopping,
            report,
            |request| {
                let pending = Pending::evaluated(
                    &self.host, selection, consent, request, started, cancelled,
                )?;
                let consent = approve(&pending.details(&self.host)?)?;
                let prepared = pending.decide(&mut self.host, consent)?;
                let (result, guard) = prepared.exchange_retained(&self.host, ready)?;
                completed = Some(guard);
                Ok(result.into_string())
            },
        );
        // A failure after any exchange keeps unknown even if VM conversion or
        // child termination failed; never replay a successful remote release.
        let guard = match completed {
            Some(guard) => guard,
            None => return output.and(Err("peer_request_invalid")),
        };
        let text = output.map_err(|_| "peer_exchange_unknown")?;
        let result = ekdys_core::JsonText::new(text).map_err(|_| "peer_exchange_unknown")?;
        guard.check(&self.host)?;
        Ok(result)
    }
}
