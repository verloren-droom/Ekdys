//! Local plugin-host commands and trusted consent; no remote account state.
#[cfg(unix)]
mod servers;

mod execution;
#[cfg(unix)]
mod peers;

use ekdys_cli::host::widget::WidgetSession;
use ekdys_cli::host::{CallError, execute_authorized};
use ekdys_core::{Capability, Consent, Host, Manifest, encoding::encode_hex, parse_json};
use ekdys_package::Package;
use serde_json::Value;
use std::{
    fmt,
    io::{self, BufRead, IsTerminal, Read, Write},
    path::Path,
    time::{Duration, Instant},
};

const MAX_CONFIRMATION_BYTES: usize = 128;

fn write_stdout(arguments: fmt::Arguments<'_>) -> Result<(), &'static str> {
    let mut output = io::stdout().lock();
    output
        .write_fmt(arguments)
        .and_then(|()| output.flush())
        .map_err(|_| "terminal_unavailable")
}

fn prompt(question: &str) -> Result<bool, &'static str> {
    write_stdout(format_args!("{question} [y/N] "))?;
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_CONFIRMATION_BYTES as u64)
        .read_until(b'\n', &mut bytes)
        .map_err(|_| "terminal_unavailable")?;
    confirmation(&bytes)
}

fn confirmation(bytes: &[u8]) -> Result<bool, &'static str> {
    let complete = bytes.ends_with(b"\n");
    if bytes.len() > MAX_CONFIRMATION_BYTES || (bytes.len() == MAX_CONFIRMATION_BYTES && !complete)
    {
        return Err("confirmation_too_long");
    }
    if !complete {
        return Ok(false);
    }
    let reply = std::str::from_utf8(bytes).map_err(|_| "confirmation_invalid")?;
    Ok(reply.trim().eq_ignore_ascii_case("y"))
}

fn permission_question(permission: &ekdys_core::Permission) -> String {
    // Debug rendering escapes bidi/line-format characters in declared text.
    format!(
        "Allow {} / scope={} / purpose={:?} / {} / this process, up to 1 hour?",
        permission.capability.as_str(),
        permission.scope,
        permission.purpose,
        if permission.required {
            "required"
        } else {
            "optional"
        }
    )
}

fn execute(
    host: &Host,
    package: &Package,
    input: &str,
    requested: Capability,
) -> Result<Value, CallError> {
    execute_authorized(host, &package.manifest().id, requested, || {
        execution::evaluate(package.program(), input)
    })
}

fn approve_fixture(host: &mut Host, manifest: &Manifest) -> Result<(), &'static str> {
    for permission in &manifest.permissions {
        host.decide(
            &manifest.id,
            permission.capability,
            if permission.required {
                Consent::Allow
            } else {
                Consent::Deny
            },
            Duration::from_secs(60),
        )
        .map_err(|error| error.code())?;
    }
    Ok(())
}

fn run_probe(path: &Path, fixture: bool) -> Result<(), CallError> {
    // Snapshot source before consent; do not execute a changed package after approval.
    let package = Package::read(path)?;
    let manifest = package.manifest();
    if fixture {
        let expected = match manifest.id.as_str() {
            "dev.ekdys.probe-js" => {
                "55994d8d635ed120949463828744744f7678067e943f2f96b2b05ae5f9720257"
            }
            "dev.ekdys.probe-ts" => {
                "a70392382400b8c88772fcad51069d17abd0f0a92a32b418ac83ccdf6f7bd6f4"
            }
            _ => return Err("fixture_package_mismatch".into()),
        };
        package.require_sha256(expected)?;
    }
    let mut host = Host::new().map_err(|e| e.code())?;
    host.install(manifest.clone()).map_err(|e| e.code())?;
    if fixture {
        // Test-only authorization; fixed synthetic input, no user data or external effects.
        write_stdout(format_args!(
            "M1 first-party fixture: synthetic input; no identity/OS sandbox qualification.\n"
        ))?;
        approve_fixture(&mut host, manifest)?;
    } else {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return Err("interactive_consent_required".into());
        }
        write_stdout(format_args!(
            "Local first-party plugin host; use only source you have reviewed.\n"
        ))?;
        write_stdout(format_args!(
            "Plugin: {}\nDeclared publisher (not verified): {}\nTarget: server\n",
            manifest.id, manifest.publisher
        ))?;
        write_stdout(format_args!(
            "No network, persistent data, Node, or device capabilities are exposed.\n"
        ))?;
        if !prompt("Install this local package without granting permissions?")? {
            return Err("installation_cancelled".into());
        }
        for p in &manifest.permissions {
            let question = permission_question(p);
            let consent = if prompt(&question)? {
                Consent::Allow
            } else {
                Consent::Deny
            };
            host.decide(
                &manifest.id,
                p.capability,
                consent,
                Duration::from_secs(3600),
            )
            .map_err(|e| e.code())?;
        }
    }
    host.enable(&manifest.id).map_err(|e| e.code())?;
    let input = r#"{"message":"synthetic probe","sequence":1}"#;
    let result = execute(&host, &package, input, Capability::Echo)?;
    if result != parse_json(input).map_err(|_| "fixture_error")? {
        return Err("probe_mismatch".into());
    }
    write_stdout(format_args!(
        "Probe completed; result matched synthetic input (payload not logged).\n"
    ))?;
    let old = host
        .begin_call(&manifest.id, Capability::Echo)
        .map_err(|e| e.code())?;
    host.decide(
        &manifest.id,
        Capability::Echo,
        Consent::Deny,
        Duration::ZERO,
    )
    .map_err(|e| e.code())?;
    if host
        .finish_call(&manifest.id, old, Capability::Echo)
        .is_ok()
    {
        return Err("revocation_failed".into());
    }
    write_stdout(format_args!(
        "Revoked host.echo; in-flight ticket rejected; plugin state: {:?}.\n",
        host.status(&manifest.id).map_err(|e| e.code())?.state
    ))
    .map_err(CallError::from)
}

