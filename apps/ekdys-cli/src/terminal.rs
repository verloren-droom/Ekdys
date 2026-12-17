//! Local plugin-host commands and trusted consent; no remote account state.
#[cfg(any(unix, windows))]
mod account_transport;
mod server_profile;
#[cfg(unix)]
mod servers;

mod execution;
#[cfg(any(unix, windows))]
mod peers;
#[cfg(any(unix, windows))]
mod private_channel;

use ekdys_cli::host::widget::WidgetSession;
use ekdys_cli::host::{CallError, execute_authorized};
use ekdys_core::{
    Capability, Consent, Host, Manifest,
    encoding::{encode_hex, parse_hex},
    parse_json,
};
use ekdys_package::Package;
use serde_json::Value;
use std::{
    ffi::{OsStr, OsString},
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
    execute_authorized(host, &package.manifest().name, requested, || {
        execution::evaluate(package.program(), input)
    })
}

fn approve_fixture(host: &mut Host, manifest: &Manifest) -> Result<(), &'static str> {
    for permission in &manifest.permissions {
        host.decide(
            &manifest.name,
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

const RUN_USAGE: &str = "ekdys-cli run PACKAGE_DIR [--action host.echo|host.status]";

fn run_fixture(path: &Path) -> Result<(), CallError> {
    let package = Package::read(path)?;
    let manifest = package.manifest();
    let expected = match manifest.name.as_str() {
        "dev.ekdys.probe-js" => "6da4ebe6454ed744e5cdd316a8e46c0d185a45ef416b15e698273d59f7c06ab4",
        "dev.ekdys.probe-ts" => "2c9c0c279b22003ba3bb0eb2d7962b0b24f7c89383f33fb018832806367fe875",
        _ => return Err("fixture_package_mismatch".into()),
    };
    package.require_sha256(expected)?;
    let mut host = Host::new().map_err(|error| error.code())?;
    host.install(manifest.clone())
        .map_err(|error| error.code())?;
    write_stdout(format_args!(
        "M1 first-party fixture: synthetic input; no identity/OS sandbox qualification.\n"
    ))?;
    approve_fixture(&mut host, manifest)?;
    host.enable(&manifest.name).map_err(|error| error.code())?;
    run_echo(&mut host, &package)
}

fn run_local(path: &Path, selected: Option<&OsStr>) -> Result<(), CallError> {
    // Use the same admitted snapshot for presentation, consent and execution.
    let package = Package::read(path)?;
    let manifest = package.manifest();
    let requested = local_action(manifest, selected)?;
    let mut host = authorize_local(manifest, requested)?;
    if requested == Capability::Status {
        let input = serde_json::json!({"capability": requested}).to_string();
        let status = execute(&host, &package, &input, requested)?;
        return write_stdout(format_args!("{status}\n")).map_err(CallError::from);
    }
    run_echo(&mut host, &package)
}

fn local_action(manifest: &Manifest, selected: Option<&OsStr>) -> Result<Capability, CallError> {
    if manifest.target != "server" {
        return Err("unsupported_action".into());
    }
    let actions = [Capability::Echo, Capability::Status];
    let declares = |capability| {
        manifest
            .permissions
            .iter()
            .any(|p| p.capability == capability)
    };
    let requested = match selected {
        Some(name) => actions
            .into_iter()
            .find(|cap| name == cap.as_str())
            .ok_or("unsupported_action")?,
        None => actions
            .into_iter()
            .find(|cap| declares(*cap))
            .ok_or("unsupported_action")?,
    };
    if !declares(requested) {
        return Err("permission_undeclared".into());
    }
    if manifest
        .permissions
        .iter()
        .any(|p| p.required && !actions.contains(&p.capability))
    {
        return Err("unsupported_action".into());
    }
    Ok(requested)
}

fn authorize_local(manifest: &Manifest, requested: Capability) -> Result<Host, CallError> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err("interactive_consent_required".into());
    }
    write_stdout(format_args!(
        "Local first-party plugin host; use only source you have reviewed.\n\
         Plugin: {}\nAuthor: {}\nTarget: {}\nAction: {}\n\
         No network, persistent data, Node, or device capabilities are exposed.\n",
        manifest.name,
        manifest.author.as_deref().unwrap_or("—"),
        manifest.target,
        requested.as_str()
    ))?;
    if !prompt("Install this local package without granting permissions?")? {
        return Err("installation_cancelled".into());
    }
    let mut host = Host::new().map_err(|error| error.code())?;
    host.install(manifest.clone())
        .map_err(|error| error.code())?;
    for permission in &manifest.permissions {
        if !permission.required && permission.capability != requested {
            continue;
        }
        let consent = if prompt(&permission_question(permission))? {
            Consent::Allow
        } else {
            Consent::Deny
        };
        host.decide(
            &manifest.name,
            permission.capability,
            consent,
            Duration::from_secs(3600),
        )
        .map_err(|error| error.code())?;
    }
    host.enable(&manifest.name).map_err(|error| error.code())?;
    Ok(host)
}

