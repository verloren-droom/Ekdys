//! GitHub is a locator, never a native release authority.
use super::*;
use ekdys_peer::tcp::{first_public_ipv4, is_public_ipv4};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::net::ToSocketAddrs;

pub(super) struct Github {
    repository: String,
    api: Option<Ipv4Addr>,
    assets: Option<Ipv4Addr>,
    roots: PathBuf,
    crls: PathBuf,
}
impl Github {
    pub(super) fn parse(args: &[OsString]) -> Result<Self, &'static str> {
        let (repository, api, assets, roots, crls) = match args {
            [roots, crls] => (crate::GITHUB_REPOSITORY, None, None, roots, crls),
            [repository, roots, crls] => (text(repository)?, None, None, roots, crls),
            [repository, api, assets, roots, crls] => {
                (text(repository)?, Some(api), Some(assets), roots, crls)
            }
            _ => return Err("update_arguments_invalid"),
        };
        let repository = repository
            .strip_prefix("https://github.com/")
            .ok_or("update_repository_invalid")?;
        let repository = repository.strip_suffix(".git").unwrap_or(repository);
        let parts: Vec<_> = repository.split('/').collect();
        if parts.len() != 2
            || !parts.iter().all(|s| {
                !s.is_empty()
                    && s.len() <= 100
                    && !s.starts_with('.')
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            })
        {
            return Err("update_repository_invalid");
        }
        let address = |s: &OsString| -> Result<Ipv4Addr, &'static str> {
            let a: Ipv4Addr = text(s)?.parse().map_err(|_| "update_arguments_invalid")?;
            if !is_public_ipv4(a) {
                Err("update_arguments_invalid")
            } else {
                Ok(a)
            }
        };
        Ok(Self {
            repository: repository.into(),
            api: api.map(address).transpose()?,
            assets: assets.map(address).transpose()?,
            roots: roots.into(),
            crls: crls.into(),
        })
    }
    pub(super) fn reader<'a>(
        &'a self,
        deadline: &'a Deadline<'_>,
    ) -> Result<SourceReader<'a>, &'static str> {
        let roots = ekdys_private::files::read(&self.roots, 65536, false)
            .map_err(|_| "update_roots_invalid")?;
        let crls = ekdys_private::files::read(&self.crls, 32768, false)
            .map_err(|_| "update_revocation_invalid")?;
        let config = https::configuration(&roots, Some(&crls))?;
        let resolve = |host: &str, selected: Option<Ipv4Addr>| -> Result<Ipv4Addr, &'static str> {
            deadline.check()?;
            let address = if let Some(address) = selected {
                address
            } else {
                let addresses = (host, 443)
                    .to_socket_addrs()
                    .map_err(|_| "update_dns_failed")?;
                first_public_ipv4(addresses).ok_or("update_dns_failed")?
            };
            deadline.check()?;
            Ok(address)
        };
        let api = resolve("api.github.com", self.api)?;
        let assets_address = resolve("release-assets.githubusercontent.com", self.assets)?;
        let get = |host: &str, address, path: &str, max, asset| {
            https::github(
                https::Request {
                    host,
                    authority: host,
                    address,
                    port: 443,
                    path,
                    max,
                    expected: None,
                },
                &config,
                deadline,
                asset,
            )
        };
        let metadata = get(
            "api.github.com",
            api,
            &format!("/repos/{}/releases?per_page=20", self.repository),
            262144,
            false,
        )?;
        let https::Response::Body(metadata) = metadata else {
            return Err("update_repository_invalid");
        };
        let (version, assets) = parse_assets(&metadata)?;
        Ok((
            Box::new(move |name, max| {
                deadline.check()?;
                let asset_name = asset_name(name)?;
                let id = assets
                    .get(&asset_name)
                    .ok_or("update_release_asset_missing")?;
                let response = https::github(
                    https::Request {
                        host: "api.github.com",
                        authority: "api.github.com",
                        address: api,
                        port: 443,
                        path: &format!("/repos/{}/releases/assets/{id}", self.repository),
                        max,
                        expected: None,
                    },
                    &config,
                    deadline,
                    true,
                )?;
                match response {
                    https::Response::Body(bytes) => Ok(bytes),
                    https::Response::Redirect(location) => {
                        let path = redirect_path(&location)?;
                        // Exactly one provider-specific redirect. No credentials or arbitrary host.
                        https::get(
                            https::Request {
                                host: "release-assets.githubusercontent.com",
                                authority: "release-assets.githubusercontent.com",
                                address: assets_address,
                                port: 443,
                                path,
                                max,
                                expected: None,
                            },
                            &config,
                            deadline,
                        )
                    }
                }
            }),
            Some(version),
        ))
    }
}
fn asset_name(name: &str) -> Result<String, &'static str> {
    Ok(match name {
        "release.json" => format!("release-{}-{}.json", crate::TARGET, crate::FLAVOR),
        "release.sig" => format!("release-{}-{}.sig", crate::TARGET, crate::FLAVOR),
        name if crate::NAMES.contains(&name) => {
            format!("{name}-{}-{}", crate::TARGET, crate::FLAVOR)
        }
        _ => return Err("update_release_asset_missing"),
    })
}
fn redirect_path(location: &str) -> Result<&str, &'static str> {
    let path = location
        .strip_prefix("https://release-assets.githubusercontent.com/")
        .ok_or("update_redirect_rejected")?;
    if path.is_empty()
        || path.len() > 4000
        || path.contains('#')
        || path.contains('\\')
        || path
            .bytes()
            .any(|b| !b.is_ascii() || b.is_ascii_control() || b == b' ')
    {
        return Err("update_redirect_rejected");
    }
    Ok(&location["https://release-assets.githubusercontent.com".len()..])
}
#[derive(Deserialize)]
struct ApiRelease {
    draft: bool,
    prerelease: bool,
    tag_name: String,
    assets: Vec<ApiAsset>,
}
#[derive(Deserialize)]
struct ApiAsset {
    id: u64,
    name: String,
    state: String,
}
type AssetSelection = ([u32; 3], BTreeMap<String, u64>);
fn parse_assets(raw: &[u8]) -> Result<AssetSelection, &'static str> {
    if raw.len() > 262144 {
        return Err("update_repository_invalid");
    }
    let releases: Vec<ApiRelease> =
        serde_json::from_slice(raw).map_err(|_| "update_repository_invalid")?;
    if releases.len() > 20 {
        return Err("update_repository_invalid");
    }
    let manifest_name = asset_name("release.json")?;
    let mut latest = None;
    for release in releases {
        if release.draft || release.prerelease {
            continue;
        }
        let Some(version) = release
            .tag_name
            .strip_prefix("server-v")
            .and_then(ekdys_core::version_parts)
        else {
            continue;
        };
        if release.assets.len() > 64 {
            return Err("update_repository_invalid");
        }
        if !release.assets.iter().any(|a| a.name == manifest_name) {
            continue;
        }
        if latest
            .as_ref()
            .is_some_and(|(current, _)| *current > version)
        {
            continue;
        }
        if latest
            .as_ref()
            .is_some_and(|(current, _)| *current == version)
        {
            return Err("update_repository_invalid");
        }
        latest = Some((version, release.assets));
    }
    let (version, assets) = latest.ok_or("update_release_asset_missing")?;
    let mut selected = BTreeMap::new();
    for name in ["release.json", "release.sig"]
        .into_iter()
        .chain(crate::NAMES)
    {
        let expected = asset_name(name)?;
        let mut matching = assets.iter().filter(|v| v.name == expected);
        let asset = matching.next().ok_or("update_release_asset_missing")?;
        if matching.next().is_some() || asset.state != "uploaded" || asset.id == 0 {
            return Err("update_repository_invalid");
        }
        selected.insert(expected, asset.id);
    }
    Ok((version, selected))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn github_rejects_nonpublic_api_and_asset_addresses_before_connecting() {
        let public = "1.1.1.1";
        for restricted in ["127.0.0.1", "192.168.1.1", "169.254.1.2", "192.88.99.1"] {
            for (api, assets) in [(restricted, public), (public, restricted)] {
                let args = [
                    "https://github.com/owner/repo",
                    api,
                    assets,
                    "roots",
                    "crls",
                ]
                .map(OsString::from);
                assert!(matches!(
                    Github::parse(&args),
                    Err("update_arguments_invalid")
                ));
            }
        }
    }

    #[test]
    fn repository_assets_and_redirects_cannot_select_arbitrary_hosts_or_paths() {
        let official = Github::parse(&["roots", "crls"].map(OsString::from)).unwrap();
        assert_eq!(official.repository, "verloren-droom/Ekdys");
        assert!(official.api.is_none() && official.assets.is_none());
        let args = |url: &str| [url, "1.1.1.1", "8.8.8.8", "roots", "crls"].map(OsString::from);
        for url in [
            "https://github.com/owner/repo",
            "https://github.com/owner/repo.git",
        ] {
            assert!(Github::parse(&args(url)).is_ok());
        }
        for url in [
            "http://github.com/owner/repo",
            "https://github.com/owner/repo/tree/main",
            "https://github.com/u:p@evil/repo",
            "https://evil/owner/repo",
            "https://github.com/../repo",
        ] {
            assert!(Github::parse(&args(url)).is_err());
        }
        assert_eq!(
            redirect_path("https://release-assets.githubusercontent.com/a?token=public"),
            Ok("/a?token=public")
        );
        for location in [
            "https://release-assets.githubusercontent.com.evil/a",
            "https://evil/a",
            "http://release-assets.githubusercontent.com/a",
            "https://release-assets.githubusercontent.com:443/a",
            "https://release-assets.githubusercontent.com/a\r\nX: yes",
        ] {
            assert!(redirect_path(location).is_err());
        }
        let assets: [serde_json::Value; 6] = [
            "release.json",
            "release.sig",
            "ekdys-cli",
            "ekdys-server",
            "ekdys-worker",
            "ekdys-key-provider",
        ]
        .map(|n| serde_json::json!({"id":1,"name":asset_name(n).unwrap(),"state":"uploaded"}));
        let mut value = serde_json::json!([{"tag_name":"server-v0.1.1","draft":false,"prerelease":false,"assets":assets}]);
        let (version, selected) = parse_assets(value.to_string().as_bytes()).unwrap();
        assert_eq!(version, [0, 1, 1]);
        assert_eq!(selected.len(), 6);
        let mut latest = value[0].clone();
        latest["tag_name"] = "server-v0.10.0".into();
        for asset in latest["assets"].as_array_mut().unwrap() {
            asset["id"] = 2.into();
        }
        let mut unordered = value.clone();
        unordered.as_array_mut().unwrap().push(latest);
        let mut old_location = value[0].clone();
        old_location["tag_name"] = "v99.0.0".into();
        assert!(parse_assets(serde_json::json!([old_location]).to_string().as_bytes()).is_err());
        unordered.as_array_mut().unwrap().push(old_location);
        assert!(
            parse_assets(unordered.to_string().as_bytes())
                .unwrap()
                .1
                .values()
                .all(|id| *id == 2)
        );
        let duplicate = value[0]["assets"][0].clone();
        value[0]["assets"].as_array_mut().unwrap().push(duplicate);
        assert!(parse_assets(value.to_string().as_bytes()).is_err());
    }
}
