//! Trusted package acquisition; no hooks, execution, account state or grants.

mod https;
#[cfg(any(unix, windows))]
mod install;
mod updates;
#[cfg(any(unix, windows))]
pub use install::{
    ArchiveDigests, install_archive, install_github, install_github_archive, install_local,
    install_signed_archive,
};
pub use updates::check_directory_update;
#[cfg(any(unix, windows))]
pub(crate) use updates::validate_candidate;
#[cfg(any(unix, windows))]
pub(crate) use updates::{check_server_update, check_update};

use ekdys_core::encoding::parse_hex;
use ekdys_core::{GithubSource, MAX_MANIFEST_BYTES, PLUGIN_RESOURCES_FILE};
#[cfg(any(unix, windows))]
use ekdys_package::source::Origin;
use ekdys_package::{MAX_SOURCE_BYTES, Package, source::Github};
use ekdys_peer::tcp::first_public_ipv4;
use std::{
    net::{Ipv4Addr, ToSocketAddrs},
    sync::Arc,
    time::{Duration, Instant},
};

pub const ACQUISITION_TIMEOUT: Duration = crate::PACKAGE_OPERATION_TIMEOUT;

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stage {
    Manifest,
    Script,
    Resources,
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
/// Acquire an immutable package from the fixed GitHub hosts. The GUI
/// supervises the CLI request, including time spent in the OS resolver.
pub(crate) fn acquire_github_for_client(
    url: &str,
    expected: Option<&str>,
    control: &Control<'_>,
) -> Result<(Origin, Package), &'static str> {
    if expected.is_some_and(|expected| parse_hex::<32>(expected).is_none()) {
        return Err("package_reference_invalid");
    }
    let location = GithubSource::from_url(url).ok_or("package_source_invalid")?;
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = crate::https::configuration_with_roots(roots, None).map_err(https::error)?;
    let source = if location.pinned_commit().is_none() {
        github_head(&location, |path| github_api(path, &config, control))?
    } else {
        Github::parse_tree(url)?
    };
    let address = resolve_public(source.host(), control)?;
    let package = acquire_github_files(&source, address, &config, expected, control)?;
    let origin = if location.pinned_commit().is_none() {
        Origin::GithubTracked(source)
    } else {
        Origin::Github(source)
    };
    Ok((origin, package))
}

fn acquire_tracked_update(
    channel: &GithubSource,
    installed: Option<&Github>,
    control: &Control<'_>,
) -> Result<Option<(Github, Package)>, &'static str> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = crate::https::configuration_with_roots(roots, None).map_err(https::error)?;
    let next = github_head(channel, |path| github_api(path, &config, control))?;
    if let Some(installed) = installed {
        if next == *installed {
            return Ok(None);
        }
        require_forward(
            &channel.repository_url(),
            installed,
            &next,
            &config,
            control,
        )?;
    }
    let address = resolve_public(next.host(), control)?;
    let package = acquire_github_files(&next, address, &config, None, control)?;
    Ok(Some((next, package)))
}

fn require_forward(
    url: &str,
    installed: &Github,
    next: &Github,
    config: &Arc<rustls::ClientConfig>,
    control: &Control<'_>,
) -> Result<(), &'static str> {
    let name = Github::repository_root(url)?;
    let response = github_api(
        &format!(
            "/repos/{name}/compare/{}...{}?per_page=1",
            installed.commit(),
            next.commit()
        ),
        config,
        control,
    )?;
    #[derive(serde::Deserialize)]
    struct Comparison {
        status: String,
    }
    let comparison: Comparison =
        serde_json::from_slice(&response).map_err(|_| "package_http_invalid")?;
    if comparison.status != "ahead" {
        return Err("plugin_update_not_forward");
    }
    Ok(())
}

