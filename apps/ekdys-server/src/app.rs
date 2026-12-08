use crate::control::{ControlInput, ControlRead};
use ekdys_core::{Capability, Manifest, Permission};
use ekdys_executor::CancellationSignal;
use ekdys_server::{
    ServerError,
    actor::{self, CONTROL_REPLY_TIMEOUT, Control, ControlAction, ControlSender},
    authorization::control::{
        ControlChallenge, ControlIdentity, MAX_CONTROL_REQUEST_BYTES, sign_control,
    },
    authorization::policy::AuthorizationPolicy,
    authorization::sealed::AuthorizationKey,
    bootstrap::credentials::{
        BootstrapTrust, MAX_BOOTSTRAP_BYTES, MAX_PAYLOAD_BYTES, seal_authorization_payload,
        sign_bootstrap, valid_subject_id,
    },
    bootstrap::provider::StartupProviderTrust,
    bootstrap::publication::{
        CredentialMatch, CredentialPublication, initialize_checkpoint, load_configuration,
    },
    engine::{Engine, Evaluation, PreparedPlugins, StartupAuthorization, application_capability},
    net::{Config, Net, SessionControl},
    queue::{QueueMetrics, bounded},
};
use nix::{
    errno::Errno,
    sys::stat::{SFlag, fstat},
    unistd::read,
};
#[cfg(test)]
use std::sync::mpsc;
use std::{
    fmt,
    io::{self, Write},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::net::UnixStream,
    },
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

mod accounts;
mod authorization_history;
mod current;
mod package_publication;
mod persistent_authorization;
mod protected_credentials;
mod startup;
mod startup_config;
mod startup_publication;
mod startup_retirement;
#[cfg(all(feature = "sqlcipher", unix))]
mod storage;
use persistent_authorization::{PermissionCommand, PersistentAuthorization, StateArguments};

const USAGE: &str = concat!(
    "usage: ekdys-server MODE\n",
    "update|current --help\n",
    "P=CONFIG CHECKPOINT ROOT\n",
    "--serve [STORAGE_OPTIONS] CERT KEY P HASH WORKER APP [EXT]\n",
    "--serve-config FILE EXPECTED_SHA256\n",
    "--check-config CERT KEY P HASH [--packages APP [EXT]]\n",
    "--initialize-credentials P HASH\n",
    "(--publish-credentials|--recover-credentials|--reconcile-credentials|--publish-authorization|--recover-authorization) P OLD_HASH NEW_HASH\n",
    "--help-packages|--help-accounts\n",
    "--seal-authorization ROOT REV\n",
    "(--sign-bootstrap|--sign-control)\n",
    "prefix: --authorization-state STATE HASH | --startup-credentials FILE HASH ID STATE\n",
    "MODE --startup-provider PUBLIC_KEY ...\n",
    "--help-startup|--help-media\n",
    "(--initialize-authorization-state|--recover-authorization-state) P HASH STATE [OLD NEW]\n",
    "(--archive-authorization-state|--prepare-authorization-rotation) P HASH STATE HASH ARCHIVE\n",
    "--commit-authorization-rotation P HASH STATE OLD NEW ARCHIVE\n",
    "--transfer-authorization-archive P HASH STATE SHASH AHASH SRC DST\n",
    "--help-storage|--help-authorization-history|--help-startup-retirement",
);

fn write_stdout(arguments: fmt::Arguments<'_>) -> Result<(), &'static str> {
    let mut stdout = io::stdout().lock();
    stdout
        .write_fmt(arguments)
        .and_then(|_| stdout.flush())
        .map_err(|_| "control_io")
}

enum PipeInput {
    Signing,
    Publication,
}

fn read_pipe_input(input: &mut [u8], purpose: PipeInput) -> Result<usize, &'static str> {
    let (unavailable, requires_pipe, invalid, minimum_bytes) = match purpose {
        PipeInput::Signing => (
            "signing_input_unavailable",
            "signing_input_requires_pipe",
            "invalid_signing_input",
            33,
        ),
        PipeInput::Publication => (
            "publication_input_unavailable",
            "publication_input_requires_pipe",
            "invalid_publication_input",
            1,
        ),
    };
    let stdin = io::stdin();
    if let Some(files) = ekdys_server::current::files::active() {
        use std::io::Read;
        let mut source = ekdys_executor::local_channel::LocalChannel::new(stdin.as_fd())?;
        source.deadline = source.deadline.min(files.deadline()?);
        let mut size = 0;
        while size < input.len() {
            files.check()?;
            let count = source.read(&mut input[size..]).map_err(|_| unavailable)?;
            if count == 0 {
                break;
            }
            size += count;
        }
        if size < minimum_bytes || size == input.len() {
            return Err(invalid);
        }
        files.check()?;
        return Ok(size);
    }
    let status = fstat(&stdin).map_err(|_| unavailable)?;
    if SFlag::from_bits_truncate(status.st_mode) & SFlag::S_IFMT != SFlag::S_IFIFO {
        return Err(requires_pipe);
    }
    let mut size = 0;
    while size < input.len() {
        // Borrow the descriptor directly: std's shared stdin buffer must not
        // receive an additional, unowned copy of the signing seed.
        let count = match read(&stdin, &mut input[size..]) {
            Ok(count) => count,
            Err(Errno::EINTR) => continue,
            Err(_) => return Err(unavailable),
        };
        if count == 0 {
            break;
        }
        size += count;
    }
    if size < minimum_bytes || size == input.len() {
        return Err(invalid);
    }
    Ok(size)
}

fn sign_bootstrap_input() -> Result<(), &'static str> {
    // Each explicit signer owns its fixed input buffer; the common descriptor
    // adapter borrows it without retaining or reallocating secret bytes.
    let mut input = Zeroizing::new([0u8; 32 + MAX_PAYLOAD_BYTES + 1]);
    let size = read_pipe_input(input.as_mut(), PipeInput::Signing)?;
    let seed = input[..32]
        .try_into()
        .map_err(|_| "invalid_signing_input")?;
    let payload = std::str::from_utf8(&input[32..size]).map_err(|_| "invalid_signing_input")?;
    let signature = sign_bootstrap(seed, payload)?;
    let encoded = serde_json::to_string(&signature).map_err(|_| "bootstrap_signing_failed")?;
    write_stdout(format_args!("{encoded}\n"))
}