fn run_echo(host: &mut Host, package: &Package) -> Result<(), CallError> {
    let manifest = package.manifest();
    let input = r#"{"message":"synthetic probe","sequence":1}"#;
    let result = execute(host, package, input, Capability::Echo)?;
    if result != parse_json(input).map_err(|_| "fixture_error")? {
        return Err("probe_mismatch".into());
    }
    write_stdout(format_args!(
        "Probe completed; result matched synthetic input (payload not logged).\n"
    ))?;
    let old = host
        .begin_call(&manifest.name, Capability::Echo)
        .map_err(|e| e.code())?;
    host.decide(
        &manifest.name,
        Capability::Echo,
        Consent::Deny,
        Duration::ZERO,
    )
    .map_err(|e| e.code())?;
    if host
        .finish_call(&manifest.name, old, Capability::Echo)
        .is_ok()
    {
        return Err("revocation_failed".into());
    }
    write_stdout(format_args!(
        "Revoked host.echo; in-flight ticket rejected; plugin state: {:?}.\n",
        host.status(&manifest.name).map_err(|e| e.code())?.state
    ))
    .map_err(CallError::from)
}

fn run_widget_fixture(path: &Path) -> Result<(), CallError> {
    let package = Package::read(path)?;
    let manifest = package.manifest();
    if manifest.name != "dev.ekdys.widget" {
        return Err("fixture_package_mismatch".into());
    }
    // Only the original synthetic fixtures qualify for automatic test consent.
    const JS: &str = "cd1162ad9b9867b188a368fe7277a862a933bf87bcc3a55e21d020cd71c835f6";
    const TS: &str = "0f7272d9e6a171245d943cfe00015c11bf7cc5718bba7ca44a39b26d07d22640";
    if package.require_sha256(JS).is_err() {
        package.require_sha256(TS)?;
    }
    let mut host = Host::new().map_err(|error| error.code())?;
    host.install(manifest.clone())
        .map_err(|error| error.code())?;
    approve_fixture(&mut host, manifest)?;
    host.enable(&manifest.name).map_err(|error| error.code())?;
    let evaluate = |input: &str| {
        execute(&host, &package, input, Capability::Echo).map(|payload| payload.to_string())
    };
    let mut session = WidgetSession::mount(&host, &manifest.name, evaluate)?;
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
        &manifest.name,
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

const INSPECT_JSON_USAGE: &str = "usage: ekdys-cli inspect --json [--sha256 PACKAGE_SHA256] DIRECTORY | inspect --json --archive [--sha256 PACKAGE_SHA256] [--archive-sha256 ARCHIVE_SHA256] FILE";

fn inspect_json(args: &[OsString]) -> Result<(), CallError> {
    let (path, archive, package_sha256, archive_sha256) = match args {
        [path] => (path, false, None, None),
        [archive, path] if archive == "--archive" => (path, true, None, None),
        [archive, flag, expected, path] if archive == "--archive" && flag == "--archive-sha256" => {
            (path, true, None, Some(expected))
        }
        [archive, flag, expected, path] if archive == "--archive" && flag == "--sha256" => {
            (path, true, Some(expected), None)
        }
        [sha256, expected, path] if sha256 == "--sha256" => (path, false, Some(expected), None),
        [archive, sha256, package, archive_flag, compressed, path]
            if archive == "--archive"
                && sha256 == "--sha256"
                && archive_flag == "--archive-sha256" =>
        {
            (path, true, Some(package), Some(compressed))
        }
        _ => return Err(INSPECT_JSON_USAGE.into()),
    };
    let (package, archive_digest) = read_inspected_package(
        Path::new(path),
        archive,
        package_sha256.map(OsString::as_os_str),
        archive_sha256.map(OsString::as_os_str),
    )?;
    let archive = archive_digest.map(|digest| encode_hex(&digest));
    let report = ekdys_cli::packages::inspection(&package, archive.as_deref());
    write_stdout(format_args!("{report}\n")).map_err(CallError::from)
}

fn read_inspected_package(
    path: &Path,
    archive: bool,
    package_sha256: Option<&OsStr>,
    archive_sha256: Option<&OsStr>,
) -> Result<(Package, Option<[u8; 32]>), &'static str> {
    let package_sha256 = package_sha256
        .map(|value| {
            value
                .to_str()
                .filter(|value| parse_hex::<32>(value).is_some())
                .ok_or("package_reference_invalid")
        })
        .transpose()?;
    let (package, archive_digest) = if archive {
        let archive_sha256 = archive_sha256
            .map(|value| value.to_str().ok_or("package_archive_reference_invalid"))
            .transpose()?;
        let deadline = Instant::now() + Duration::from_secs(3);
        let (package, digest) = Package::read_archive(path, archive_sha256, &|| {
            (Instant::now() < deadline)
                .then_some(())
                .ok_or("package_deadline_exceeded")
        })?;
        (package, Some(digest))
    } else {
        (Package::read(path)?, None)
    };
    if let Some(expected) = package_sha256 {
        package.require_sha256(expected)?;
    }
    Ok((package, archive_digest))
}

