use crate::{Artifact, Release, installation::Installation};
use ekdys_core::encoding::parse_hex;
use ekdys_peer::https;
use std::{
    ffi::OsString,
    io::Write,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
mod github;

const HELP: &str = concat!(
    "update check-github PREFIX PUBLIC_KEY ROOTS_PEM CRLS_PEM\n",
    "update apply-github PREFIX PUBLIC_KEY ROOTS_PEM CRLS_PEM EXPECTED_CURRENT EXPECTED_CANDIDATE\n",
    "update check-github PREFIX PUBLIC_KEY HTTPS_REPOSITORY ROOTS_PEM CRLS_PEM\n",
    "update apply-github PREFIX PUBLIC_KEY HTTPS_REPOSITORY ROOTS_PEM CRLS_PEM EXPECTED_CURRENT EXPECTED_CANDIDATE\n",
    "update build-info\n",
    "update check-github PREFIX PUBLIC_KEY HTTPS_REPOSITORY API_IPV4 ASSETS_IPV4 ROOTS_PEM CRLS_PEM\n",
    "update apply-github PREFIX PUBLIC_KEY HTTPS_REPOSITORY API_IPV4 ASSETS_IPV4 ROOTS_PEM CRLS_PEM EXPECTED_CURRENT EXPECTED_CANDIDATE\n",
    "update verify-local PUBLIC_KEY SOURCE_DIR EXPECTED_CANDIDATE\n",
    "update status PREFIX PUBLIC_KEY\n",
    "update check-local PREFIX PUBLIC_KEY SOURCE_DIR\n",
    "update apply-local PREFIX PUBLIC_KEY SOURCE_DIR EXPECTED_CURRENT EXPECTED_CANDIDATE\n",
    "update recover PREFIX PUBLIC_KEY EXPECTED_CURRENT EXPECTED_CANDIDATE\n",
    "update check PREFIX PUBLIC_KEY HOST IPV4 PORT ROOTS_PEM CRLS_PEM PATH\n",
    "update apply PREFIX PUBLIC_KEY HOST IPV4 PORT ROOTS_PEM CRLS_PEM PATH EXPECTED_CURRENT EXPECTED_CANDIDATE\n",
    "PREFIX must already exist, be owned by this user and have mode 0700.\n",
    "Stop managed server/CLI processes before apply/recover. No automatic restart or downgrade.\n",
);
struct Deadline<'a>(Instant, &'a dyn Fn() -> Result<(), &'static str>);
impl Deadline<'_> {
    fn check(&self) -> Result<(), &'static str> {
        self.check_time()?;
        (self.1)()
    }
    fn check_time(&self) -> Result<(), &'static str> {
        if Instant::now() >= self.0 {
            Err("update_deadline_exceeded")
        } else {
            Ok(())
        }
    }
}
impl https::Control for Deadline<'_> {
    fn deadline(&self) -> Instant {
        self.0
    }
    fn check(&self) -> Result<(), &'static str> {
        self.check_time()
    }
}
enum Source {
    Github(github::Github),
    Local(PathBuf),
    Remote {
        host: String,
        address: Ipv4Addr,
        port: u16,
        roots: PathBuf,
        crls: PathBuf,
        path: String,
    },
}
impl Source {
    fn reader<'a>(&'a self, deadline: &'a Deadline<'_>) -> Result<SourceReader<'a>, &'static str> {
        match self {
            Self::Github(source) => source.reader(deadline),
            Self::Local(directory) => Ok((
                Box::new(move |name, max| {
                    deadline.check()?;
                    let bytes = ekdys_private::files::read(&directory.join(name), max, false)
                        .map_err(|_| "update_source_invalid")?;
                    deadline.check()?;
                    Ok(bytes)
                }),
                None,
            )),
            Self::Remote {
                host,
                address,
                port,
                roots,
                crls,
                path,
            } => {
                deadline.check()?;
                let roots = ekdys_private::files::read(roots, 65536, false)
                    .map_err(|_| "update_roots_invalid")?;
                let crls = ekdys_private::files::read(crls, 32768, false)
                    .map_err(|_| "update_revocation_invalid")?;
                let configuration = https::configuration(&roots, Some(&crls))?;
                let authority = if *port == 443 {
                    host.clone()
                } else {
                    format!("{host}:{port}")
                };
                Ok((
                    Box::new(move |name, max| {
                        https::get(
                            https::Request {
                                host,
                                authority: &authority,
                                address: *address,
                                port: *port,
                                path: &format!("{path}/{name}"),
                                max,
                                expected: None,
                            },
                            &Arc::clone(&configuration),
                            deadline,
                        )
                    }),
                    None,
                ))
            }
        }
    }
}
enum Operation {
    Status,
    Check(Source),
    Apply {
        source: Source,
        current: String,
        candidate: String,
    },
    Recover {
        current: String,
        candidate: String,
    },
}
fn text(value: &OsString) -> Result<&str, &'static str> {
    value.to_str().ok_or("update_arguments_invalid")
}
fn expected(current: &str, candidate: &str) -> Result<(), &'static str> {
    if (current != "none" && parse_hex::<32>(current).is_none())
        || parse_hex::<32>(candidate).is_none()
    {
        Err("update_arguments_invalid")
    } else {
        Ok(())
    }
}
fn remote(args: &[OsString]) -> Result<Source, &'static str> {
    let [host, address, port, roots, crls, path] = args else {
        return Err("update_arguments_invalid");
    };
    let host = text(host)?;
    let address: Ipv4Addr = text(address)?
        .parse()
        .map_err(|_| "update_arguments_invalid")?;
    let port: u16 = text(port)?
        .parse()
        .map_err(|_| "update_arguments_invalid")?;
    let path = text(path)?;
    if host.is_empty()
        || host.len() > 253
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        || port == 0
        || address.is_unspecified()
        || address.is_multicast()
        || address.is_broadcast()
        || path.len() > 1024
        || !path.starts_with('/')
        || path.ends_with('/')
        || path.contains("..")
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
    {
        return Err("update_arguments_invalid");
    }
    Ok(Source::Remote {
        host: host.into(),
        address,
        port,
        roots: roots.into(),
        crls: crls.into(),
        path: path.into(),
    })
}
/// Parse the whole operation before opening files, listeners or installation leases.
pub fn run(args: &[OsString], output: impl Write) -> Result<(), &'static str> {
    run_controlled(
        args,
        output,
        Instant::now() + Duration::from_secs(120),
        &|| Ok(()),
    )
}