fn sign_control_input() -> Result<(), &'static str> {
    let mut input = Zeroizing::new([0u8; 32 + MAX_CONTROL_REQUEST_BYTES + 1]);
    let size = read_pipe_input(input.as_mut(), PipeInput::Signing)?;
    let seed = input[..32]
        .try_into()
        .map_err(|_| "invalid_signing_input")?;
    let request = std::str::from_utf8(&input[32..size]).map_err(|_| "invalid_signing_input")?;
    let signature = sign_control(seed, request)?;
    let encoded = serde_json::to_string(&signature).map_err(|_| "control_signing_failed")?;
    write_stdout(format_args!("{encoded}\n"))
}

fn read_authorization_key(require_eof: bool) -> Result<AuthorizationKey, &'static str> {
    read_authorization_key_bytes(require_eof).map(AuthorizationKey::new)
}

enum SecretInput {
    AuthorizationKey,
    StartupProvider,
}

fn read_authorization_key_bytes(require_eof: bool) -> Result<Zeroizing<[u8; 32]>, &'static str> {
    read_secret_input(require_eof, SecretInput::AuthorizationKey)
}

fn read_secret_input<const BYTES: usize>(
    require_eof: bool,
    purpose: SecretInput,
) -> Result<Zeroizing<[u8; BYTES]>, &'static str> {
    let (unavailable, requires_pipe, invalid) = match purpose {
        SecretInput::AuthorizationKey => (
            "authorization_key_unavailable",
            "authorization_key_requires_pipe",
            "invalid_authorization_key",
        ),
        SecretInput::StartupProvider => (
            "startup_provider_unavailable",
            "startup_provider_requires_pipe",
            "invalid_startup_provider_response",
        ),
    };
    crate::pipe_input::read_exact([unavailable, requires_pipe, invalid], require_eof)
}

fn seal_authorization_input(root: &str, revision: &str) -> Result<(), &'static str> {
    // Reject malformed public arguments before requesting any secret input.
    if root.len() != 64
        || !root
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err("invalid_bootstrap_key");
    }
    let revision = revision
        .parse::<u64>()
        .ok()
        .filter(|revision| *revision != 0)
        .ok_or("authorization_revision_invalid")?;
    let key = read_authorization_key(false)?;
    let mut input = Zeroizing::new([0; MAX_PAYLOAD_BYTES + 1]);
    let size = read_pipe_input(input.as_mut(), PipeInput::Publication)?;
    let payload = std::str::from_utf8(&input[..size]).map_err(|_| "invalid_credentials")?;
    let sealed = seal_authorization_payload(root, payload, &key, revision)?;
    write_stdout(format_args!("sealed_authorization {sealed}\n"))
}

#[derive(Clone, Copy)]
enum CredentialWrite {
    Publish,
    Recover,
    PublishAuthorization,
    RecoverAuthorization,
}

fn write_credentials_input(
    path: &Path,
    checkpoint: &Path,
    trusted_key: &str,
    expected_old_hash: &str,
    expected_new_hash: &str,
    action: CredentialWrite,
) -> Result<(), &'static str> {
    let trust = BootstrapTrust::from_hex(trusted_key, expected_old_hash)?;
    let publication = CredentialPublication::new(&trust, expected_new_hash)?;
    let key = match action {
        CredentialWrite::PublishAuthorization | CredentialWrite::RecoverAuthorization => {
            Some(read_authorization_key(false)?)
        }
        _ => None,
    };
    let mut input = Zeroizing::new([0u8; MAX_BOOTSTRAP_BYTES + 1]);
    let size = read_pipe_input(input.as_mut(), PipeInput::Publication)?;
    let raw = std::str::from_utf8(&input[..size]).map_err(|_| "invalid_publication_input")?;
    let result = match action {
        CredentialWrite::Publish => {
            publication.publish(path, checkpoint, raw)?;
            "configuration_published"
        }
        CredentialWrite::Recover => {
            publication.recover(path, checkpoint, raw)?;
            "configuration_recovered"
        }
        CredentialWrite::PublishAuthorization => {
            publication.publish_with_authorization_key(
                path,
                checkpoint,
                raw,
                key.as_ref().ok_or("authorization_key_required")?,
            )?;
            "configuration_published"
        }
        CredentialWrite::RecoverAuthorization => {
            publication.recover_with_authorization_key(
                path,
                checkpoint,
                raw,
                key.as_ref().ok_or("authorization_key_required")?,
            )?;
            "configuration_recovered"
        }
    };
    // Installation has completed. A lost response cannot imply no commit.
    write_stdout(format_args!("{result} {expected_new_hash}\n"))
        .map_err(|_| "credential_publication_unknown")
}

fn reconcile_credentials(
    path: &Path,
    checkpoint: &Path,
    trusted_key: &str,
    expected_old_hash: &str,
    expected_new_hash: &str,
) -> Result<(), &'static str> {
    let trust = BootstrapTrust::from_hex(trusted_key, expected_old_hash)?;
    let publication = CredentialPublication::new(&trust, expected_new_hash)?;
    let (state, hash) = match publication.reconcile(path, checkpoint)? {
        CredentialMatch::Previous => ("old", expected_old_hash),
        CredentialMatch::Proposed => ("new", expected_new_hash),
        CredentialMatch::Same => ("same", expected_new_hash),
    };
    // A lost observation leaves the caller's previous uncertainty unresolved.
    write_stdout(format_args!("configuration_reconciled {state} {hash}\n"))
        .map_err(|_| "credential_reconciliation_unknown")
}

fn initialize_credentials(
    path: &Path,
    checkpoint: &Path,
    trusted_key: &str,
    expected_hash: &str,
) -> Result<(), &'static str> {
    let trust = BootstrapTrust::from_hex(trusted_key, expected_hash)?;
    initialize_checkpoint(path, checkpoint, &trust)?;
    write_stdout(format_args!("configuration_initialized {expected_hash}\n"))
        .map_err(|_| "credential_publication_unknown")
}