/// Dispatch package acquisition or local host commands; no login state is created.
pub(super) fn run(args: &[OsString]) -> Result<(), CallError> {
    #[cfg(windows)]
    if matches!(args, [command, operation] if command == "worker" && operation == "prepare-installation")
    {
        return ekdys_windows_worker::prepare_worker_image(&execution::worker_path()?)
            .map_err(|_| "worker_installation_unavailable".into());
    }
    #[cfg(any(unix, windows))]
    if matches!(args, [command] if command == "gui-preview") {
        return ekdys_cli::gui::run_preview(&execution::worker_path()?);
    }
    #[cfg(unix)]
    if matches!(args, [command, help] if command == "gui" && help == "--help") {
        return write_stdout(format_args!("ekdys-cli gui [PRIVATE_LIBRARY_DIRECTORY [--protected-approvals]]\nIn protected mode stderr is a verified same-UID anonymous socketpair.\n")).map_err(CallError::from);
    }
    #[cfg(windows)]
    if matches!(args, [command, help] if command == "gui" && help == "--help") {
        return write_stdout(format_args!("ekdys-cli gui [PRIVATE_LIBRARY_DIRECTORY]\nInherit overlapped byte pipes from the client. Approvals last for this session.\n")).map_err(CallError::from);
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
    #[cfg(any(unix, windows))]
    if let [command, library @ ..] = args
        && command == "gui"
        && library.len() <= 1
    {
        let library = library.first().map(Path::new);
        return ekdys_cli::gui::run(&execution::worker_path()?, library);
    }
    #[cfg(any(unix, windows))]
    if matches!(args, [command] if command == "request") {
        return ekdys_cli::gui::request::run().map_err(CallError::from);
    }
    if args.first().is_some_and(|arg| arg == "server") {
        return server_profile::run(&args[1..]).map_err(CallError::from);
    }
    #[cfg(any(unix, windows))]
    if args.first().is_some_and(|arg| arg == "p2p") {
        return peers::run(&args[1..]).map_err(CallError::from);
    }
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
        [command, json, rest @ ..] if command == "inspect" && json == "--json" => {
            inspect_json(rest)
        }
        [command, path] if command == "inspect" => {
            Package::read(Path::new(path)).and_then(|package| {
                let manifest = package.manifest();
                write_stdout(format_args!(
                    "Allowed M1 package: {} (author: {}), {} permissions. No code executed or permissions granted.\nPackage SHA-256: {}\n",
                    manifest.name, manifest.author.as_deref().unwrap_or("—"), manifest.permissions.len(), encode_hex(package.sha256())
                ))
            }).map_err(CallError::from)
        }
        [command, help] if command == "run" && help == "--help" => {
            write_stdout(format_args!("{RUN_USAGE}\n")).map_err(CallError::from)
        }
        [command, path] if command == "run" => run_local(Path::new(path), None),
        [command, path, option, action] if command == "run" && option == "--action" => {
            run_local(Path::new(path), Some(action))
        }
        [command, path] if command == "fixture" => run_fixture(Path::new(path)),
        [command, path] if command == "widget-fixture" => run_widget_fixture(Path::new(path)),
        _ => Err("usage: ekdys-cli [inspect PACKAGE_DIR | inspect --json ... | run PACKAGE_DIR [--action host.echo|host.status] | fixture PACKAGE_DIR | widget-fixture PACKAGE_DIR | gui --help | package --help | p2p --help | server --help | update --help]".into()),
    }
}

