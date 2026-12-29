//! Install and update GitHub release archives through the same package owner.

use super::{Control, Stage, https, resolve_public};
use crate::https::{Request, Response};
use ekdys_core::{JsonObject, Repository, encoding::parse_hex, version_parts};
use ekdys_package::{HashedPayload, MAX_EXACT_BYTES, Package, source::Origin};
use serde::Deserialize;
#[cfg(any(unix, windows))]
use std::path::Path;
use std::{net::Ipv4Addr, sync::Arc};

const API: &str = "api.github.com";
const CDN: &str = "release-assets.githubusercontent.com";
const INVALID: &str = "package_release_invalid";
const MISSING: &str = "package_release_asset_missing";
const RELEASE_BYTES: usize = 1024 * 1024;
const CHECKSUM_BYTES: usize = 4096;

pub(super) struct Selection<'a> {
    pub repository: &'a str,
    pub slug: &'a str,
    pub version: &'a str,
}

pub(super) fn split_tag(tag: &str) -> Option<(&str, &str)> {
    let (slug, version) = tag.strip_prefix("plugin-")?.rsplit_once("-v")?;
    if !Repository::valid_release_slug(slug) {
        return None;
    }
    version_parts(version)?;
    Some((slug, version))
}

pub(super) fn parse_release_url(url: &str) -> Result<(&str, &str), &'static str> {
    let (repository, tag) = url
        .split_once("/releases/tag/")
        .ok_or("package_source_invalid")?;
    let repository =
        Repository::github_repository_name(repository).ok_or("package_source_invalid")?;
    split_tag(tag).ok_or("package_source_invalid")?;
    Ok((repository, tag))
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    id: u64,
    name: String,
    state: String,
    size: usize,
    digest: Option<String>,
}

