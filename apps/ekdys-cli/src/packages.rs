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
    cell::Cell,
    net::{Ipv4Addr, ToSocketAddrs},
    rc::Rc,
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

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize)]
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

#[derive(Clone, Copy)]
struct Download {
    stage: Stage,
    offset: usize,
    total: Option<usize>,
}

/// All parts of a download share the same clock. Forward progress keeps
/// the operation alive regardless of how often the UI receives an update.
struct Reporter<'a> {
    notify: Progress<'a>,
    last: Cell<Option<(Stage, Instant)>>,
}

impl Reporter<'_> {
    fn send(
        &self,
        stage: Stage,
        counts: Option<(usize, usize)>,
        now: Instant,
    ) -> Result<(), &'static str> {
        if let Some((previous, sent)) = self.last.get()
            && previous == stage
        {
            // Coalesce repeated phase transitions and sample on the same
            // scale as the percentage display over one idle window.
            let Some((received, total)) = counts else {
                return Ok(());
            };
            if received < total && now.duration_since(sent) < ACQUISITION_TIMEOUT / 100 {
                return Ok(());
            }
        }
        (self.notify)(stage, counts)?;
        self.last.set(Some((stage, now)));
        Ok(())
    }
}

/// Only forward progress on a finite body may move the idle deadline.
/// A blocked transfer, DNS or repeated checks share the same deadline.
#[derive(Clone)]
pub struct Control<'a> {
    deadline: Rc<Cell<Instant>>,
    activity: Option<&'a dyn Fn() -> Result<(), &'static str>>,
    cancelled: &'a dyn Fn() -> bool,
    progress: Option<Rc<Reporter<'a>>>,
    file: Option<Download>,
}

impl<'a> Control<'a> {
    pub(crate) fn until(deadline: Instant, cancelled: &'a dyn Fn() -> bool) -> Self {
        Self {
            deadline: Rc::new(Cell::new(deadline)),
            activity: None,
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
        self.progress = progress.map(|notify| {
            Rc::new(Reporter {
                notify,
                last: Cell::new(None),
            })
        });
        self
    }

    fn download(&self, stage: Stage, offset: usize, total: Option<usize>) -> Self {
        Self {
            file: Some(Download {
                stage,
                offset,
                total,
            }),
            ..self.clone()
        }
    }

    pub(crate) fn with_activity(
        mut self,
        activity: &'a dyn Fn() -> Result<(), &'static str>,
    ) -> Self {
        self.activity = Some(activity);
        self
    }

    pub fn advance(&self) -> Result<(), &'static str> {
        self.check()?;
        self.deadline.set(Instant::now() + ACQUISITION_TIMEOUT);
        self.activity.map_or(Ok(()), |notify| notify())
    }

    pub(crate) fn stage(&self, stage: Stage) -> Result<(), &'static str> {
        self.progress
            .as_ref()
            .map_or(Ok(()), |report| report.send(stage, None, Instant::now()))
    }

    pub(crate) fn check(&self) -> Result<(), &'static str> {
        if (self.cancelled)() {
            Err("package_cancelled")
        } else if Instant::now() >= self.deadline.get() {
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
