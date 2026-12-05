//! Explicit cold publication of the selected admitted packages. Secret input
//! stays in the original pipe owner; no worker or listener is constructed.

use super::startup::PackagePaths;
use super::*;
use ekdys_server::package_publication::PackagePublication;
use std::ffi::OsString;

const PACKAGE_USAGE: &str = concat!(
    "usage: ekdys-server (--publish-packages|--recover-packages) CONFIG CHECKPOINT ROOT OLD_HASH NEW_HASH --authorization-state STATE STATE_HASH [APP [EXT]]\n",
    "stdin: authorization key32 + bounded signed candidate envelope + EOF (FIFO)\n",
    "Stop the previous persistent service first; publication never restores grants.\n",
);

pub(super) fn command(arguments: &[OsString]) -> Option<Result<(), &'static str>> {
    let mode = arguments.first()?;
    if mode == "--help-packages" {
        return Some(if arguments.len() == 1 {
            write_stdout(format_args!("{PACKAGE_USAGE}"))
        } else {
            Err(USAGE)
        });
    }
    if mode != "--publish-packages" && mode != "--recover-packages" {
        return None;
    }
    Some(execute(arguments))
}

pub(super) fn selection(
    arguments: &[OsString],
) -> Result<(StateArguments<'_>, Option<PackagePaths<'_>>), &'static str> {
    let [_, _, _, _, _, _, remaining @ ..] = arguments else {
        return Err(USAGE);
    };
    let (state, remaining) = StateArguments::parse(remaining)?;
    let packages = match remaining {
        [] => None,
        [application, extension @ ..] if extension.len() <= 1 => {
            Some(PackagePaths::from_paths(application, extension.first()))
        }
        _ => return Err(USAGE),
    };
    Ok((state.ok_or(USAGE)?, packages))
}

fn execute(arguments: &[OsString]) -> Result<(), &'static str> {
    let (state, packages) = selection(arguments)?;
    let [
        mode,
        configuration,
        checkpoint,
        root,
        old_hash,
        new_hash,
        ..,
    ] = arguments
    else {
        unreachable!("checked publication")
    };
    let old_hash = old_hash.to_str().ok_or("invalid_configuration_hash")?;
    let new_hash = new_hash.to_str().ok_or("invalid_configuration_hash")?;
    let trust = BootstrapTrust::from_hex(root.to_str().ok_or("invalid_bootstrap_key")?, old_hash)?;
    let publication = CredentialPublication::new(&trust, new_hash)?;
    if old_hash == new_hash {
        return Err("authorization_replacement_unchanged");
    }
    let configuration = Path::new(configuration);
    let checkpoint = Path::new(checkpoint);
    ekdys_server::authorization::state::validate_location(state.path, configuration, checkpoint)?;
    let key = read_authorization_key(false)?;
    let mut input = Zeroizing::new([0u8; MAX_BOOTSTRAP_BYTES + 1]);
    let size = read_pipe_input(input.as_mut(), PipeInput::Publication)?;
    let raw = std::str::from_utf8(&input[..size]).map_err(|_| "invalid_publication_input")?;
    let packages = packages.map(PackagePaths::load).transpose()?;
    let packages = PackagePublication::new(publication, packages, state.path, state.hash, &key)?;
    let result = if mode == "--publish-packages" {
        packages.publish(configuration, checkpoint, raw)?;
        "packages_published"
    } else {
        packages.recover(configuration, checkpoint, raw)?;
        "packages_recovered"
    };
    write_stdout(format_args!("{result} {new_hash}\n"))
        .map_err(|_| "credential_publication_unknown")
}