fn run_widget_fixture(path: &Path) -> Result<(), CallError> {
    let package = Package::read(path)?;
    let manifest = package.manifest();
    if manifest.id != "dev.ekdys.widget" {
        return Err("fixture_package_mismatch".into());
    }
    // Only the original synthetic fixtures qualify for automatic test consent.
    const JS: &str = "35f37fc375fd0372edbecac3f30ee6ea76000b1f534c15278e455279df84681e";
    const TS: &str = "99515ae4f328e299c7f605f247696b46168b61bf54417f9f821db0b45e5b1c70";
    if package.require_sha256(JS).is_err() {
        package.require_sha256(TS)?;
    }
    let mut host = Host::new().map_err(|error| error.code())?;
    host.install(manifest.clone())
        .map_err(|error| error.code())?;
    approve_fixture(&mut host, manifest)?;
    host.enable(&manifest.id).map_err(|error| error.code())?;
    let evaluate = |input: &str| {
        execute(&host, &package, input, Capability::Echo).map(|payload| payload.to_string())
    };
    let mut session = WidgetSession::mount(&host, &manifest.id, evaluate)?;
    let first = session.action(&host, session.revision(), "increment")?;
    let stale = session.action(&host, session.revision(), "increment")?;
    session.dispatch(&host, first, evaluate)?;
    if session.snapshot(&host)?.state()["count"] != 1
        || session.dispatch(&host, stale, evaluate).is_ok()
    {
        return Err("widget_probe_mismatch".into());
    }
    let reset = session.action(&host, session.revision(), "reset")?;
    session.dispatch(&host, reset, evaluate)?;
    if session.snapshot(&host)?.state()["count"] != 0 || session.revision() != 3 {
        return Err("widget_probe_mismatch".into());
    }
    host.decide(
        &manifest.id,
        Capability::Echo,
        Consent::Deny,
        Duration::ZERO,
    )
    .map_err(|error| error.code())?;
    if session
        .action(&host, session.revision(), "increment")
        .is_ok()
    {
        return Err("widget_revocation_failed".into());
    }
    write_stdout(format_args!(
        "M1 widget probe: state/view/action round trip completed; stale and revoked actions rejected. No UI or client support qualification.\n"
    ))
    .map_err(CallError::from)
}

fn inspect_json(package: Package, archive_digest: Option<[u8; 32]>) -> Result<(), CallError> {
    let manifest = package.manifest();
    let mut report = serde_json::json!({
        "id": manifest.id,
        "version": manifest.version,
        "sha256": encode_hex(package.sha256()),
    });
    if let Some(digest) = archive_digest {
        report["archiveSha256"] = Value::String(encode_hex(&digest));
    }
    write_stdout(format_args!("{report}\n")).map_err(CallError::from)
}

