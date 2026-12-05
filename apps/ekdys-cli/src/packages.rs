//! Trusted package acquisition; no hooks, execution, account state or grants.

mod https;
mod updates;
pub use updates::check_directory_update;
pub(crate) use updates::{check_server_update, check_update, validate_candidate};

use ekdys_core::encoding::parse_hex;
use ekdys_core::{GithubSource, MAX_MANIFEST_BYTES, PLUGIN_RESOURCES_FILE};
use ekdys_package::{
    MAX_ARCHIVE_BYTES, MAX_SOURCE_BYTES, Package,
    source::{Github, Origin},
};
use ekdys_peer::tcp::{first_public_ipv4, is_public_ipv4};
use std::{
    net::{Ipv4Addr, ToSocketAddrs},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

pub const ACQUISITION_TIMEOUT: Duration = Duration::from_secs(15);

/// Independent compressed-artifact and admitted-package expectations. Neither
/// is learned from a response or from the archive being checked.
pub struct ArchiveDigests<'a> {
    pub archive: &'a str,
    pub package: &'a str,
}

impl ArchiveDigests<'_> {
    fn validate(&self) -> Result<(), &'static str> {
        if parse_hex::<32>(self.package).is_none() {
            return Err("package_reference_invalid");
        }
        if parse_hex::<32>(self.archive).is_none() {
            return Err("package_archive_reference_invalid");
        }
        Ok(())
    }
}

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stage {
    Manifest,
    Script,
    Resources,
    Verifying,
    Installing,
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

/// Copy only an admitted local snapshot into a new destination. Neither source
/// directories nor a failed candidate are adopted as a deployment selection.
pub fn install_local(
    source: &Path,
    destination: &Path,
    expected: &str,
    control: &Control<'_>,
) -> Result<(), &'static str> {
    control.check()?;
    let package = Package::read(source)?;
    package.publish_new(destination, &Origin::Local, expected, &|| control.check())
}

/// Authenticate and decode one bounded public tar.gz, then reuse exact package
/// admission and create-only publication. Archive metadata is never extracted.
pub fn install_archive(
    source: &Path,
    destination: &Path,
    archive_sha256: &str,
    package_sha256: &str,
    control: &Control<'_>,
) -> Result<(), &'static str> {
    ArchiveDigests {
        archive: archive_sha256,
        package: package_sha256,
    }
    .validate()?;
    let package = Package::load_archive(source, archive_sha256, &|| control.check())?;
    package.publish_new(
        destination,
        &Origin::Archive {
            sha256: archive_sha256.into(),
        },
        package_sha256,
        &|| control.check(),
    )
}

/// Authenticate a bounded signed release against an independent current
/// selection, then reuse the original archive admission and publication owner.
pub fn install_signed_archive(
    source: &Path,
    destination: &Path,
    metadata: &Path,
    signature: &str,
    selected: &ekdys_package::release::ReleaseSelection,
    control: &Control<'_>,
) -> Result<(), &'static str> {
    let release = read_release(metadata, signature, selected, control)?;
    let current = || {
        control.check()?;
        release.require_current()
    };
    let package = release.load_archive(source, &current)?;
    package.publish_new(
        destination,
        &release.origin(),
        release.package_sha256(),
        &current,
    )?;
    current().map_err(|_| "package_publication_unknown")
}

/// Recheck installed bytes against a freshly supplied independent selection;
/// the public source receipt never serves as trust or authorization.
pub fn verify_signed(
    directory: &Path,
    metadata: &Path,
    signature: &str,
    selected: &ekdys_package::release::ReleaseSelection,
    control: &Control<'_>,
) -> Result<(), &'static str> {
    let release = read_release(metadata, signature, selected, control)?;
    let package = Package::read(directory)?;
    release.verify_package(&package)?;
    control.check()
}

fn read_release(
    metadata: &Path,
    signature: &str,
    selected: &ekdys_package::release::ReleaseSelection,
    control: &Control<'_>,
) -> Result<ekdys_package::release::SelectedRelease, &'static str> {
    use ekdys_package::release::MAX_RELEASE_BYTES;
    if parse_hex::<64>(signature).is_none() {
        return Err("package_release_signature_invalid");
    }
    control.check()?;
    let bytes = ekdys_private::files::read(metadata, MAX_RELEASE_BYTES, false)
        .map_err(|_| "package_release_invalid")?;
    let raw = std::str::from_utf8(&bytes).map_err(|_| "package_release_invalid")?;
    let release = selected.verify(raw, signature)?;
    control.check()?;
    Ok(release)
}

/// Fetch fixed built files from a public immutable GitHub coordinate.
/// The address and PEM roots come from the trusted operator, not a redirect or
/// response. Certificate chain, name and TLS 1.3 remain mandatory. No DNS task,
/// proxy, archive, hook, dynamic trust enrollment or automatic activation exists.
pub fn install_github(
    source: &Github,
    address: Ipv4Addr,
    roots: &Path,
    destination: &Path,
    expected: &str,
    control: &Control<'_>,
) -> Result<(), &'static str> {
    if !is_public_ipv4(address) {
        return Err("package_address_rejected");
    }
    control.check()?;
    let roots =
        ekdys_private::files::read(roots, 65536, false).map_err(|_| "package_roots_invalid")?;
    let package = acquire_github(source, address, &roots, expected, control)?;
    package.publish_new(
        destination,
        &Origin::Github(source.clone()),
        expected,
        &|| control.check(),
    )
}

pub(crate) fn acquire_github(
    source: &Github,
    address: Ipv4Addr,
    roots: &[u8],
    expected: &str,
    control: &Control<'_>,
) -> Result<Package, &'static str> {
    if !is_public_ipv4(address) {
        return Err("package_address_rejected");
    }
    control.check()?;
    let config = crate::https::configuration(roots, None).map_err(https::error)?;
    acquire_github_files(source, address, &config, Some(expected), control)
}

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

/// Download one public built tar.gz at a fixed GitHub commit, then authenticate,
/// decode and publish it without creating a temporary archive or unpack tree.
/// The same absolute budget covers TLS, download, decoding and publication.
pub fn install_github_archive(
    source: &Github,
    address: Ipv4Addr,
    roots: &Path,
    destination: &Path,
    expected: ArchiveDigests<'_>,
    control: &Control<'_>,
) -> Result<(), &'static str> {
    if !is_public_ipv4(address) {
        return Err("package_address_rejected");
    }
    acquire_archive(source, destination, expected, control, |path, max| {
        let config = https::configuration(roots)?;
        https::get(source.host(), address, 443, &config, path, max, control)
    })
}

fn acquire_archive(
    source: &Github,
    destination: &Path,
    expected: ArchiveDigests<'_>,
    control: &Control<'_>,
    get: impl FnOnce(&str, usize) -> Result<Vec<u8>, &'static str>,
) -> Result<(), &'static str> {
    expected.validate()?;
    control.check()?;
    let bytes = get(&source.archive_path(), MAX_ARCHIVE_BYTES)?;
    control.check()?;
    let (package, _) =
        Package::load_archive_bytes(bytes, Some(expected.archive), &|| control.check())?;
    package.publish_new(
        destination,
        &Origin::GithubArchive {
            source: source.clone(),
            sha256: expected.archive.into(),
        },
        expected.package,
        &|| control.check(),
    )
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

#[cfg(test)]
mod tests;