fn authenticate_control<Fd: AsFd>(
    challenge: ControlChallenge,
    input: &mut ControlInput<Fd>,
) -> Result<Option<ControlIdentity>, &'static str> {
    write_stdout(format_args!(
        "control_challenge {}\n",
        challenge.request_json()
    ))?;
    let proof = match input.read_line(&[])? {
        ControlRead::Line(line) => line,
        ControlRead::Eof => return Ok(None),
        ControlRead::OwnerExited => return Err("background_owner_exited"),
    };
    let proof = proof
        .strip_prefix("authenticate ")
        .ok_or("invalid_control_proof")?;
    let administrator = challenge.verify(proof)?;
    write_stdout(format_args!("control_authenticated\n"))?;
    Ok(Some(administrator))
}

fn apply_credential_configuration(
    path: &Path,
    checkpoint: &Path,
    trust: &BootstrapTrust,
    administrator: &ControlIdentity,
    sessions: &SessionControl,
    expected_hash: &str,
    state_binding: Option<[u8; 32]>,
) -> Result<(), &'static str> {
    let trust = trust.for_configuration(expected_hash)?;
    // Read, authenticate and parse before acquiring the sole session lock.
    let configuration = load_configuration(path, checkpoint, &trust)?;
    if configuration.authorization_state_binding() != state_binding {
        return Err("authorization_state_changed");
    }
    let credentials = configuration.into_credential_update(administrator)?;
    sessions.apply_credentials(credentials)
}

/// A deployment policy permits a request; it never supplies user consent.
/// None means stdin ended before an allowed permission was decided.
fn request_startup_consent<Fd: AsFd>(
    manifest: &Manifest,
    input: &mut ControlInput<Fd>,
    owners: &[BorrowedFd<'_>],
    permitted: impl Fn(Capability) -> bool,
) -> Result<Option<bool>, &'static str> {
    let mut approved = true;
    for permission in &manifest.permissions {
        // Data access and decoding require their own later approval.
        if matches!(
            permission.capability,
            Capability::StorageRead | Capability::StorageWrite | Capability::MediaDecode
        ) {
            continue;
        }
        if !permitted(permission.capability) {
            write_stdout(format_args!(
                "policy_denied {} {} {}\n",
                manifest.id,
                permission.capability.as_str(),
                permission.scope
            ))?;
            continue;
        }
        match request_permission(&manifest.id, permission, input, owners)? {
            Some(consent) => approved &= consent,
            None => return Ok(None),
        }
    }
    Ok(Some(approved))
}

fn request_permission<Fd: AsFd>(
    id: &str,
    permission: &Permission,
    input: &mut ControlInput<Fd>,
    owners: &[BorrowedFd<'_>],
) -> Result<Option<bool>, &'static str> {
    write_stdout(format_args!(
        "consent {} {} {} {}s {:?} [yes/deny]\n",
        id,
        permission.capability.as_str(),
        permission.scope,
        ekdys_server::engine::SERVER_GRANT_LIFETIME.as_secs(),
        permission.purpose
    ))?;
    match input.read_line(owners)? {
        ControlRead::Line(line) => Ok(Some(line == "yes")),
        ControlRead::Eof => Ok(None),
        ControlRead::OwnerExited => Err("background_owner_exited"),
    }
}

fn declared_permission<'a>(
    manifests: (&'a Manifest, Option<&'a Manifest>),
    capability: Capability,
) -> Result<(&'a Manifest, &'a Permission), &'static str> {
    let manifest = if application_capability(capability) {
        manifests.0
    } else {
        manifests.1.ok_or("extension_unavailable")?
    };
    let permission = manifest
        .permissions
        .iter()
        .find(|permission| permission.capability == capability)
        .ok_or("authorization_permission_undeclared")?;
    Ok((manifest, permission))
}

/// One explicit public provider identity applies only to a protected command.
/// Remove its fixed prefix before the original mode-specific format checks;
/// no unrelated command may silently accept or ignore this trust source.
fn startup_provider_argument(
    arguments: &mut Vec<std::ffi::OsString>,
) -> Result<Option<StartupProviderTrust>, &'static str> {
    let present = arguments
        .get(1)
        .is_some_and(|flag| flag == "--startup-provider");
    if present {
        let supported = match arguments.first().and_then(|mode| mode.to_str()) {
            Some("--serve" | "--check-config") => true,
            Some("--recover-authorization-state") => arguments
                .get(3)
                .is_some_and(|source| source == "--startup-credentials"),
            Some(
                "--update-startup-expectations"
                | "--update-startup-storage"
                | "--publish-startup-storage"
                | "--rewrap-startup-credentials"
                | "--rewrap-startup-recovery"
                | "--prepare-startup-recovery"
                | "--verify-startup-recovery"
                | "--recover-startup-credentials"
                | "--verify-authorization-history"
                | "--retire-startup-snapshot",
            ) => true,
            _ => false,
        };
        if !supported {
            return Err("startup_provider_unexpected");
        }
    }
    let provider = if present {
        let key = arguments
            .get(2)
            .and_then(|key| key.to_str())
            .ok_or("invalid_startup_provider_key")?;
        let trust = StartupProviderTrust::from_hex(key)?;
        drop(arguments.drain(1..3));
        Some(trust)
    } else {
        None
    };
    if arguments
        .iter()
        .any(|argument| argument == "--startup-provider")
    {
        return Err("startup_provider_unexpected");
    }
    Ok(provider)
}