fn github_head(
    channel: &GithubSource,
    fetch: impl FnOnce(&str) -> Result<Vec<u8>, &'static str>,
) -> Result<Github, &'static str> {
    #[derive(serde::Deserialize)]
    struct Commit {
        sha: String,
    }
    #[derive(serde::Deserialize)]
    struct Branch {
        name: String,
        commit: Commit,
    }

    let repository = &channel.github;
    let commit = if let Some(name) = channel.branch.as_deref() {
        let encoded = name.replace('/', "%2F");
        let response = fetch(&format!("/repos/{repository}/branches/{encoded}"))?;
        let branch: Branch =
            serde_json::from_slice(&response).map_err(|_| "package_http_invalid")?;
        if branch.name != name {
            return Err("package_http_invalid");
        }
        branch.commit
    } else {
        let response = fetch(&format!("/repos/{repository}/commits?per_page=1"))?;
        let [commit]: [Commit; 1] =
            serde_json::from_slice(&response).map_err(|_| "package_http_invalid")?;
        commit
    };
    Github::parse(&channel.repository_url(), &commit.sha, channel.directory())
}

fn github_api(
    path: &str,
    config: &Arc<rustls::ClientConfig>,
    control: &Control<'_>,
) -> Result<Vec<u8>, &'static str> {
    let host = "api.github.com";
    let crate::https::Response::Body(response) = crate::https::github(
        crate::https::Request {
            host,
            authority: host,
            address: resolve_public(host, control)?,
            port: 443,
            path,
            max: 131_072,
            expected: None,
        },
        config,
        control,
        false,
    )
    .map_err(https::error)?
    else {
        return Err("package_http_rejected");
    };
    Ok(response)
}

fn resolve_public(host: &str, control: &Control<'_>) -> Result<Ipv4Addr, &'static str> {
    control.check()?;
    let addresses = (host, 443)
        .to_socket_addrs()
        .map_err(|_| "package_connect_failed")?;
    let address = first_public_ipv4(addresses).ok_or("package_connect_failed")?;
    control.check()?;
    Ok(address)
}

fn acquire_github_files(
    source: &Github,
    address: Ipv4Addr,
    config: &Arc<rustls::ClientConfig>,
    expected: Option<&str>,
    control: &Control<'_>,
) -> Result<Package, &'static str> {
    acquire(source, expected, control, |path, max| {
        let file = match path.rsplit('/').next() {
            Some(file) if ekdys_core::PluginEntry::from_filename(file).is_some() => Stage::Script,
            Some(PLUGIN_RESOURCES_FILE) => Stage::Resources,
            _ => Stage::Manifest,
        };
        control.stage(file)?;
        let download = Control {
            file: Some(file),
            ..*control
        };
        https::get(source.host(), address, 443, config, path, max, &download)
    })
}

fn acquire(
    source: &Github,
    expected: Option<&str>,
    control: &Control<'_>,
    get: impl FnMut(&str, usize) -> Result<Vec<u8>, &'static str>,
) -> Result<Package, &'static str> {
    // Validate the independent expectation before any connection or body read.
    if expected.is_some_and(|expected| parse_hex::<32>(expected).is_none()) {
        return Err("package_reference_invalid");
    }
    control.check()?;
    let get = std::cell::RefCell::new(get);
    let text = |file, max| {
        String::from_utf8(get.borrow_mut()(&source.path(file)?, max)?)
            .map_err(|_| "package_encoding")
    };
    let manifest = text(ekdys_package::PLUGIN_MANIFEST_FILE, MAX_MANIFEST_BYTES)?;
    // Reject a bad manifest before fetching executable bytes.
    let package = Package::read_with_resources(
        manifest,
        |manifest| {
            control.check()?;
            text(manifest.entry.filename(), MAX_SOURCE_BYTES)
        },
        |size| {
            control.check()?;
            get.borrow_mut()(&source.path(PLUGIN_RESOURCES_FILE)?, size)
        },
    )?;
    if let Some(expected) = expected {
        package.require_sha256(expected)?;
    }
    control.check()?;
    Ok(package)
}

#[cfg(all(test, unix))]
mod tests;