const PACKAGE_INSPECTION_HELP: &str = "ekdys-cli package fingerprint PACKAGE_DIR\n\
     ekdys-cli package check-update PACKAGE_DIR [--sha256 PACKAGE_SHA256]\n\
     ekdys-cli package verify PACKAGE_DIR PACKAGE_SHA256\n\
     ekdys-cli package verify ARCHIVE_TAR_GZ PACKAGE_SHA256 --archive ARCHIVE_SHA256\n\
     ekdys-cli package verify PACKAGE_DIR --release RELEASE_JSON SIGNATURE_HEX RELEASE_PUBLIC_KEY RELEASE_HASH RELEASE_SEQUENCE\n\
     ekdys-cli package verify ARCHIVE_TAR_GZ --archive --release RELEASE_JSON SIGNATURE_HEX RELEASE_PUBLIC_KEY RELEASE_HASH RELEASE_SEQUENCE\n";
const PACKAGE_DIGEST_HELP: &str = "PACKAGE_SHA256 identifies the manifest and script; the manifest records each resource digest.\n\
     ARCHIVE_SHA256 covers every byte of the .tar.gz file. Supply expected digests from a trusted source.\n";

fn package_command(args: &[OsString]) -> Result<(), &'static str> {
    if matches!(args, [help] if help == "--help")
        || matches!(args, [command, help] if help == "--help" && (command == "fingerprint" || command == "verify"
            || command == "check-update" || (cfg!(any(unix, windows)) && command == "install")))
    {
        #[cfg(any(unix, windows))]
        const PLATFORM_HELP: &str = "ekdys-cli package install local SOURCE_DIR NEW_DEST PACKAGE_SHA256\n\
             ekdys-cli package install local ARCHIVE_TAR_GZ NEW_DEST PACKAGE_SHA256 --archive ARCHIVE_SHA256\n\
             ekdys-cli package install local ARCHIVE_TAR_GZ NEW_DEST --release RELEASE_JSON SIGNATURE_HEX RELEASE_PUBLIC_KEY RELEASE_HASH RELEASE_SEQUENCE\n\
             ekdys-cli package install github RELEASE_URL client|server NEW_DEST PACKAGE_SHA256\n\
             RELEASE_URL selects a published GitHub plugin release tag.\n\
             NEW_DEST must not exist; its parent must be private and owned by the current user.\n\
             Install writes the verified files to NEW_DEST. Enabling a plugin and granting permissions are separate actions.\n";
        #[cfg(not(any(unix, windows)))]
        const PLATFORM_HELP: &str = "";
        return write_stdout(format_args!(
            "{PACKAGE_INSPECTION_HELP}{PLATFORM_HELP}{PACKAGE_DIGEST_HELP}"
        ));
    }

    match args {
        [command, directory, options @ ..] if command == "check-update" => {
            use ekdys_cli::packages::{Control, check_directory_update};

            let expected = match options {
                [] => None,
                [flag, expected] if flag == "--sha256" => Some(package_argument(expected)?),
                _ => return Err(PACKAGE_ARGUMENTS_INVALID),
            };
            let report =
                check_directory_update(Path::new(directory), expected, &Control::new(&|| false))?;
            return write_stdout(format_args!("{report}\n"));
        }
        [command, directory] if command == "fingerprint" => {
            let digest = ekdys_package::directory_sha256(Path::new(directory))?;
            return write_stdout(format_args!("{digest}\n"));
        }
        [command, directory, expected]
            if command == "verify" && expected != "--release" && expected != "--archive" =>
        {
            let expected = expected.to_str().ok_or("package_arguments_invalid")?;
            Package::read(Path::new(directory))?.require_sha256(expected)?;
        }
        [command, path, package_sha256, format, archive_sha256]
            if command == "verify"
                && format == "--archive"
                && package_sha256 != "--release"
                && package_sha256 != "--archive" =>
        {
            read_inspected_package(
                Path::new(path),
                true,
                Some(package_sha256),
                Some(archive_sha256),
            )?;
        }
        [command, path, options @ ..] if command == "verify" => {
            verify_signed_package(Path::new(path), options)?;
        }
        #[cfg(any(unix, windows))]
        [command, ..] if command == "install" => return package_install_command(args),
        #[cfg(not(any(unix, windows)))]
        [command, ..] if command == "install" => {
            return Err("package_operation_unavailable");
        }
        _ => return Err(PACKAGE_ARGUMENTS_INVALID),
    }
    write_stdout(format_args!("package_verified\n"))
}