impl Release {
    fn asset(&self, name: &str, max: usize) -> Result<(&Asset, &str), &'static str> {
        let mut matches = self.assets.iter().filter(|asset| asset.name == name);
        let asset = matches.next().ok_or(MISSING)?;
        let sha256 = asset
            .digest
            .as_deref()
            .and_then(|digest| digest.strip_prefix("sha256:"))
            .filter(|digest| parse_hex::<32>(digest).is_some())
            .ok_or(INVALID)?;
        if matches.next().is_some()
            || asset.id == 0
            || asset.state != "uploaded"
            || !(1..=max).contains(&asset.size)
        {
            return Err(INVALID);
        }
        Ok((asset, sha256))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Checksums {
    plugin: String,
    version: String,
    #[serde(deserialize_with = "ekdys_core::deserialize_objects")]
    packages: Vec<Checksum>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Checksum {
    target: String,
    asset: String,
    package_sha256: String,
    archive_sha256: String,
}

struct Github<'a, 'c> {
    repository: &'a str,
    api: Ipv4Addr,
    cdn: Option<Ipv4Addr>,
    tls: Arc<rustls::ClientConfig>,
    control: &'a Control<'c>,
}

impl<'a, 'c> Github<'a, 'c> {
    fn new(repository: &'a str, control: &'a Control<'c>) -> Result<Self, &'static str> {
        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls = crate::https::configuration_with_roots(roots, None).map_err(https::error)?;
        Ok(Self {
            repository,
            api: resolve_public(API, control)?,
            cdn: None,
            tls,
            control,
        })
    }

    fn metadata(&self, suffix: &str) -> Result<Vec<u8>, &'static str> {
        let path = format!("/repos/{}/releases{suffix}", self.repository);
        match crate::https::github(
            Request {
                host: API,
                authority: API,
                address: self.api,
                port: 443,
                path: &path,
                max: RELEASE_BYTES,
                expected: None,
            },
            &self.tls,
            self.control,
            false,
        )
        .map_err(https::error)?
        {
            Response::Body(bytes) => Ok(bytes),
            Response::Redirect(_) => Err("package_http_rejected"),
        }
    }

    fn download(&mut self, asset: &Asset, stage: Stage) -> Result<HashedPayload, &'static str> {
        let control = self.control.download(stage, 0, Some(asset.size));
        self.control.stage(stage)?;
        let path = format!("/repos/{}/releases/assets/{}", self.repository, asset.id);
        let response = https::artifact(
            Request {
                host: API,
                authority: API,
                address: self.api,
                port: 443,
                path: &path,
                max: asset.size,
                expected: None,
            },
            &self.tls,
            &control,
            true,
            Some(asset.size),
        )?;
        match response {
            Response::Body(bytes) => Ok(bytes),
            Response::Redirect(location) => {
                let path =
                    crate::https::github_asset_path(&location).ok_or("package_http_rejected")?;
                let address = match self.cdn {
                    Some(address) => address,
                    None => {
                        let address = resolve_public(CDN, &control)?;
                        self.cdn = Some(address);
                        address
                    }
                };
                https::direct(
                    Request {
                        host: CDN,
                        authority: CDN,
                        address,
                        port: 443,
                        path,
                        max: asset.size,
                        expected: None,
                    },
                    &self.tls,
                    &control,
                    Some(asset.size),
                )
            }
        }
    }
}

fn acquire(
    release: &Release,
    target: &str,
    expected: Option<&str>,
    repository: &str,
    control: &Control<'_>,
    mut download: impl FnMut(&Asset, Stage) -> Result<HashedPayload, &'static str>,
) -> Result<(Origin, Package), &'static str> {
    let (slug, version) = split_tag(&release.tag_name).ok_or(INVALID)?;
    if release.draft || release.prerelease || release.assets.len() > 64 {
        return Err(INVALID);
    }
    let archive_name = format!("{slug}-{target}-v{version}.tar.gz");
    let (record, record_digest) = release.asset("checksums.json", CHECKSUM_BYTES)?;
    let (archive, archive_digest) = release.asset(&archive_name, MAX_EXACT_BYTES)?;
    let raw = download(record, Stage::Manifest)?.verified(record_digest)?;
    let JsonObject(checksums) =
        serde_json::from_reader::<_, JsonObject<Checksums>>(raw.reader()).map_err(|_| INVALID)?;
    let package_digest = package_digest(
        checksums,
        slug,
        version,
        target,
        &archive_name,
        archive_digest,
    )?;
    if expected.is_some_and(|expected| expected != package_digest) {
        return Err("package_reference_mismatch");
    }
    let bytes = download(archive, Stage::Archive)?;
    control.stage(Stage::Verifying)?;
    let (package, _) =
        Package::load_archive_payload(bytes, Some(archive_digest), &|| control.advance())?;
    package.require_sha256(&package_digest)?;
    let manifest = package.manifest();
    let declared = manifest
        .repository
        .as_deref()
        .and_then(Repository::parse)
        .ok_or(INVALID)?;
    if manifest.target != target
        || manifest.version != version
        || declared.github_name() != Some(repository)
        || declared.release.is_some_and(|declared| declared != slug)
    {
        return Err(INVALID);
    }
    Ok((
        Origin::GithubRelease {
            repository: repository.into(),
            tag: release.tag_name.clone(),
            sha256: archive_digest.into(),
        },
        package,
    ))
}
fn package_digest(
    document: Checksums,
    slug: &str,
    version: &str,
    target: &str,
    archive_name: &str,
    archive_digest: &str,
) -> Result<String, &'static str> {
    if document.plugin != slug
        || document.version != version
        || !(1..=2).contains(&document.packages.len())
    {
        return Err(INVALID);
    }
    let mut selected = None;
    let mut targets = [false; 2];
    for item in document.packages {
        let index = match item.target.as_str() {
            "client" => 0,
            "server" => 1,
            _ => return Err(INVALID),
        };
        if std::mem::replace(&mut targets[index], true)
            || parse_hex::<32>(&item.package_sha256).is_none()
            || parse_hex::<32>(&item.archive_sha256).is_none()
        {
            return Err(INVALID);
        }
        if item.target == target {
            if item.asset != archive_name || item.archive_sha256 != archive_digest {
                return Err(INVALID);
            }
            selected = Some(item.package_sha256);
        }
    }
    selected.ok_or(MISSING)
}

