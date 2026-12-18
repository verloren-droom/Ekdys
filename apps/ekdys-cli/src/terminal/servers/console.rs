//! Foreground user interaction over the shared confidential terminal owner.
//! The original Registry alone selects destinations and publishes ciphertext.
use super::super::write_stdout;
use ekdys_cli::servers::{Change, Control, Prepared, Registry, RegistryKey, ServerProfile};
use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_package::Package;
use ekdys_private::{
    files,
    terminal::{Console, summary},
};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::Value;
use std::{
    ffi::OsString,
    path::Path,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;
mod account;

const USAGE: &str = "ekdys-cli server terminal [--log NEW_FILE] init ABSOLUTE_RECORD\n\
ekdys-cli server terminal [--log NEW_FILE] change ABSOLUTE_RECORD PROFILE CURRENT_SHA256\n\
ekdys-cli server terminal [--log NEW_FILE] show ABSOLUTE_RECORD PROFILE CURRENT_SHA256\n\
ekdys-cli server terminal [--log NEW_FILE] probe ABSOLUTE_RECORD PROFILE CURRENT_SHA256\n\
ekdys-cli server terminal [--log NEW_FILE] login-password|login-password-only|login-device|register-device|revoke-device|rotate-password ABSOLUTE_RECORD PROFILE CURRENT_SHA256\n\
ekdys-cli server terminal [--log NEW_FILE] manage|register|registration-status|recover|change-email ABSOLUTE_RECORD PROFILE CURRENT_SHA256\n\
Use an existing private parent directory and your own foreground private terminal.\n\
Configuration and roots are never read from argv, environment or stdin.\n\
The health probe checks the server transport. Account commands authenticate separately.\n\
login-password uses a client certificate. login-password-only verifies the selected server over TLS and uses the account password.\n\
No automatic retry, alternate server or P2P fallback.\n";

fn text(value: &OsString) -> Result<&str, &'static str> {
    value.to_str().ok_or("server_arguments_invalid")
}

pub(super) fn run(args: &[OsString]) -> Result<(), &'static str> {
    if args.len() == 1 && args[0] == "--help" {
        return write_stdout(format_args!("{USAGE}"));
    }
    let (log, args) = summary::split(args);
    let [operation, record, rest @ ..] = args else {
        return Err("server_arguments_invalid");
    };
    let operation = text(operation)?;
    let selected = match (operation, rest) {
        ("init", []) => None,
        (
            "change"
            | "show"
            | "probe"
            | "manage"
            | "login-password"
            | "login-password-only"
            | "login-device"
            | "register-device"
            | "revoke-device"
            | "rotate-password"
            | "register"
            | "registration-status"
            | "recover"
            | "change-email",
            [profile, expected],
        ) => {
            let profile = text(profile)?;
            let expected = text(expected)?;
            if parse_hex::<32>(profile).is_none_or(|p| p == [0; 32])
                || parse_hex::<32>(expected).is_none()
            {
                return Err("server_arguments_invalid");
            }
            Some((profile, expected))
        }
        _ => return Err("server_arguments_invalid"),
    };
    let record = Path::new(record);
    if !record.is_absolute() || record.file_name().is_none() {
        return Err("server_arguments_invalid");
    }
    summary::run(log, "client", operation, || {
        execute(operation, record, selected)
    })
}

fn execute(
    operation: &str,
    record: &Path,
    selected: Option<(&str, &str)>,
) -> Result<(), &'static str> {
    let mut terminal = Console::open(Duration::from_secs(900))?;
    let result = (|| {
        terminal.confirm(
            "Use your own private terminal, with recording/sharing disabled. Secret deliveries stay in terminal scrollback.\nType PRIVATE to continue (all input has no echo): ",
            "PRIVATE",
        )?;
        if let Some((profile, expected)) = selected {
            let root = terminal.line(
                "Configuration root (64 hex, from independent custody): ",
                64,
            )?;
            let key = parse_hex(&root)
                .map(Zeroizing::new)
                .ok_or("server_registry_key_invalid")?;
            operate(
                &terminal,
                record,
                profile,
                Some(expected),
                RegistryKey::new(key)?,
                operation,
            )
        } else {
            terminal.confirm(
                "Create a new encrypted registry at the explicit record path? Type CREATE: ",
                "CREATE",
            )?;
            let root = random()?;
            let profile = encode_hex(&*random()?);
            let encoded = Zeroizing::new(encode_hex(&*root));
            terminal.show(b"Save root and profile independently in your password manager; no key file is created.\nConfiguration root: ")?;
            terminal.show(encoded.as_bytes())?;
            terminal.show(format!("\nProfile: {profile}\n").as_bytes())?;
            terminal.confirm(
                "Confirm independently saved root and profile. Type SAVED: ",
                "SAVED",
            )?;
            operate(
                &terminal,
                record,
                &profile,
                None,
                RegistryKey::new(root)?,
                operation,
            )
        }
    })();
    let mutates = matches!(
        operation,
        "init"
            | "change"
            | "register-device"
            | "revoke-device"
            | "rotate-password"
            | "register"
            | "recover"
            | "change-email"
    );
    finish(result, terminal.restore(), mutates, Cleanup::Terminal)
}

