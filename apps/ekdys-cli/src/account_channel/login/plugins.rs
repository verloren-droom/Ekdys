//! The private account frontend owns remote IDs. Callers use local generations.
use super::*;
use ekdys_package::Package;
use ekdys_peer::{TrafficSample, account::plugins as protocol};
use ring::rand::{SecureRandom, SystemRandom};

struct Session {
    plugin: String,
    package: protocol::PackageDigest,
    widget_id: u64,
    lease: Zeroizing<[u8; 32]>,
    remote: Zeroizing<protocol::SessionId>,
    background: bool,
    opened: Instant,
    uploaded: u64,
    downloaded: u64,
}

pub(super) struct PluginSessions {
    leases: Vec<Session>,
    foreground: bool,
}

impl PluginSessions {
    pub(super) fn new() -> Self {
        Self {
            leases: Vec::new(),
            foreground: true,
        }
    }

    pub(super) fn open(
        &mut self,
        session: &mut AccountSession<'_, '_, '_>,
        package: &Package,
        widget_id: u64,
        background: bool,
    ) -> Result<Option<Zeroizing<String>>, &'static str> {
        if widget_id == 0
            || (!self.foreground && !background)
            || (background
                && !package.manifest().permissions.iter().any(|permission| {
                    permission.capability == ekdys_core::Capability::BackgroundRun
                }))
        {
            return Ok(None);
        }
        let plugin = &package.manifest().name;
        let digest = package.sha256();
        if let Some(index) = self
            .leases
            .iter()
            .position(|active| active.plugin == *plugin)
        {
            let active = &self.leases[index];
            if active.package != *digest
                || active.widget_id != widget_id
                || active.background != background
            {
                return Ok(None);
            }
            if session.check_plugin(&active.package, &active.remote)? {
                return Ok(Some(Zeroizing::new(encode_hex(&*active.lease))));
            }
            self.leases.swap_remove(index);
            return Ok(None);
        }
        let mut lease = Zeroizing::new([0; 32]);
        SystemRandom::new()
            .fill(&mut *lease)
            .map_err(|_| "account_plugin_random")?;
        if *lease == [0; 32] || self.leases.iter().any(|active| active.lease == lease) {
            return Err("account_plugin_random");
        }
        let Some(remote) = session.open_plugin(digest, background)?.lease() else {
            return Ok(None);
        };
        let handle = Zeroizing::new(encode_hex(&*lease));
        self.leases.push(Session {
            plugin: plugin.clone(),
            package: *digest,
            widget_id,
            lease,
            remote,
            background,
            opened: Instant::now(),
            uploaded: 0,
            downloaded: 0,
        });
        Ok(Some(handle))
    }

    pub(super) fn use_lease(
        &mut self,
        session: &mut AccountSession<'_, '_, '_>,
        plugin: &str,
        widget_id: u64,
        lease: &str,
        close: bool,
    ) -> Result<bool, &'static str> {
        let Some(index) = self.find(plugin, widget_id, lease) else {
            return Ok(false);
        };
        if close {
            let active = self.leases.swap_remove(index);
            session.close_plugin(&active.package, &active.remote)
        } else {
            let active = &self.leases[index];
            let accepted = session.check_plugin(&active.package, &active.remote)?;
            if !accepted {
                self.leases.swap_remove(index);
            }
            Ok(accepted)
        }
    }

    pub(super) fn profile(
        &self,
        session: &mut AccountSession<'_, '_, '_>,
        plugin: &str,
        widget_id: u64,
        lease: &str,
    ) -> Result<Option<profile::Profile>, &'static str> {
        let Some(index) = self.find(plugin, widget_id, lease) else {
            return Ok(None);
        };
        let active = &self.leases[index];
        session.plugin_profile(&active.package, &active.remote)
    }

    pub(super) fn call(
        &self,
        session: &mut AccountSession<'_, '_, '_>,
        plugin: &str,
        widget_id: u64,
        lease: &str,
        value: &str,
    ) -> Result<protocol::CallReply, &'static str> {
        let Some(index) = self.find(plugin, widget_id, lease) else {
            return Ok(protocol::CallReply::Denied);
        };
        let active = &self.leases[index];
        match session.call_plugin(&active.package, &active.remote, value) {
            // The peer validates the value before sending a command.
            Err("account_plugin_call_invalid") => Ok(protocol::CallReply::Rejected),
            result => result,
        }
    }

    pub(super) fn record_traffic(
        &mut self,
        plugin: &str,
        widget_id: u64,
        lease: &str,
        sample: &TrafficSample,
    ) {
        if let Some(index) = self.find(plugin, widget_id, lease) {
            let active = &mut self.leases[index];
            active.uploaded = active.uploaded.saturating_add(sample.uploaded);
            active.downloaded = active.downloaded.saturating_add(sample.downloaded);
        }
    }

    pub(super) fn traffic(
        &self,
        plugin: &str,
        widget_id: u64,
        lease: &str,
    ) -> Option<TrafficSample> {
        let active = &self.leases[self.find(plugin, widget_id, lease)?];
        Some(TrafficSample {
            uploaded: active.uploaded,
            downloaded: active.downloaded,
            elapsed_micros: active.opened.elapsed().as_micros().max(1) as u64,
        })
    }

    fn find(&self, plugin: &str, widget_id: u64, lease: &str) -> Option<usize> {
        let lease = Zeroizing::new(parse_hex::<32>(lease)?);
        self.leases.iter().position(|active| {
            active.lease == lease && active.widget_id == widget_id && active.plugin == plugin
        })
    }

    pub(super) fn foreground(
        &mut self,
        session: &mut AccountSession<'_, '_, '_>,
        foreground: bool,
    ) -> Result<(), &'static str> {
        if self.foreground == foreground {
            return Ok(());
        }
        self.foreground = foreground;
        if !foreground {
            self.leases.retain(|lease| lease.background);
        }
        session.set_plugin_foreground(foreground)
    }
}