#[cfg(any(unix, windows))]
pub(super) fn acquire_exact(
    (repository, tag): (&str, &str),
    target: &str,
    expected: Option<&str>,
    control: &Control<'_>,
) -> Result<(Origin, Package), &'static str> {
    if expected.is_some_and(|digest| parse_hex::<32>(digest).is_none()) {
        return Err("package_reference_invalid");
    }
    let mut github = Github::new(repository, control)?;
    let raw = github.metadata(&format!("/tags/{tag}"))?;
    let release: Release = serde_json::from_slice(&raw).map_err(|_| INVALID)?;
    if release.tag_name != tag {
        return Err(INVALID);
    }
    acquire(
        &release,
        target,
        expected,
        repository,
        control,
        |asset, stage| github.download(asset, stage),
    )
}

#[cfg(any(unix, windows))]
pub(super) fn acquire_client_listing(
    repository: &str,
    expected: Option<&str>,
    control: &Control<'_>,
) -> Result<(Origin, Package), &'static str> {
    let mut github = Github::new(repository, control)?;
    let release =
        latest_client_release(|page| github.metadata(&format!("?per_page=20&page={page}")))?;
    acquire(
        &release,
        "client",
        expected,
        repository,
        control,
        |asset, stage| github.download(asset, stage),
    )
}

#[cfg(any(unix, windows))]
fn latest_client_release(
    mut read_page: impl FnMut(usize) -> Result<Vec<u8>, &'static str>,
) -> Result<Release, &'static str> {
    let mut latest: Option<(String, [u32; 3], Release)> = None;
    for page in 1..=3 {
        let releases: Vec<Release> =
            serde_json::from_slice(&read_page(page)?).map_err(|_| INVALID)?;
        let count = releases.len();
        if count > 20 {
            return Err(INVALID);
        }
        for release in releases {
            let Some((slug, version)) = split_tag(&release.tag_name) else {
                continue;
            };
            let archive = format!("{slug}-client-v{version}.tar.gz");
            if release.draft
                || release.prerelease
                || release.assets.len() > 64
                || release.asset("checksums.json", CHECKSUM_BYTES).is_err()
                || release.asset(&archive, MAX_EXACT_BYTES).is_err()
            {
                continue;
            }
            let version = version_parts(version).ok_or(INVALID)?;
            match &latest {
                Some((previous, _, _)) if previous != slug => {
                    return Err("package_release_selection_required");
                }
                Some((_, selected, _)) if *selected >= version => {}
                _ => latest = Some((slug.to_owned(), version, release)),
            }
        }
        if count < 20 {
            return latest.map(|(_, _, release)| release).ok_or(MISSING);
        }
    }
    Err("package_release_selection_required")
}

#[cfg(any(unix, windows))]
pub fn install_release(
    url: &str,
    target: &str,
    destination: &Path,
    expected: &str,
    control: &Control<'_>,
) -> Result<(), &'static str> {
    if !matches!(target, "client" | "server") {
        return Err("package_arguments_invalid");
    }
    let (origin, package) =
        acquire_exact(parse_release_url(url)?, target, Some(expected), control)?;
    package.publish_new(destination, &origin, expected, &|| control.advance())
}

fn newer_release(
    selection: &Selection<'_>,
    mut read_page: impl FnMut(usize) -> Result<Vec<u8>, &'static str>,
) -> Result<Option<Release>, &'static str> {
    let mut current = version_parts(selection.version).ok_or(INVALID)?;
    let mut selected = None;
    // The bounded list also contains product releases and other plugins.
    for page in 1..=3 {
        let raw = read_page(page)?;
        let releases: Vec<Release> = serde_json::from_slice(&raw).map_err(|_| INVALID)?;
        let count = releases.len();
        if count > 20 {
            return Err(INVALID);
        }
        for release in releases {
            if release.draft || release.prerelease {
                continue;
            }
            let Some((slug, version)) = split_tag(&release.tag_name) else {
                continue;
            };
            let Some(version) = version_parts(version) else {
                continue;
            };
            if slug != selection.slug || version < current {
                continue;
            }
            if version == current {
                if selected.is_some() {
                    return Err(INVALID);
                }
                continue;
            }
            current = version;
            selected = Some(release);
        }
        if count < 20 {
            break;
        }
    }
    Ok(selected)
}