pub(super) fn run() -> Result<(), ServerError> {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if matches!(arguments.as_slice(), [mode] if mode == "--help-account-plugins") {
        return write_stdout(format_args!(
            "ekdys-server --plugin-account USERS DEPLOYMENT USER_HASH CLIENT_PACKAGE_SHA256 ACTION [--announcements FILE] \
             [--registration MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM APPROVAL_FILE] \
             --current-files DEPLOYMENT REVISION MANIFEST_HASH SECONDS \
             --serve [STORAGE_OPTIONS] CERT KEY CONFIG CHECKPOINT ROOT CONFIG_HASH WORKER APP [EXT]\n"
        )).map_err(ServerError::from);
    }
    let (arguments, mut account_plugins) =
        if let Some((account, app)) = accounts::plugin_application::split(&arguments)? {
            (app, Some(accounts::plugin_application::prepare(account)?))
        } else {
            (arguments.as_slice(), None)
        };
    // Keep the rich original error (including worker diagnostics) across the
    // current-state envelope; the envelope never remaps a successful cleanup.
    let mut failure = None;
    let result = ekdys_server::current::input::run(arguments, |args| {
        run_arguments(args.to_vec(), &mut account_plugins).map_err(|error| {
            let code = error.code();
            failure = Some(error);
            code
        })
    });
    let result: Result<(), ServerError> = match result {
        Ok(()) => Ok(()),
        Err(code) => Err(failure.unwrap_or_else(|| code.into())),
    };
    if let Some(endpoint) = account_plugins
        && endpoint.close().is_err()
    {
        return Err(if result
            .as_ref()
            .is_err_and(|error| error.code().contains("unknown"))
        {
            "account_unknown_cleanup_failed"
        } else {
            "account_cleanup_failed"
        }
        .into());
    }
    result
}
fn run_arguments(
    arguments: Vec<std::ffi::OsString>,
    account_plugins: &mut Option<accounts::plugin_application::Endpoint>,
) -> Result<(), ServerError> {
    let (arguments, bind, network_rules) = if arguments
        .first()
        .is_some_and(|mode| mode == "--serve-config")
    {
        if ekdys_server::current::files::active().is_some() {
            return Err("startup_config_current_binding_unsupported".into());
        }
        startup_config::load(&arguments[1..])?
    } else {
        (arguments, std::net::Ipv4Addr::LOCALHOST, None)
    };
    #[cfg(feature = "media")]
    let (arguments, mut media) = if arguments
        .first()
        .is_some_and(|value| value == "--plugin-media")
    {
        if arguments.len() < 9 || arguments[8] != "--serve" {
            return Err("account_input_invalid".into());
        }
        if ekdys_server::current::files::active().is_none() {
            return Err("current_binding_required".into());
        }
        let endpoint = accounts::plugin_media::prepare(&arguments[1..8])?;
        (arguments[8..].to_vec(), Some(endpoint))
    } else {
        (arguments, None)
    };
    #[cfg(not(feature = "media"))]
    if arguments
        .first()
        .is_some_and(|value| value == "--plugin-media")
    {
        return Err("media_feature_required".into());
    }
    let result = run_configured(
        arguments,
        bind,
        network_rules,
        account_plugins,
        #[cfg(feature = "media")]
        &mut media,
    );
    #[cfg(feature = "media")]
    if let Some(endpoint) = media
        && endpoint.close().is_err()
    {
        return Err(if result
            .as_ref()
            .is_err_and(|error| error.code().contains("unknown"))
        {
            "account_unknown_cleanup_failed"
        } else {
            "account_cleanup_failed"
        }
        .into());
    }
    result
}
fn run_configured(
    mut arguments: Vec<std::ffi::OsString>,
    bind: std::net::Ipv4Addr,
    network_rules: Option<ekdys_peer::admission::Rules>,
    account_plugins: &mut Option<accounts::plugin_application::Endpoint>,
    #[cfg(feature = "media")] media: &mut Option<
        ekdys_server::accounts::users::PluginMediaEndpoint,
    >,
) -> Result<(), ServerError> {
    if arguments.first().is_some_and(|mode| mode == "current") {
        return current::run(&arguments[1..]).map_err(ServerError::from);
    }
    if let Some(result) = accounts::command(&arguments) {
        return result.map_err(ServerError::from);
    }
    let provider = startup_provider_argument(&mut arguments)?;
    if matches!(arguments.as_slice(), [mode] if mode == "--help") {
        return write_stdout(format_args!("{USAGE}\n")).map_err(ServerError::from);
    }
    if matches!(arguments.as_slice(), [mode] if mode == "--help-media") {
        return write_stdout(format_args!(
            "ekdys-server --current-files DEPLOYMENT REVISION MANIFEST_HASH SECONDS \\\n  --plugin-media USERS DEPLOYMENT USER_HASH USER_ID MEDIA_WORKER BACKEND BACKEND_HASH \\\n  --serve [STORAGE_OPTIONS] CERT KEY CONFIG CHECKPOINT ROOT CONFIG_HASH WORKER APP [EXT]\n\
             Requires a media build and the existing private activation channel.\n\
             Control: approve media | revoke media | preview media\n"
        )).map_err(ServerError::from);
    }
    if arguments.first().is_some_and(|mode| {
        matches!(
            mode.to_str(),
            Some(
                "--help-storage"
                    | "--prepare-storage-reference"
                    | "--confirm-storage-reference"
                    | "--update-startup-storage"
            )
        )
    }) {
        #[cfg(all(feature = "sqlcipher", unix))]
        return storage::offline_command(&arguments, provider).map_err(ServerError::from);
        #[cfg(not(all(feature = "sqlcipher", unix)))]
        return Err("storage_feature_required".into());
    }
    if matches!(arguments.as_slice(), [mode] if mode == "--sign-bootstrap") {
        return sign_bootstrap_input().map_err(ServerError::from);
    }
    if matches!(arguments.as_slice(), [mode] if mode == "--sign-control") {
        return sign_control_input().map_err(ServerError::from);
    }
    if let Some(result) = startup::offline_command(&arguments, provider) {
        return result.map_err(ServerError::from);
    }
    if arguments
        .first()
        .is_some_and(|mode| mode == "--publish-startup-storage")
    {
        return startup_publication::command(&arguments, provider).map_err(ServerError::from);
    }
    if let Some(result) = persistent_authorization::offline_command(&arguments, provider) {
        return result.map_err(ServerError::from);
    }
    if let Some(result) = authorization_history::offline_command(&arguments, provider) {
        return result.map_err(ServerError::from);
    }
    if let Some(result) = startup_retirement::offline_command(&arguments, provider) {
        return result.map_err(ServerError::from);
    }
    if let Some(result) = package_publication::command(&arguments) {
        return result.map_err(ServerError::from);
    }
    if let [mode, root, revision] = arguments.as_slice()
        && mode == "--seal-authorization"
    {
        return seal_authorization_input(
            root.to_str().ok_or("invalid_bootstrap_key")?,
            revision.to_str().ok_or("authorization_revision_invalid")?,
        )
        .map_err(ServerError::from);
    }
    if let [mode, path, checkpoint, root, hash] = arguments.as_slice()
        && mode == "--initialize-credentials"
    {
        return initialize_credentials(
            Path::new(path),
            Path::new(checkpoint),
            root.to_str().ok_or("invalid_bootstrap_key")?,
            hash.to_str().ok_or("invalid_configuration_hash")?,
        )
        .map_err(ServerError::from);
    }
    if let [mode, path, checkpoint, root, old_hash, new_hash] = arguments.as_slice()
        && (mode == "--publish-credentials"
            || mode == "--recover-credentials"
            || mode == "--publish-authorization"
            || mode == "--recover-authorization"
            || mode == "--reconcile-credentials")
    {
        let path = Path::new(path);
        let checkpoint = Path::new(checkpoint);
        let root = root.to_str().ok_or("invalid_bootstrap_key")?;
        let old_hash = old_hash.to_str().ok_or("invalid_configuration_hash")?;
        let new_hash = new_hash.to_str().ok_or("invalid_configuration_hash")?;
        return if mode == "--reconcile-credentials" {
            reconcile_credentials(path, checkpoint, root, old_hash, new_hash)
        } else {
            write_credentials_input(
                path,
                checkpoint,
                root,
                old_hash,
                new_hash,
                if mode == "--publish-authorization" {
                    CredentialWrite::PublishAuthorization
                } else if mode == "--recover-authorization" {
                    CredentialWrite::RecoverAuthorization
                } else if mode == "--recover-credentials" {
                    CredentialWrite::Recover
                } else {
                    CredentialWrite::Publish
                },
            )
        }
        .map_err(ServerError::from);
    }
    let [mode, parameters @ ..] = arguments.as_slice() else {
        return Err(USAGE.into());
    };
    let startup = startup::Arguments::parse(mode, parameters, provider)?;
    let certificate = startup.certificate;
    let private_key = startup.private_key;
    let credentials_file = startup.configuration;
    let checkpoint_file = startup.checkpoint;
    let port = match std::env::var("EKDYS_SERVER_PORT") {
        Ok(value) => value.parse().map_err(|_| "invalid_port")?,
        Err(std::env::VarError::NotPresent) => 0,
        Err(std::env::VarError::NotUnicode(_)) => return Err("invalid_port".into()),
    };
    let prepared = startup.prepare()?;
    let trust = prepared.trust;
    let bootstrap = prepared.bootstrap;
    let authorization_key = prepared.key;
    let state_store = prepared.state;
    #[cfg(not(all(feature = "sqlcipher", unix)))]
    let _ = prepared.storage_unlock;
    let state_binding = bootstrap.authorization_state_binding();
    let confidential_authorization = std::cell::Cell::new(prepared.confidential);
    let initially_locked = state_store
        .as_ref()
        .is_some_and(|store| store.state().locked());
    let persistent = state_store.is_some();
    let (credentials, administrator, authorization) = bootstrap.into_parts();
    let subject_ids = credentials.subject_ids();
    let config = Config::load(
        bind,
        port,
        Path::new(certificate),
        Path::new(private_key),
        credentials,
    )?;
    let (worker, package_paths) = match startup.operation {
        startup::Operation::Check(None) => {
            return write_stdout(format_args!("config_ok\n")).map_err(ServerError::from);
        }
        startup::Operation::Check(Some(paths)) => {
            paths
                .prepare(authorization)?
                .require_candidate_capabilities()?;
            return write_stdout(format_args!("packages_ok\n")).map_err(ServerError::from);
        }
        startup::Operation::Serve { worker, packages } => (worker, packages),
    };
    let mut control_input = ControlInput::new(io::stdin());
    let Some(administrator) =
        authenticate_control(ControlChallenge::new(administrator)?, &mut control_input)?
    else {
        return Ok(());
    };
    let mut plugins = package_paths.prepare(authorization)?;
    let (app, permitted) = plugins.application();
    #[cfg(all(feature = "sqlcipher", unix))]
    let storage = startup.prepare_storage(app.manifest(), prepared.storage_unlock)?;
    if !persistent {
        match request_startup_consent(app.manifest(), &mut control_input, &[], |capability| {
            capability == Capability::AppHandle && permitted.contains(&capability)
        })? {
            Some(true) => {}
            Some(false) => return Err("application_consent_denied".into()),
            None => return Ok(()),
        }
        if let Some((extension, permitted)) = plugins.extension() {
            match request_startup_consent(
                extension.manifest(),
                &mut control_input,
                &[],
                |capability| permitted.contains(&capability),
            )? {
                Some(true) => {}
                Some(false) => plugins.omit_extension(),
                None => return Ok(()),
            }
        }
    }
    // Display only: Engine remains the authority for these immutable packages.
    let (app, _) = plugins.application();
    let extension = plugins.extension().map(|(package, _)| package);
    let app_manifest = app.manifest().clone();
    let extension_manifest = extension.map(|package| package.manifest().clone());
    let persistent_authorization = state_store
        .map(|store| {
            PersistentAuthorization::new(
                store,
                authorization_key
                    .as_ref()
                    .ok_or("authorization_key_required")?,
                app,
                extension,
            )
        })
        .transpose()?;
    // Fix the caller's file path before the trusted worker changes its cwd.
    let worker = std::path::absolute(worker).map_err(|_| "worker_spawn")?;
    let evaluate: Arc<Evaluation> = Arc::new(
        move |source: ekdys_core::PluginProgram<'_>,
              input: &str,
              cancellation: &dyn CancellationSignal,
              report: &mut ekdys_executor::ExecutionReport| {
            ekdys_executor::execute(
                ekdys_executor::WorkerCommand::new(&worker),
                source,
                input,
                Duration::from_secs(1),
                cancellation,
                report,
            )
            .map_err(ServerError::from)
        },
    );
    let engine = Engine::from_prepared(
        plugins,
        ekdys_server::engine::SERVER_GRANT_LIFETIME,
        evaluate,
        subject_ids.clone(),
        if initially_locked {
            StartupAuthorization::Locked
        } else if persistent {
            StartupAuthorization::AwaitingConsent
        } else {
            StartupAuthorization::Approved
        },
    )?;
    let shutdown = Arc::new(AtomicBool::new(false));
    let actor_metrics = QueueMetrics::default();
    let (bus, input) = bounded(32, actor_metrics.clone());
    let (control, commands) = actor::control_channel(8, &input);
    let participant_action = account_plugins.as_ref().map(|endpoint| endpoint.action());
    let account_bus = account_plugins.is_some().then(|| bus.clone());
    let managed_admission = account_plugins
        .as_ref()
        .map(|endpoint| endpoint.admission.clone());
    #[cfg(feature = "media")]
    let managed_admission =
        managed_admission.or_else(|| media.as_ref().map(|endpoint| endpoint.admission.clone()));
    let admission = match (managed_admission, network_rules) {
        (Some(owner), None) => owner,
        (Some(_), Some(_)) => return Err("network_policy_ambiguous".into()),
        (None, rules) => ekdys_peer::admission::Admission::fixed(rules.unwrap_or_default())?,
    };
    let net = Net::bind(config, bus, shutdown.clone(), admission)?;
    let address = net.local_addr();
    let outbound_metrics = net.outbound_metrics();
    let network_metrics = net.metrics();
    let sessions = net.session_control();
    let (actor_notification, network_notification, account_notification) =
        ekdys_executor::with_descriptor_setup(
            None,
            || {
                if shutdown.load(Ordering::Acquire) {
                    Err("owner_notification_failed")
                } else {
                    Ok(())
                }
            },
            "owner_notification_failed",
            || {
                let actor = UnixStream::pair().map_err(|_| "owner_notification_failed")?;
                let network = UnixStream::pair().map_err(|_| "owner_notification_failed")?;
                let account = account_plugins
                    .as_ref()
                    .map(|endpoint| {
                        let (exit, lifetime) =
                            UnixStream::pair().map_err(|_| "owner_notification_failed")?;
                        Ok((exit, lifetime, endpoint.ready()?))
                    })
                    .transpose()?;
                Ok((actor, network, account))
            },
        )?;
    let (actor_exit, actor_lifetime) = actor_notification;
    let (network_exit, network_lifetime) = network_notification;
    let actor_shutdown = shutdown.clone();
    let actor_current = ekdys_server::current::files::active();
    let account_deadline = if account_plugins.is_some() {
        Some(
            actor_current
                .as_ref()
                .ok_or("current_binding_required")?
                .deadline()?,
        )
    } else {
        None
    };
    let mut application = Some(actor::Application {
        engine,
        #[cfg(all(feature = "sqlcipher", unix))]
        accounts: account_plugins
            .as_ref()
            .and_then(accounts::plugin_application::Endpoint::application_accounts),
        #[cfg(feature = "media")]
        media: media.take(),
    });
    let app_thread = thread::Builder::new()
        .name("event-actor".into())
        .spawn(move || {
            let _lifetime = actor_lifetime;
            let run = || {
                actor::run(
                    application.take().expect("actor starts once"),
                    input,
                    commands,
                    actor_shutdown,
                    actor_metrics,
                    outbound_metrics,
                    network_metrics,
                )
            };
            let result = match actor_current {
                Some(current) => current.run(run).and_then(|result| result),
                None => run(),
            };
            // A rejected current-state guard leaves the listener unstarted.
            #[cfg(feature = "media")]
            if let Some(endpoint) = application.and_then(|application| application.media) {
                endpoint.close()?;
            }
            result
        })
        .map_err(|_| "actor_spawn_failed")?;
    let net_thread = match thread::Builder::new()
        .name("server-listener".into())
        .spawn(move || {
            let _lifetime = network_lifetime;
            net.run()
        }) {
        Ok(owner) => owner,
        Err(_) => {
            shutdown.store(true, Ordering::Release);
            let _ = app_thread.join();
            return Err("network_spawn_failed".into());
        }
    };
    let connections = account_plugins
        .as_ref()
        .map(|endpoint| endpoint.connections.clone());
    let account = if let Some((endpoint, (bus, ((exit, lifetime, ready), deadline)))) =
        account_plugins
            .take()
            .zip(account_bus.zip(account_notification.zip(account_deadline)))
    {
        let stopped = shutdown.clone();
        let application = Arc::<str>::from(app_manifest.id.as_str());
        match thread::Builder::new()
            .name("account-plugins".into())
            .spawn(move || {
                let _lifetime = lifetime;
                endpoint.run(bus, application, &stopped, deadline)
            }) {
            Ok(thread) => Some(AccountThread {
                thread,
                exit,
                ready,
            }),
            Err(_) => {
                shutdown.store(true, Ordering::Release);
                let _ = net_thread.join();
                let _ = app_thread.join();
                return Err("account_listener_spawn_failed".into());
            }
        }
    } else {
        None
    };
    BackgroundThreads {
        actor: app_thread,
        network: net_thread,
        actor_exit,
        network_exit,
        account,
        shutdown,
    }
    .supervise(
        &mut control_input,
        (&app_manifest, extension_manifest.as_ref()),
        control,
        &Net::configured_authority(address),
        ManagementState {
            connections,
            participant_action,
            authorization: persistent_authorization,
            #[cfg(all(feature = "sqlcipher", unix))]
            storage,
        },
        |command| {
            match command {
                ManagementCommand::RevokeSession(subject) => sessions.revoke(&subject)?,
                ManagementCommand::RevokeCredential(subject) => {
                    sessions.revoke_credential(&subject)?
                }
                ManagementCommand::ApplyCredentials(expected_hash) => {
                    apply_credential_configuration(
                        Path::new(credentials_file),
                        Path::new(checkpoint_file),
                        &trust,
                        &administrator,
                        &sessions,
                        &expected_hash,
                        state_binding,
                    )?
                }
                ManagementCommand::ApplyAuthorization(expected_hash) => {
                    let update_trust = trust.for_configuration(&expected_hash)?;
                    let mut configuration = load_configuration(
                        Path::new(credentials_file),
                        Path::new(checkpoint_file),
                        &update_trust,
                    )?;
                    if configuration.authorization_state_binding() != state_binding {
                        return Err("authorization_state_changed");
                    }
                    let confidential_update = configuration.requires_authorization_key();
                    if let Some(key) = authorization_key.as_ref() {
                        if confidential_authorization.get()
                            && !configuration.requires_authorization_key()
                        {
                            return Err("authorization_update_not_restrictive");
                        }
                        configuration = configuration.unlock_authorization(key)?;
                    }
                    let policy =
                        configuration.into_authorization_update(&administrator, &subject_ids)?;
                    // After full authentication, conservatively keep the
                    // stronger mode even if the actor rejects the restriction.
                    if confidential_update {
                        confidential_authorization.set(true);
                    }
                    return Ok(ManagementUpdate::Authorization(policy));
                }
            }
            Ok(ManagementUpdate::Completed)
        },
    )
    .map_err(ServerError::from)
}

