//! Public network sources for the graphical package installer.

use super::{Control, Stage, https, releases, resolve_public};
use ekdys_core::{
    MAX_MANIFEST_BYTES, Repository,
    encoding::{encode_hex, parse_hex},
};
use ekdys_package::{
    MAX_EXACT_BYTES, MAX_SOURCE_BYTES, PLUGIN_MANIFEST_FILE, Package, source::Origin,
};
use std::cell::Cell;

const INVALID: &str = "package_source_invalid";

#[derive(Debug, PartialEq, Eq)]
enum Source<'a> {
    Release {
        repository: &'a str,
        tag: &'a str,
    },
    Releases(&'a str),
    File {
        host: &'a str,
        path: &'a str,
        archive: bool,
    },
}

impl<'a> Source<'a> {
    fn parse(url: &'a str) -> Result<Self, &'static str> {
        let (host, path) = url
            .strip_prefix("https://")
            .and_then(|rest| rest.split_once('/'))
            .ok_or(INVALID)?;
        if url.len() > 1024
            || !host.contains('.')
            || host.len() > 253
            || !host.split('.').all(|label| {
                (1..=63).contains(&label.len())
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            })
            || host.parse::<std::net::Ipv4Addr>().is_ok()
            || !path
                .bytes()
                .all(|byte| (b'!'..=b'~').contains(&byte) && byte != b'\\')
        {
            return Err(INVALID);
        }
        let location = url.split(['?', '#']).next().ok_or(INVALID)?;
        if host == "github.com" {
            let location = location.trim_end_matches('/');
            if location.contains("/releases/tag/") {
                let (repository, tag) = releases::parse_release_url(location)?;
                return Ok(Self::Release { repository, tag });
            }
            if let Some(repository) = location
                .strip_suffix("/releases/latest")
                .or_else(|| location.strip_suffix("/releases"))
            {
                return Repository::github_repository_name(repository)
                    .map(Self::Releases)
                    .ok_or(INVALID);
            }
        }
        if url.contains('#') {
            return Err(INVALID);
        }
        let filename = location.rsplit('/').next().ok_or(INVALID)?;
        let archive = filename.to_ascii_lowercase().ends_with(".tar.gz")
            || filename.to_ascii_lowercase().ends_with(".tgz");
        if !archive && filename != PLUGIN_MANIFEST_FILE {
            return Err(INVALID);
        }
        Ok(Self::File {
            host,
            path: &url["https://".len() + host.len()..],
            archive,
        })
    }
}

pub(crate) fn acquire_client(
    url: &str,
    expected: Option<&str>,
    control: &Control<'_>,
) -> Result<(Origin, Package), &'static str> {
    let source = Source::parse(url)?;
    if expected.is_some_and(|digest| parse_hex::<32>(digest).is_none()) {
        return Err("package_reference_invalid");
    }
    let (host, path, archive) = match source {
        Source::Release { repository, tag } => {
            return releases::acquire_exact((repository, tag), "client", expected, control);
        }
        Source::Releases(repository) => {
            return releases::acquire_client_listing(repository, expected, control);
        }
        Source::File {
            host,
            path,
            archive,
        } => (host, path, archive),
    };
    let public_path = path.split('?').next().ok_or(INVALID)?;
    let address = resolve_public(host, control)?;
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls = crate::https::configuration_with_roots(roots, None).map_err(https::error)?;
    let request = |path, max| crate::https::Request {
        host,
        authority: host,
        address,
        port: 443,
        path,
        max,
        expected: None,
    };
    let fetch = |path: &str, max, file| {
        crate::https::get(
            crate::https::Request {
                path,
                ..request("/", max)
            },
            &tls,
            &control.download(file, 0, None),
        )
        .map_err(https::error)
    };