const PACKAGE_ARGUMENTS_INVALID: &str = "package_arguments_invalid: use ekdys-cli package --help";

fn verify_signed_package(path: &Path, options: &[OsString]) -> Result<(), &'static str> {
    use ekdys_cli::package_release::read_release;
    use ekdys_package::release::ReleaseSelection;

    let deadline = Instant::now() + ekdys_cli::PACKAGE_OPERATION_TIMEOUT;
    let check = || {
        (Instant::now() < deadline)
            .then_some(())
            .ok_or("package_deadline_exceeded")
    };
    let archive = options.first().is_some_and(|option| option == "--archive");
    let options = if archive { &options[1..] } else { options };
    let [
        format,
        metadata,
        signature,
        public_key,
        release_hash,
        sequence,
    ] = options
    else {
        return Err(PACKAGE_ARGUMENTS_INVALID);
    };
    if format != "--release" {
        return Err(PACKAGE_ARGUMENTS_INVALID);
    }
    let selected = ReleaseSelection::new(
        package_argument(public_key)?,
        package_argument(release_hash)?,
        package_argument(sequence)?,
    )?;
    let release = read_release(
        Path::new(metadata),
        package_argument(signature)?,
        &selected,
        &check,
    )?;
    if archive {
        release.load_archive(path, &check)?;
    } else {
        release.verify_package(&Package::read(path)?)?;
    }
    release.require_current()?;
    check()
}

fn package_argument(value: &OsStr) -> Result<&str, &'static str> {
    value.to_str().ok_or("package_arguments_invalid")
}

#[cfg(any(unix, windows))]
fn package_install_command(args: &[OsString]) -> Result<(), &'static str> {
    use ekdys_cli::packages::{self, Control};
    use package_argument as text;
    let control = Control::new(&|| false);
    match args {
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
        [command, origin, url, target, destination, expected]
            if command == "install" && origin == "github" =>
        {
            packages::install_release(
                text(url)?,
                text(target)?,
                Path::new(destination),
                text(expected)?,
                &control,
            )?;
        }
        _ => return Err(PACKAGE_ARGUMENTS_INVALID),
    }
    // Output failure cannot roll back a publication or authorize a retry.
    write_stdout(format_args!("package_published\n")).map_err(|_| "package_publication_unknown")
}

#[cfg(test)]
mod tests;