#[derive(Debug, PartialEq, Eq)]
enum ManagementCommand {
    RevokeSession(String),
    RevokeCredential(String),
    ApplyCredentials(String),
    ApplyAuthorization(String),
}

enum ManagementUpdate {
    Completed,
    Authorization(AuthorizationPolicy),
}

fn control_response(
    command: String,
    control: &ControlSender,
    manage: &impl Fn(ManagementCommand) -> Result<ManagementUpdate, &'static str>,
) -> Result<String, &'static str> {
    // The configuration owner and actor share this command's original budget.
    // A slow synchronous read must not buy another three seconds at handoff.
    let deadline = Instant::now() + CONTROL_REPLY_TIMEOUT;
    let management_command = command
        .strip_prefix("revoke session ")
        .filter(|id| valid_subject_id(id))
        .map(|id| ManagementCommand::RevokeSession(id.to_owned()))
        .or_else(|| {
            command
                .strip_prefix("revoke credential ")
                .filter(|id| valid_subject_id(id))
                .map(|id| ManagementCommand::RevokeCredential(id.to_owned()))
        })
        .or_else(|| {
            command
                .strip_prefix("apply credentials ")
                .map(|hash| ManagementCommand::ApplyCredentials(hash.to_owned()))
        })
        .or_else(|| {
            command
                .strip_prefix("apply authorization ")
                .map(|hash| ManagementCommand::ApplyAuthorization(hash.to_owned()))
        });
    if let Some(management_command) = management_command {
        let update = manage(management_command);
        if update.is_ok() {
            check_management_deadline(deadline)?;
        }
        return match update {
            Ok(ManagementUpdate::Completed) => Ok("control_ok".into()),
            Ok(ManagementUpdate::Authorization(policy)) => {
                actor_response(ControlAction::ApplyAuthorization(policy), control, deadline)
            }
            Err(code) => Ok(format!("control_rejected {code}")),
        };
    }
    actor_response(ControlAction::Command(command), control, deadline)
}