/// Dispatch package acquisition or local host commands; no login state is created.
pub(super) fn run(args: &[std::ffi::OsString]) -> Result<(), CallError> {
    #[cfg(unix)]
    if matches!(args, [command, help] if command == "gui" && help == "--help") {
        return write_stdout(format_args!("ekdys-cli gui [PRIVATE_LIBRARY_DIRECTORY [--protected-approvals]]\nIn protected mode stderr is a verified same-UID anonymous socketpair.\n")).map_err(CallError::from);
    }
    #[cfg(unix)]
    if let [command, library, option] = args
        && command == "gui"
        && option == "--protected-approvals"
    {
        use std::os::fd::AsFd;
        return ekdys_cli::gui::run_shared(
            &execution::worker_path()?,
            Path::new(library),
            io::stderr().as_fd(),
        );
    }
    #[cfg(unix)]
    if let [command, library @ ..] = args
        && command == "gui"
        && library.len() <= 1
    {
        let library = library.first().map(Path::new);
        return ekdys_cli::gui::run(&execution::worker_path()?, library);
    }
    #[cfg(unix)]
    if matches!(args, [command] if command == "request") {
        return ekdys_cli::gui::request::run().map_err(CallError::from);
    }
    #[cfg(unix)]
    if args.first().is_some_and(|arg| arg == "server") {
        return servers::run(&args[1..]).map_err(CallError::from);
    }
    #[cfg(unix)]
    if args.first().is_some_and(|arg| arg == "p2p") {
        return peers::run(&args[1..]).map_err(CallError::from);
    }
    #[cfg(unix)]
    if args.first().is_some_and(|arg| arg == "package") {
        return package_command(&args[1..]).map_err(CallError::from);
    }
    match args {
        [] => Host::new()
            .map_err(|error| error.code())
            .and_then(|host| {
                write_stdout(format_args!(
                    "Ekdys M1 local host: {} plugins; network and persistence unavailable.\n",
                    host.plugin_count()
                ))
            })
            .map_err(CallError::from),
        [command, path] if command == "inspect" => {
            Package::read(Path::new(path)).and_then(|package| {
                let manifest = package.manifest();
                write_stdout(format_args!(
                    "Allowed M1 package: {} (publisher declaration: {}), {} permissions. No code executed or permissions granted.\nPackage SHA-256: {}\n",
                    manifest.id, manifest.publisher, manifest.permissions.len(), encode_hex(package.sha256())
                ))
            }).map_err(CallError::from)
        }
        [command, json, path] if command == "inspect" && json == "--json" => {
            inspect_json(Package::read(Path::new(path))?, None)
        }
        [command, json, archive, path] if command == "inspect" && json == "--json" && archive == "--archive" => {
            let deadline = Instant::now() + Duration::from_secs(3);
            let (package, digest) = Package::read_archive(Path::new(path), None, &|| {
                (Instant::now() < deadline).then_some(()).ok_or("package_deadline_exceeded")
            })?;
            inspect_json(package, Some(digest))
        }
        [command, path] if command == "run" => run_probe(Path::new(path), false),
        [command, path] if command == "fixture" => run_probe(Path::new(path), true),
        [command, path] if command == "widget-fixture" => run_widget_fixture(Path::new(path)),
        _ => Err("usage: ekdys-cli [inspect [--json] PACKAGE_DIR | inspect --json --archive FILE | run PACKAGE_DIR | fixture PACKAGE_DIR | widget-fixture PACKAGE_DIR | gui --help | package --help | p2p --help | server --help | update --help]".into()),
    }
}