pub fn run_controlled(
    args: &[OsString],
    mut output: impl Write,
    until: Instant,
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    if matches!(args,[h] if h=="build-info") {
        return writeln!(
            output,
            "{}",
            serde_json::json!({"version":env!("CARGO_PKG_VERSION"),"target":crate::TARGET,"flavor":crate::FLAVOR})
        )
        .and_then(|()| output.flush())
        .map_err(|_| "update_output_failed");
    }
    if matches!(args,[h] if h=="--help") {
        return output
            .write_all(HELP.as_bytes())
            .and_then(|()| output.flush())
            .map_err(|_| "update_output_failed");
    }
    if let [command, key, source, expected] = args
        && command == "verify-local"
    {
        let deadline = Deadline(until, check);
        let source = Source::Local(source.into());
        let (mut reader, version) = source.reader(&deadline)?;
        let release = load(&mut reader, text(key)?, version)?;
        if release.hash() != text(expected)? {
            return Err("update_candidate_mismatch");
        }
        for file in release.files() {
            if !crate::release::matches(&reader(&file.name, file.bytes)?, file) {
                return Err("update_artifact_mismatch");
            }
        }
        release.require_fresh()?;
        deadline.check()?;
        return writeln!(output,"{}",serde_json::json!({"verified":true,"candidate":release.hash(),"sequence":release.sequence(),"target":crate::TARGET})).and_then(|()| output.flush()).map_err(|_| "update_output_failed");
    }
    let [command, prefix, key, tail @ ..] = args else {
        return Err("update_arguments_invalid");
    };
    let key = text(key)?;
    if parse_hex::<32>(key).is_none_or(|k| k == [0; 32]) {
        return Err("update_key_invalid");
    }
    let operation = match (text(command)?, tail) {
        ("check-github", args) => Operation::Check(Source::Github(github::Github::parse(args)?)),
        ("apply-github", args) if matches!(args.len(), 4 | 5 | 7) => {
            let network = args.len() - 2;
            expected(text(&args[network])?, text(&args[network + 1])?)?;
            Operation::Apply {
                source: Source::Github(github::Github::parse(&args[..network])?),
                current: text(&args[network])?.into(),
                candidate: text(&args[network + 1])?.into(),
            }
        }
        ("status", []) => Operation::Status,
        ("check-local", [source]) => Operation::Check(Source::Local(source.into())),
        ("apply-local", [source, current, candidate]) => {
            expected(text(current)?, text(candidate)?)?;
            Operation::Apply {
                source: Source::Local(source.into()),
                current: text(current)?.into(),
                candidate: text(candidate)?.into(),
            }
        }
        ("recover", [current, candidate]) => {
            expected(text(current)?, text(candidate)?)?;
            Operation::Recover {
                current: text(current)?.into(),
                candidate: text(candidate)?.into(),
            }
        }
        ("check", network) if network.len() == 6 => Operation::Check(remote(network)?),
        ("apply", network) if network.len() == 8 => {
            expected(text(&network[6])?, text(&network[7])?)?;
            Operation::Apply {
                source: remote(&network[..6])?,
                current: text(&network[6])?.into(),
                candidate: text(&network[7])?.into(),
            }
        }
        _ => return Err("update_arguments_invalid"),
    };
    let deadline = Deadline(until, check);
    deadline.check()?;
    let installation = Installation::open(
        Path::new(prefix),
        matches!(
            &operation,
            Operation::Apply { .. } | Operation::Recover { .. }
        ),
    )?;
    let mut committed = false;
    let result = (|| {
        let current = installation.current(key, &|| deadline.check())?;
        let current_hash = current.as_ref().map_or("none", |r| r.hash());
        let recovery_required = installation.recovery_required()?;
        match operation {
            Operation::Status => Ok(
                serde_json::json!({"current":current_hash,"sequence":current.as_ref().map_or(0,|r|r.sequence()),"target":crate::TARGET,"recoveryRequired":recovery_required}),
            ),
            Operation::Check(source) => {
                let (mut reader, version) = source.reader(&deadline)?;
                let release = load(&mut reader, key, version)?;
                let available = release.require_newer(current.as_ref())?;
                release.require_fresh()?;
                deadline.check()?;
                Ok(
                    serde_json::json!({"current":current_hash,"candidate":release.hash(),"version":release.version(),"sequence":release.sequence(),"updateAvailable":available,"target":crate::TARGET,"recoveryRequired":recovery_required}),
                )
            }
            Operation::Apply {
                source,
                current: expected,
                candidate,
            } => {
                if current_hash != expected {
                    return Err("update_current_mismatch");
                }
                let (mut reader, version) = source.reader(&deadline)?;
                let release = load(&mut reader, key, version)?;
                if release.hash() != candidate {
                    return Err("update_candidate_mismatch");
                }
                if !release.require_newer(current.as_ref())? {
                    return Err("update_already_current");
                }
                installation.prepare(
                    &release,
                    &mut |a: &Artifact| reader(&a.name, a.bytes),
                    &|| deadline.check(),
                )?;
                // Read back persisted bytes before the only current-pointer mutation.
                let verified =
                    installation.load(release.hash(), key, true, &|| deadline.check())?;
                installation.activate(&verified, &expected, &|| deadline.check())?;
                committed = true;
                Ok(
                    serde_json::json!({"current":release.hash(),"sequence":release.sequence(),"restartRequired":true}),
                )
            }
            Operation::Recover {
                current: expected,
                candidate,
            } => {
                if current_hash != expected {
                    return Err("update_current_mismatch");
                }
                let release = installation.load(&candidate, key, true, &|| deadline.check())?;
                if !release.require_newer(current.as_ref())? && !recovery_required {
                    return Err("update_already_current");
                }
                installation.activate(&release, &expected, &|| deadline.check())?;
                committed = true;
                Ok(
                    serde_json::json!({"current":release.hash(),"sequence":release.sequence(),"restartRequired":true}),
                )
            }
        }
    })();
    let result = installation.finish(result, committed)?;
    serde_json::to_writer(&mut output, &result).map_err(|_| {
        if committed {
            "update_commit_unknown_delivery_failed"
        } else {
            "update_output_failed"
        }
    })?;
    output
        .write_all(b"\n")
        .and_then(|()| output.flush())
        .map_err(|_| {
            if committed {
                "update_commit_unknown_delivery_failed"
            } else {
                "update_output_failed"
            }
        })
}
type Reader<'a> = dyn FnMut(&str, usize) -> Result<Vec<u8>, &'static str> + 'a;
type SourceReader<'a> = (Box<Reader<'a>>, Option<[u32; 3]>);
fn load(
    reader: &mut Reader<'_>,
    key: &str,
    version: Option<[u32; 3]>,
) -> Result<Release, &'static str> {
    let raw = reader("release.json", crate::MAX_RELEASE_BYTES)?;
    let signature = reader("release.sig", 128)?;
    let release = Release::verify(
        &raw,
        std::str::from_utf8(&signature).map_err(|_| "update_signature_invalid")?,
        key,
        true,
    )?;
    if let Some(version) = version
        && ekdys_core::version_parts(release.version()) != Some(version)
    {
        return Err("update_release_version_mismatch");
    }
    Ok(release)
}

#[cfg(test)]
mod tests;