fn check_management_deadline(deadline: Instant) -> Result<(), &'static str> {
    if Instant::now() >= deadline {
        Err("control_deadline")
    } else {
        Ok(())
    }
}

fn actor_response(
    action: ControlAction,
    control: &ControlSender,
    deadline: Instant,
) -> Result<String, &'static str> {
    check_management_deadline(deadline)?;
    let (request, reply) = Control::new(action, deadline);
    control
        .try_send(request)
        .map_err(|_| "control_unavailable")?;
    reply.wait()
}

struct AccountThread {
    thread: JoinHandle<Result<Option<serde_json::Value>, &'static str>>,
    exit: UnixStream,
    ready: serde_json::Value,
}

/// Own the background threads and their unique exit notification read ends.
struct BackgroundThreads {
    actor: JoinHandle<Result<(), &'static str>>,
    network: JoinHandle<Result<(), &'static str>>,
    actor_exit: UnixStream,
    network_exit: UnixStream,
    account: Option<AccountThread>,
    shutdown: Arc<AtomicBool>,
}

#[derive(Default)]
struct ManagementState<'a> {
    connections: Option<ekdys_server::accounts::users::Connections>,
    #[allow(dead_code)]
    participant_action: Option<Arc<str>>,
    authorization: Option<PersistentAuthorization<'a>>,
    #[cfg(all(feature = "sqlcipher", unix))]
    storage: storage::References,
}

