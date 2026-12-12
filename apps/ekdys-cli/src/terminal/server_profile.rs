use super::{
    account_transport::{with_channel, with_decisions},
    execution::worker_path,
    write_stdout,
};
use ekdys_cli::account_channel::{PluginRuntime, PreparedLogin, manage, register};
use ekdys_cli::server_profile::{
    Control, INSPECTION_TIMEOUT, MAX_PROFILE_BYTES, PROBE_TIMEOUT, ServerProfile,
    public_profile_response,
};
use std::{
    ffi::OsString,
    io::{self, Read},
    path::Path,
    time::Instant,
};

const USAGE: &str = "ekdys-cli server check-public PROFILE_JSON\n\
    ekdys-cli server public-profile inspect | public-profile check ORIGIN | public-profile discover ORIGIN\n\
    public-profile reads only public profile JSON from stdin.\n\
    ekdys-cli server register-public CONNECTION_SHA256\n\
    ekdys-cli server connect-public-account CONNECTION_SHA256 [--protected-approvals]\n\
    ekdys-cli server manage-public CONNECTION_SHA256\n\
    Check a public server profile supplied by your deployment administrator.\n";

pub(super) fn run(args: &[OsString]) -> Result<(), &'static str> {
    match args {
        [help] if help == "--help" => {
            write_stdout(format_args!("{USAGE}"))?;
            #[cfg(unix)]
            super::servers::run(args)?;
            Ok(())
        }
        [command, help] if command == "check-public" && help == "--help" => {
            write_stdout(format_args!("{USAGE}"))
        }
        [command, path] if command == "check-public" => check_public(Path::new(path)),
        [command, ..] if command == "check-public" => Err("server_arguments_invalid"),
        [command, operation] if command == "public-profile" && operation == "inspect" => {
            public_profile(None, false)
        }
        [command, operation, origin]
            if command == "public-profile" && (operation == "check" || operation == "discover") =>
        {
            let origin = origin.to_str().ok_or("server_arguments_invalid")?;
            public_profile(Some(origin), operation == "discover")
        }
        [command, ..] if command == "public-profile" => Err("server_arguments_invalid"),
        [command, digest] if command == "register-public" => {
            let digest = digest.to_str().ok_or("server_arguments_invalid")?;
            with_channel(digest, |cipher, channel| register(digest, cipher, channel))
        }
        [command, ..] if command == "register-public" => Err("server_arguments_invalid"),
        [command, digest, options @ ..]
            if command == "connect-public-account"
                && (options.is_empty()
                    || matches!(options, [flag] if flag == "--protected-approvals")) =>
        {
            let digest = digest.to_str().ok_or("server_arguments_invalid")?;
            with_channel(digest, |cipher, channel| {
                let login = PreparedLogin::read(digest, cipher, channel)?;
                let library = login.library().map(Path::to_owned);
                with_decisions(!options.is_empty(), library.as_deref(), |decisions| {
                    let runtime = library.as_ref().map(|_| PluginRuntime {
                        worker_path,
                        decisions,
                    });
                    login.run(runtime, cipher, channel)
                })
            })
        }
        [command, ..] if command == "connect-public-account" => Err("server_arguments_invalid"),
        [command, digest] if command == "manage-public" => {
            let digest = digest.to_str().ok_or("server_arguments_invalid")?;
            with_channel(digest, |cipher, channel| manage(digest, cipher, channel))
        }
        [command, ..] if command == "manage-public" => Err("server_arguments_invalid"),
        #[cfg(unix)]
        _ => super::servers::run(args),
        #[cfg(windows)]
        _ => Err("server_operation_unavailable"),
    }
}

fn public_profile(
    expected_origin: Option<&str>,
    discover_services: bool,
) -> Result<(), &'static str> {
    let budget = if expected_origin.is_some() {
        PROBE_TIMEOUT
    } else {
        INSPECTION_TIMEOUT
    };
    let control = Control::new(Instant::now() + budget, &|| false);
    let bytes = read_profile(io::stdin().lock())?;
    let receipt = public_profile_response(&bytes, expected_origin, discover_services, &control)?;
    control.check()?;
    write_stdout(format_args!("{receipt}\n"))
}

fn check_public(path: &Path) -> Result<(), &'static str> {
    let control = Control::new(Instant::now() + PROBE_TIMEOUT, &|| false);
    let (file, metadata) =
        ekdys_private::files::open_public(path).map_err(|_| "server_profile_unreadable")?;
    if metadata.len() > MAX_PROFILE_BYTES as u64 {
        return Err("server_profile_size");
    }
    let bytes = read_profile(file)?;
    control.check()?;
    let profile = ServerProfile::parse_export(&bytes)?;
    control.check()?;
    let result = profile.check_public_connection(&control);
    control.check()?;
    result?;
    let result = serde_json::json!({"origin":profile.origin(), "transport":"ready"});
    write_stdout(format_args!("{result}\n"))
}

fn read_profile(input: impl Read) -> Result<Vec<u8>, &'static str> {
    let mut bytes = Vec::new();
    input
        .take((MAX_PROFILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "server_profile_unreadable")?;
    Ok(bytes)
}