    let (package, archive_sha256) = if archive {
        control.stage(Stage::Archive)?;
        let bytes = https::direct(
            request(path, MAX_EXACT_BYTES),
            &tls,
            &control.download(Stage::Archive, 0, None),
            None,
        )?;
        control.stage(Stage::Verifying)?;
        let (package, digest) =
            Package::load_archive_payload(bytes, expected, &|| control.advance())?;
        (package, Some(encode_hex(&digest)))
    } else {
        control.stage(Stage::Manifest)?;
        let manifest = utf8(fetch(path, MAX_MANIFEST_BYTES, Stage::Manifest)?)?;
        let (directory, _) = public_path.rsplit_once('/').ok_or(INVALID)?;
        // HTTPS renews the deadline during transfer. Only the subsequent
        // resource index construction needs local progress notifications.
        let building_index = Cell::new(false);
        let package = Package::read_with_resources(
            manifest,
            |manifest| {
                if manifest.target != "client" {
                    return Err("package_target_invalid");
                }
                control.stage(Stage::Source)?;
                utf8(fetch(
                    &format!("{directory}/{}", manifest.main.filename()),
                    MAX_SOURCE_BYTES,
                    Stage::Source,
                )?)
            },
            |resources| {
                control.stage(Stage::Resources)?;
                let total = resources.layout().total();
                for part in resources.layout().packs() {
                    let path = format!("{directory}/{}", part.name);
                    let selected = control.download(Stage::Resources, part.offset, Some(total));
                    crate::https::download(
                        crate::https::Request {
                            path: &path,
                            ..request("/", part.bytes)
                        },
                        &tls,
                        &selected,
                        false,
                        |body| {
                            if body.length() != Some(part.bytes) {
                                return Err("package_resources_invalid");
                            }
                            resources
                                .receive(&part.name, part.bytes, |chunk| body.read_exact(chunk))
                        },
                    )
                    .map_err(https::error)?;
                }
                building_index.set(true);
                Ok(())
            },
            &|| {
                if building_index.get() {
                    control.advance()
                } else {
                    control.check()
                }
            },
        )?;
        control.stage(Stage::Verifying)?;
        if let Some(expected) = expected {
            package.require_sha256(expected)?;
        }
        (package, None)
    };
    Ok((
        Origin::Https {
            url: format!("https://{host}{public_path}"),
            archive_sha256,
        },
        package,
    ))
}

fn utf8(bytes: Vec<u8>) -> Result<String, &'static str> {
    String::from_utf8(bytes).map_err(|_| "package_utf8_invalid")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_release_pages_and_public_package_urls() {
        let tag = "https://github.com/example/plugins/releases/tag/plugin-chat-v1.2.3";
        assert_eq!(
            Source::parse(tag),
            Ok(Source::Release {
                repository: "example/plugins",
                tag: "plugin-chat-v1.2.3",
            })
        );
        assert_eq!(
            Source::parse("https://github.com/example/plugins/releases?q=chat"),
            Ok(Source::Releases("example/plugins"))
        );
        assert_eq!(
            Source::parse("https://www.example.com/dist/plugin.json?version=1"),
            Ok(Source::File {
                host: "www.example.com",
                path: "/dist/plugin.json?version=1",
                archive: false,
            })
        );
        assert!(matches!(
            Source::parse("https://www.example.com/chat.TGZ"),
            Ok(Source::File { archive: true, .. })
        ));
    }

    #[test]
    fn refuses_unrecognized_sources_and_honors_cancellation_before_download() {
        for url in [
            "http://example.com/plugin.json",
            "https://127.0.0.1/plugin.json",
            "https://example.com:443/chat.tgz",
            "https://example.com@example.org/plugin.json",
            "https://example.com/plugin.json#fragment",
            "https://example.com/plugin.js",
            "https://github.com/example/plugins",
            "https://github.com/example/plugins/releases/tag/v1.2.3",
        ] {
            assert_eq!(Source::parse(url), Err(INVALID));
        }
        let control = Control::new(&|| true);
        let url = "https://example.com/chat.tgz";
        assert!(matches!(
            acquire_client(url, None, &control),
            Err("package_cancelled")
        ));
        assert!(matches!(
            acquire_client(url, Some("invalid"), &control),
            Err("package_reference_invalid")
        ));
    }
}
