//! Trusted package acquisition; no hooks, execution, account state or grants.

#[cfg(any(unix, windows))]
mod download;
mod https;
#[cfg(any(unix, windows))]
mod install;
mod releases;
mod updates;
#[cfg(any(unix, windows))]
pub use install::{install_archive, install_local, install_signed_archive};
#[cfg(any(unix, windows))]
pub use releases::install_release;
pub use updates::check_directory_update;
#[cfg(any(unix, windows))]
pub(crate) use updates::validate_candidate;
#[cfg(any(unix, windows))]
pub(crate) use updates::{check_server_update, check_update};

use ekdys_package::Package;
use ekdys_peer::tcp::first_public_ipv4;
use std::{
    net::{Ipv4Addr, ToSocketAddrs},
    time::{Duration, Instant},
};

pub const ACQUISITION_TIMEOUT: Duration = crate::PACKAGE_OPERATION_TIMEOUT;

/// Read-only package identity shared by the GUI and terminal inspectors.
pub fn inspection(package: &Package, archive: Option<&str>) -> serde_json::Value {
    let manifest = package.manifest();
    let mut report = serde_json::json!({
        "name": manifest.name,
        "version": manifest.version,
        "sha256": ekdys_core::encoding::encode_hex(package.sha256()),
        "packageBytes": package.byte_len(),
        "navigationLabel": manifest.navigation_label(),
        "navigationLabels": manifest.navigation_labels(),
    });
    if let Some(digest) = archive {
        report["archiveSha256"] = digest.into();
    }
    report
}

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stage {
    Manifest,
    #[cfg(any(unix, windows))]
    Source,
    #[cfg(any(unix, windows))]
    Resources,
    Archive,
    Verifying,
    #[cfg(any(unix, windows))]
    Installing,
    #[cfg(any(unix, windows))]
    Starting,
}

type Progress<'a> = &'a dyn Fn(Stage, Option<(usize, usize)>) -> Result<(), &'static str>;

/// One caller-owned absolute budget; cancellation never creates a monitor task.
pub struct Control<'a> {
    deadline: Instant,
    cancelled: &'a dyn Fn() -> bool,
    progress: Option<Progress<'a>>,
    file: Option<Stage>,
}

impl<'a> Control<'a> {
    pub(crate) fn until(deadline: Instant, cancelled: &'a dyn Fn() -> bool) -> Self {
        Self {
            deadline,
            cancelled,
            progress: None,
            file: None,
        }
    }

    pub fn new(cancelled: &'a dyn Fn() -> bool) -> Self {
        Self::until(Instant::now() + ACQUISITION_TIMEOUT, cancelled)
    }

    #[cfg(any(unix, windows))]
    pub(crate) fn with_progress(mut self, progress: Option<Progress<'a>>) -> Self {
        self.progress = progress;
        self
    }

    pub(crate) fn stage(&self, stage: Stage) -> Result<(), &'static str> {
        self.progress.map_or(Ok(()), |report| report(stage, None))
    }

    pub(crate) fn check(&self) -> Result<(), &'static str> {
        if (self.cancelled)() {
            Err("package_cancelled")
        } else if Instant::now() >= self.deadline {
            Err("package_deadline_exceeded")
        } else {
            Ok(())
        }
    }
}

#[cfg(any(unix, windows))]
pub(crate) use download::acquire_client;

fn resolve_public(host: &str, control: &Control<'_>) -> Result<Ipv4Addr, &'static str> {
    control.check()?;
    let addresses = (host, 443)
        .to_socket_addrs()
        .map_err(|_| "package_connect_failed")?;
    let address = first_public_ipv4(addresses).ok_or("package_connect_failed")?;
    control.check()?;
    Ok(address)
}

#[cfg(all(test, unix))]
mod tests;