pub(super) fn acquire_update(
    selection: Selection<'_>,
    target: &str,
    control: &Control<'_>,
) -> Result<Option<(String, Origin, Package)>, &'static str> {
    let mut github = Github::new(selection.repository, control)?;
    let Some(release) = newer_release(&selection, |page| {
        github.metadata(&format!("?per_page=20&page={page}"))
    })?
    else {
        return Ok(None);
    };
    let (origin, package) = acquire(
        &release,
        target,
        None,
        selection.repository,
        control,
        |asset, stage| github.download(asset, stage),
    )?;
    Ok(Some((release.tag_name, origin, package)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(unix, windows))]
    #[test]
    fn release_listing_selects_the_latest_client_or_requires_an_exact_tag() {
        use serde_json::json;

        let release = |slug, version, target| {
            let asset = |id, name: String| {
                json!({"id": id, "name": name, "state": "uploaded", "size": 15,
                    "digest": format!("sha256:{}", "a".repeat(64))})
            };
            json!({
                "tag_name": format!("plugin-{slug}-v{version}"),
                "draft": false, "prerelease": false,
                "assets": [asset(1, "checksums.json".into()),
                    asset(2, format!("{slug}-{target}-v{version}.tar.gz"))]
            })
        };
        let mut page = vec![
            release("chat", "1.2.9", "client"),
            release("chat", "1.2.10", "client"),
            release("backup", "1.0.0", "server"),
        ];
        let select = |page: &[serde_json::Value]| {
            latest_client_release(|number| {
                assert_eq!(number, 1);
                Ok(serde_json::to_vec(page).unwrap())
            })
            .map(|release| release.tag_name)
        };
        assert_eq!(select(&page).as_deref(), Ok("plugin-chat-v1.2.10"));
        page.push(release("backup", "1.0.0", "client"));
        assert_eq!(select(&page), Err("package_release_selection_required"));
    }

    #[test]
    fn update_checks_select_the_highest_newer_stable_tag_for_the_plugin() {
        use serde_json::json;

        let release = |tag, draft, prerelease| json!({"tag_name": tag, "draft": draft, "prerelease": prerelease, "assets": []});
        let selection = Selection {
            repository: "example/plugins",
            slug: "chat",
            version: "1.0.9",
        };
        let mut page = vec![
            release("plugin-chat-v1.0.8", false, false),
            release("plugin-chat-v1.0.9", false, false),
            release("plugin-chat-v2.0.0", true, false),
            release("plugin-chat-v2.1.0", false, true),
            release("plugin-chat-different-v3.0.0", false, false),
            release("v3.0.0", false, false),
        ];
        let select = |page: &[serde_json::Value]| {
            newer_release(&selection, |number| {
                assert_eq!(number, 1);
                Ok(serde_json::to_vec(page).unwrap())
            })
            .unwrap()
            .map(|release| release.tag_name)
        };
        assert_eq!(select(&page), None);
        page.extend([
            release("plugin-chat-v1.0.11", false, false),
            release("plugin-chat-v1.0.10", false, false),
        ]);
        assert_eq!(select(&page).as_deref(), Some("plugin-chat-v1.0.11"));
    }

    #[test]
    fn release_admission_rejects_invalid_assets_and_mismatched_content() {
        use serde_json::{Value, json};

        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/package-archives.json"
        ))
        .unwrap();
        let archive_digest = fixture["archiveSha256"].as_str().unwrap();
        let archive = data_encoding::HEXLOWER
            .decode(fixture["archiveHex"].as_str().unwrap().as_bytes())
            .unwrap();
        let control = Control::new(&|| false);
        let receive = |mut input: &[u8]| {
            use std::io::Read;
            HashedPayload::receive(input.len(), |chunk| {
                input.read_exact(chunk).map_err(|_| INVALID)
            })
        };
        let (package, _) = Package::load_archive_payload(
            receive(&archive).unwrap(),
            Some(archive_digest),
            &|| control.advance(),
        )
        .unwrap();
        let version = &package.manifest().version;
        let target = &package.manifest().target;
        let archive_name = format!("chat-{target}-v{version}.tar.gz");
        let raw = serde_json::to_vec(&json!({"plugin":"chat","version":version,"packages":[{
            "target":target, "asset":archive_name,
            "archiveSha256":archive_digest,
            "packageSha256":ekdys_core::encoding::encode_hex(package.sha256()),
        }]}))
        .unwrap();
        let mut release = Release {
            tag_name: format!("plugin-chat-v{version}"),
            draft: false,
            prerelease: false,
            assets: vec![
                Asset {
                    id: 1,
                    name: "checksums.json".into(),
                    state: "uploaded".into(),
                    size: raw.len(),
                    digest: Some(format!(
                        "sha256:{}",
                        ekdys_core::encoding::encode_hex(
                            ring::digest::digest(&ring::digest::SHA256, &raw).as_ref()
                        )
                    )),
                },
                Asset {
                    id: 2,
                    name: archive_name.clone(),
                    state: "uploaded".into(),
                    size: archive.len(),
                    digest: Some(format!("sha256:{archive_digest}")),
                },
            ],
        };
        let check = |release: &Release, expected: Option<&str>, max_downloads| {
            let mut downloads = 0;
            let result = acquire(
                release,
                target,
                expected,
                "example/plugins",
                &control,
                |asset, _| {
                    downloads += 1;
                    assert!(downloads <= max_downloads);
                    receive(match asset.id {
                        1 => &raw,
                        2 => &archive,
                        _ => panic!("unexpected release asset"),
                    })
                },
            )
            .err();
            assert_eq!(downloads, max_downloads);
            result
        };
        assert_eq!(
            check(&release, Some(&"3".repeat(64)), 1),
            Some("package_reference_mismatch")
        );
        assert_eq!(check(&release, None, 2), Some(INVALID)); // Archive lacks the declared repository.
        release.draft = true;
        assert_eq!(check(&release, None, 0), Some(INVALID));
        release.draft = false;
        release.prerelease = true;
        assert_eq!(check(&release, None, 0), Some(INVALID));
        release.prerelease = false;
        release.assets.push(Asset {
            id: 3,
            name: archive_name,
            state: "uploaded".into(),
            size: archive.len(),
            digest: Some(format!("sha256:{archive_digest}")),
        });
        assert_eq!(check(&release, None, 0), Some(INVALID));
    }

    #[test]
    fn selects_only_a_named_plugin_release_and_checks_both_digests() {
        assert_eq!(
            parse_release_url("https://github.com/example/plugins/releases/tag/plugin-chat-v0.1.1"),
            Ok(("example/plugins", "plugin-chat-v0.1.1"))
        );
        for url in [
            "https://github.com/example/plugins/releases/tag/v0.1.1",
            "https://github.com/example/plugins/releases/tag/plugin-chat-v0.1.1?x=1",
            "https://github.com/example/plugins/releases/tag/plugin-chat-v0.1.1/extra",
        ] {
            assert!(parse_release_url(url).is_err(), "{url}");
        }
        let archive = "1".repeat(64);
        let package = "2".repeat(64);
        let raw = serde_json::json!({"plugin":"chat","version":"0.1.1","packages":[{
            "target":"client","asset":"chat-client-v0.1.1.tar.gz",
            "archiveSha256":archive,"packageSha256":package,
        }]});
        let selected = |value, digest: &str| {
            package_digest(
                serde_json::from_value(value).unwrap(),
                "chat",
                "0.1.1",
                "client",
                "chat-client-v0.1.1.tar.gz",
                digest,
            )
        };
        assert_eq!(selected(raw.clone(), &archive), Ok(package));
        assert_eq!(selected(raw, &"3".repeat(64)), Err(INVALID));
    }
}