enum Cleanup {
    Terminal,
    Registry,
}

fn finish(
    result: Result<(), &'static str>,
    closed: Result<(), &'static str>,
    mutates: bool,
    owner: Cleanup,
) -> Result<(), &'static str> {
    let (failed, unknown) = match owner {
        Cleanup::Terminal => (
            "server_terminal_cleanup_failed",
            "server_terminal_unknown_cleanup_failed",
        ),
        Cleanup::Registry => (
            "server_registry_cleanup_failed",
            "server_registry_unknown_cleanup_failed",
        ),
    };
    match (result, closed) {
        (result, Ok(())) => result,
        (Err(error), Err(_)) if error.contains("unknown") => Err(unknown),
        (Ok(()), Err(_)) if mutates => Err(unknown),
        (_, Err(_)) => Err(failed),
    }
}

fn random() -> Result<Zeroizing<[u8; 32]>, &'static str> {
    let mut value = Zeroizing::new([0; 32]);
    SystemRandom::new()
        .fill(&mut *value)
        .map_err(|_| "server_random_failed")?;
    if *value == [0; 32] {
        return Err("server_random_failed");
    }
    Ok(value)
}

fn display(terminal: &Console, value: &Value) -> Result<(), &'static str> {
    // JSON encoding escapes declared strings; never interpolate plugin text as
    // terminal control sequences. No result or configuration goes to stdout.
    let json = Zeroizing::new(serde_json::to_vec(value).map_err(|_| "server_result_invalid")?);
    terminal.show(&json)?;
    terminal.show(b"\n")
}

fn package(terminal: &Console) -> Result<Package, &'static str> {
    let path = terminal.line("Admitted client package directory: ", 4096)?;
    Package::read(Path::new(path.as_str()))
}

fn profile(terminal: &Console) -> Result<ServerProfile, &'static str> {
    let id = terminal.line("Local server ID: ", 64)?;
    let origin = terminal.line("HTTPS origin (no path/query/fragment): ", 270)?;
    let address = terminal.line("Independently selected IPv4: ", 15)?;
    let certificate = terminal.line("Independently selected leaf certificate SHA256: ", 64)?;
    let crl_sha256 = terminal.line("Independently selected CRL file SHA256: ", 64)?;
    let roots_path = terminal.line("Independent public roots PEM file: ", 4096)?;
    let crls_path = terminal.line("Independent public CRL PEM file: ", 4096)?;
    let roots = Zeroizing::new(
        files::read(Path::new(roots_path.as_str()), 32768, false)
            .map_err(|_| "server_roots_invalid")?,
    );
    let crls = Zeroizing::new(
        files::read(Path::new(crls_path.as_str()), 32768, false)
            .map_err(|_| "server_revocation_invalid")?,
    );
    ServerProfile::new(
        &id,
        &origin,
        address.parse().map_err(|_| "server_address_invalid")?,
        &certificate,
        &crl_sha256,
        std::str::from_utf8(&roots).map_err(|_| "server_roots_invalid")?,
        std::str::from_utf8(&crls).map_err(|_| "server_revocation_invalid")?,
    )
}