impl BackgroundThreads {
    fn supervise<Fd: AsFd>(
        self,
        input: &mut ControlInput<Fd>,
        manifests: (&Manifest, Option<&Manifest>),
        control: ControlSender,
        authority: &str,
        mut state: ManagementState<'_>,
        manage: impl Fn(ManagementCommand) -> Result<ManagementUpdate, &'static str>,
    ) -> Result<(), &'static str> {
        let (app_manifest, extension_manifest) = manifests;
        let owners = [
            self.actor_exit.as_fd(),
            self.network_exit.as_fd(),
            self.account
                .as_ref()
                .map_or(self.network_exit.as_fd(), |account| account.exit.as_fd()),
        ];
        let owners = &owners[..if self.account.is_some() { 3 } else { 2 }];
        let control_result = (|| {
            if let Some(account) = self.account.as_ref() {
                write_stdout(format_args!("{}\n", account.ready))?;
            }
            write_stdout(format_args!("ready {authority}\n"))?;
            loop {
                let command = match input.read_line(owners)? {
                    ControlRead::Line(command) => command,
                    ControlRead::Eof => break,
                    ControlRead::OwnerExited => return Err("background_owner_exited"),
                };
                #[cfg(all(feature = "sqlcipher", unix))]
                let command = if let Some(id) = command.strip_prefix("plugin-operator ") {
                    if ekdys_core::encoding::parse_user_id(id).is_none() {
                        return Err("invalid_subject");
                    }
                    let ControlRead::Line(line) = input.read_line(owners)? else {
                        return Err("control_truncated");
                    };
                    let body = line
                        .strip_prefix("plugin-admin ")
                        .ok_or("management_plugin_command_invalid")?;
                    format!("plugin-admin {id} {body}")
                } else if let Some(body) = command.strip_prefix("plugin-admin ") {
                    format!("plugin-admin - {body}")
                } else {
                    command
                };
                if let Some(user) = command.strip_prefix("account-connections ") {
                    let id = ekdys_core::encoding::parse_user_id(user).ok_or("invalid_subject")?;
                    ekdys_server::current::files::check()?;
                    let ips = state
                        .connections
                        .as_ref()
                        .map(|connections| connections.snapshot(id))
                        .transpose()?;
                    ekdys_server::current::files::check()?;
                    write_stdout(format_args!(
                        "{}\n",
                        serde_json::json!({"user":user,"connections":ips})
                    ))?;
                    continue;
                }
                if command == "quit" {
                    break;
                }
                #[cfg(all(feature = "sqlcipher", unix))]
                if let Some(account) = command.strip_prefix("account-input ") {
                    use ekdys_peer::account::plugins::validate_attachment_call;
                    let action = state
                        .participant_action
                        .as_ref()
                        .ok_or("account_plugin_policy_invalid")?;
                    if ekdys_core::encoding::parse_user_id(account).is_none() {
                        return Err("invalid_subject");
                    }
                    let length = input
                        .read_secret_frame::<2>(owners)?
                        .ok_or("account_plugin_call_unknown")?;
                    let size = usize::from(u16::from_be_bytes(*length));
                    if size == 0 || size > ekdys_core::MAX_ATTACHMENT_INPUT_BYTES {
                        return Err("account_plugin_call_invalid");
                    }
                    let mut bytes = Zeroizing::new(vec![0; size]);
                    if !input.read_secret_bytes(&mut bytes, owners)? {
                        return Err("account_plugin_call_unknown");
                    }
                    let value =
                        std::str::from_utf8(&bytes).map_err(|_| "account_plugin_call_invalid")?;
                    validate_attachment_call(value)?;
                    let response = actor_response(
                        ControlAction::Participant {
                            account: account.into(),
                            application: app_manifest.id.to_string(),
                            action: action.to_string(),
                            value: Zeroizing::new(value.to_owned()),
                        },
                        &control,
                        Instant::now() + CONTROL_REPLY_TIMEOUT,
                    )?;
                    write_stdout(format_args!("{response}\n"))
                        .map_err(|_| "account_plugin_call_unknown")?;
                    continue;
                }
                #[cfg(all(feature = "sqlcipher", unix))]
                if matches!(
                    command.as_str(),
                    "create storage"
                        | "open storage"
                        | "unlock storage"
                        | "copy storage"
                        | "backup storage"
                        | "handoff storage"
                ) {
                    let response =
                        storage::response(&command, &state.storage, input, owners, &control)?;
                    write_stdout(format_args!("{response}\n"))
                        .map_err(|_| "storage_control_unknown")?;
                    continue;
                }
                let persistent_transition = state.authorization.is_some()
                    && (PermissionCommand::parse(&command).is_some()
                        || matches!(
                            command.as_str(),
                            "lock authorization" | "unlock authorization"
                        ));
                let response = if command == "audit authorization" {
                    match state.authorization.as_mut() {
                        Some(persistent) => persistent.audit_response()?,
                        None => "control_rejected authorization_state_required".into(),
                    }
                } else if let Some(persistent) = state.authorization.as_mut()
                    && let Some(permission) = PermissionCommand::parse(&command)
                {
                    match persistent.permission_response(
                        permission,
                        (app_manifest, extension_manifest),
                        input,
                        owners,
                        &control,
                    )? {
                        Some(response) => response,
                        None => break,
                    }
                } else if persistent_transition {
                    state
                        .authorization
                        .as_mut()
                        .ok_or("authorization_state_required")?
                        .transition(command == "lock authorization", input, owners, &control)?
                } else if let Some(permission) = PermissionCommand::parse(&command) {
                    let (capability, approval) = match permission {
                        PermissionCommand::Approve(capability) => (capability, true),
                        PermissionCommand::Revoke(capability) => (capability, false),
                    };
                    match declared_permission((app_manifest, extension_manifest), capability) {
                        Err(code) => format!("control_rejected {code}"),
                        Ok((manifest, permission)) if approval => {
                            match request_permission(&manifest.id, permission, input, owners)? {
                                Some(true) => actor_response(
                                    if application_capability(capability) {
                                        ControlAction::ApproveApplication(capability)
                                    } else {
                                        ControlAction::ApproveExtension(capability)
                                    },
                                    &control,
                                    Instant::now() + CONTROL_REPLY_TIMEOUT,
                                )?,
                                Some(false) => format!(
                                    "control_rejected {}",
                                    if application_capability(capability) {
                                        "application_consent_denied"
                                    } else {
                                        "extension_consent_denied"
                                    }
                                ),
                                None => break,
                            }
                        }
                        Ok(_) => actor_response(
                            PermissionCommand::Revoke(capability).revocation_action()?,
                            &control,
                            Instant::now() + CONTROL_REPLY_TIMEOUT,
                        )?,
                    }
                } else {
                    control_response(command, &control, &manage)?
                };
                write_stdout(format_args!("{response}\n")).map_err(|error| {
                    if persistent_transition {
                        "authorization_state_unknown"
                    } else {
                        error
                    }
                })?;
            }
            Ok(())
        })();
        self.shutdown.store(true, Ordering::Release);
        input.clear_buffer();
        let network_result = self
            .network
            .join()
            .map_err(|_| "network_failed")
            .and_then(|result| result);
        let actor_result = self
            .actor
            .join()
            .map_err(|_| "actor_failed")
            .and_then(|result| result);
        // Input cancellation must not hide the background failure that woke it.
        let account_result = self.account.map_or(Ok(None), |account| {
            account
                .thread
                .join()
                .map_err(|_| "account_listener_failed")
                .and_then(|result| result)
        });
        let selection = account_result?;
        network_result.and(actor_result).and(control_result)?;
        if let Some(selection) = selection {
            write_stdout(format_args!("{selection}\n"))
                .map_err(|_| "account_directory_selection_unknown")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