#[cfg(unix)]
fn package_command(args: &[std::ffi::OsString]) -> Result<(), &'static str> {
    use ekdys_cli::packages::{self, Control};
    use ekdys_package::source::Github;
    fn text(s: &std::ffi::OsString) -> Result<&str, &'static str> {
        s.to_str().ok_or("package_arguments_invalid")
    }
    if matches!(args, [help] if help == "--help")
        || matches!(args, [command, help] if (command == "install" || command == "verify" || command == "check-update") && help == "--help")
    {
        return write_stdout(format_args!(
            "ekdys-cli package install local SOURCE_DIR NEW_DEST PACKAGE_SHA256\n\
             ekdys-cli package install local ARCHIVE_TAR_GZ NEW_DEST PACKAGE_SHA256 --archive ARCHIVE_SHA256\n\
             ekdys-cli package install local ARCHIVE_TAR_GZ NEW_DEST --release RELEASE_JSON SIGNATURE_HEX RELEASE_PUBLIC_KEY RELEASE_HASH RELEASE_SEQUENCE\n\
             ekdys-cli package install github HTTPS_REPOSITORY COMMIT PACKAGE_PATH RAW_IPV4 ROOTS_PEM NEW_DEST PACKAGE_SHA256 [--archive ARCHIVE_SHA256]\n\
             ekdys-cli package verify PACKAGE_DIR PACKAGE_SHA256\n\
             ekdys-cli package verify PACKAGE_DIR --release RELEASE_JSON SIGNATURE_HEX RELEASE_PUBLIC_KEY RELEASE_HASH RELEASE_SEQUENCE\n\
             ekdys-cli package check-update PACKAGE_DIR\n\
             ekdys-cli package fingerprint PACKAGE_DIR\n\
             PACKAGE_PATH selects a built package directory, e.g. dist/client; use an empty string for the repository root.\n\
             GitHub requires a full 40-character lowercase commit; no .git suffix or URL query.\n\
             PACKAGE_SHA256 identifies the manifest and script; the manifest records each resource digest.\n\
             ARCHIVE_SHA256 covers every byte of the .tar.gz file. Supply expected digests from a trusted source.\n\
             NEW_DEST must not exist; its parent must be private and owned by the current user.\n\
             Install writes the verified files to NEW_DEST. Enabling a plugin and granting permissions are separate actions.\n"
        ));
    }
    let control = Control::new(&|| false);
    match args {
        [command, directory] if command == "check-update" => {
            let report = packages::check_directory_update(Path::new(directory), &control)?;
            return write_stdout(format_args!("{report}\n"));
        }
        [command, directory] if command == "fingerprint" => {
            let digest = ekdys_package::directory_sha256(Path::new(directory))?;
            return write_stdout(format_args!("{digest}\n"));
        }
        [command, origin, source, destination, expected]
            if command == "install"
                && origin == "local"
                && expected != "--release"
                && expected != "--archive" =>
        {
            packages::install_local(
                Path::new(source),
                Path::new(destination),
                text(expected)?,
                &control,
            )?;
        }
        [
            command,
            origin,
            source,
            destination,
            package,
            format,
            archive,
        ] if command == "install" && origin == "local" && format == "--archive" => {
            packages::install_archive(
                Path::new(source),
                Path::new(destination),
                text(archive)?,
                text(package)?,
                &control,
            )?;
        }
        [
            command,
            origin,
            source,
            destination,
            format,
            metadata,
            signature,
            public_key,
            release_hash,
            sequence,
        ] if command == "install" && origin == "local" && format == "--release" => {
            let selected = ekdys_package::release::ReleaseSelection::new(
                text(public_key)?,
                text(release_hash)?,
                text(sequence)?,
            )?;
            packages::install_signed_archive(
                Path::new(source),
                Path::new(destination),
                Path::new(metadata),
                text(signature)?,
                &selected,
                &control,
            )?;
        }
        [
            command,
            origin,
            repository,
            commit,
            directory,
            address,
            roots,
            destination,
            expected,
            format @ ..,
        ] if command == "install" && origin == "github" => {
            let archive = match format {
                [] => None,
                [flag, digest] if flag == "--archive" => Some(text(digest)?),
                _ => return Err("package_arguments_invalid: use ekdys-cli package install --help"),
            };
            let source = Github::parse(text(repository)?, text(commit)?, text(directory)?)?;
            let address = text(address)?
                .parse()
                .map_err(|_| "package_address_rejected")?;
            if let Some(archive) = archive {
                packages::install_github_archive(
                    &source,
                    address,
                    Path::new(roots),
                    Path::new(destination),
                    packages::ArchiveDigests {
                        archive,
                        package: text(expected)?,
                    },
                    &control,
                )?;
            } else {
                packages::install_github(
                    &source,
                    address,
                    Path::new(roots),
                    Path::new(destination),
                    text(expected)?,
                    &control,
                )?;
            }
        }
        [
            command,
            directory,
            format,
            metadata,
            signature,
            public_key,
            release_hash,
            sequence,
        ] if command == "verify" && format == "--release" => {
            let selected = ekdys_package::release::ReleaseSelection::new(
                text(public_key)?,
                text(release_hash)?,
                text(sequence)?,
            )?;
            packages::verify_signed(
                Path::new(directory),
                Path::new(metadata),
                text(signature)?,
                &selected,
                &control,
            )?;
            return write_stdout(format_args!("package_verified\n"));
        }
        [command, directory, expected]
            if command == "verify" && expected != "--release" && expected != "--archive" =>
        {
            ekdys_package::Package::read(Path::new(directory))?.require_sha256(text(expected)?)?;
            return write_stdout(format_args!("package_verified\n"));
        }
        _ => return Err("package_arguments_invalid: use ekdys-cli package --help"),
    }
    // Output failure cannot roll back a publication or authorize a retry.
    write_stdout(format_args!("package_published\n")).map_err(|_| "package_publication_unknown")
}

#[cfg(test)]
mod tests;