fn operate(
    terminal: &Console,
    path: &Path,
    profile_id: &str,
    expected: Option<&str>,
    key: RegistryKey,
    operation: &str,
) -> Result<(), &'static str> {
    let cancelled = || terminal.check().is_err();
    let control = Control::new(terminal.deadline(), &cancelled);
    let mut registry = match expected {
        Some(expected) => Registry::open(path, profile_id, expected, key, &control)?,
        None => Registry::initialize(path, profile_id, key, &control)?,
    };
    if account::handles(operation) {
        let result = account::run(terminal, &registry, operation);
        return finish(
            result,
            registry.close(),
            matches!(
                operation,
                "register-device"
                    | "revoke-device"
                    | "rotate-password"
                    | "register"
                    | "recover"
                    | "change-email"
            ),
            Cleanup::Registry,
        );
    }
    let mut committed = false;
    let result = (|| {
        if operation == "show" {
            return registry.details(&control);
        }
        if operation == "probe" {
            let package = package(terminal)?;
            let instance = terminal.line("Plugin instance: ", 64)?;
            let deadline = (Instant::now() + Duration::from_secs(15)).min(terminal.deadline());
            return registry.probe(&package, &instance, &Control::new(deadline, &cancelled));
        }
        let result = if operation == "init" {
            publish(terminal, registry.prepare(None, &control)?, &control)
        } else {
            change(terminal, &mut registry, &control)
        }?;
        committed = true;
        Ok(result)
    })();
    let closed = registry.close();
    let value = match (result, closed) {
        (Ok(value), Ok(())) => value,
        (Err(error), Ok(())) => return Err(error),
        (Err(error), Err(_)) if error.contains("unknown") => {
            return Err("server_registry_unknown_cleanup_failed");
        }
        (_, Err(_)) if committed => return Err("server_registry_unknown_cleanup_failed"),
        (_, Err(_)) => return Err("server_registry_cleanup_failed"),
    };
    display(terminal, &value).map_err(|error| {
        if committed {
            "server_registry_unknown"
        } else {
            error
        }
    })
}

fn publish(
    terminal: &Console,
    prepared: Prepared<'_>,
    control: &Control<'_>,
) -> Result<Value, &'static str> {
    display(terminal, &prepared.details())?;
    let confirmation = terminal.line(
        "Independently save then paste the exact candidate sha256 to publish: ",
        64,
    )?;
    prepared.commit(&confirmation, control)
}

fn change(
    terminal: &Console,
    registry: &mut Registry,
    control: &Control<'_>,
) -> Result<Value, &'static str> {
    let action = terminal.line(
        "Change operation (add/replace/default/bind/unbind/remove): ",
        7,
    )?;
    match action.as_str() {
        "add" => publish(
            terminal,
            registry.prepare(Some(Change::Add(profile(terminal)?)), control)?,
            control,
        ),
        "replace" => {
            terminal.show(b"Replace the existing ID's complete target and trust; all references follow the confirmed replacement. No account or permission transfers.\n")?;
            publish(
                terminal,
                registry.prepare(Some(Change::Replace(profile(terminal)?)), control)?,
                control,
            )
        }
        "default" => {
            let server = terminal.line("Default server ID (Enter to clear): ", 64)?;
            let default = if server.is_empty() {
                None
            } else {
                Some(server.as_str())
            };
            publish(
                terminal,
                registry.prepare(Some(Change::Default(default)), control)?,
                control,
            )
        }
        "bind" => {
            let package = package(terminal)?;
            let instance = terminal.line("Plugin instance: ", 64)?;
            let target = terminal.line("Target server ID, default, or local: ", 64)?;
            publish(
                terminal,
                registry.prepare(
                    Some(Change::Bind {
                        package: &package,
                        instance: &instance,
                        destination: &target,
                    }),
                    control,
                )?,
                control,
            )
        }
        "unbind" => {
            let instance = terminal.line("Plugin instance to follow host default: ", 64)?;
            publish(
                terminal,
                registry.prepare(Some(Change::Unbind(&instance)), control)?,
                control,
            )
        }
        "remove" => {
            let server = terminal.line("Unreferenced server ID to remove: ", 64)?;
            publish(
                terminal,
                registry.prepare(Some(Change::Remove(&server)), control)?,
                control,
            )
        }
        _ => Err("server_change_invalid"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Cleanup, finish};
    #[test]
    fn cleanup_preserves_possible_commit_and_reports_ordinary_failure_separately() {
        let failed = Err("terminal_restore_set_failed_operation_unknown");
        assert_eq!(
            finish(Ok(()), failed, true, Cleanup::Registry),
            Err("server_registry_unknown_cleanup_failed")
        );
        assert_eq!(
            finish(Ok(()), failed, true, Cleanup::Terminal),
            Err("server_terminal_unknown_cleanup_failed")
        );
        assert_eq!(
            finish(
                Err("peer_account_password_rotation_unknown"),
                failed,
                false,
                Cleanup::Terminal
            ),
            Err("server_terminal_unknown_cleanup_failed")
        );
        assert_eq!(
            finish(Ok(()), failed, false, Cleanup::Terminal),
            Err("server_terminal_cleanup_failed")
        );
        assert_eq!(
            finish(Err("terminal_cancelled"), Ok(()), true, Cleanup::Terminal),
            Err("terminal_cancelled")
        );
    }
}
