//! One encrypted provider record, one request, one process lifetime.

#[cfg(unix)]
#[path = "../pipe_input.rs"]
mod pipe_input;

#[cfg(unix)]
#[path = "../supply_io.rs"]
mod supply_io;

use std::{
    io::{self, Write},
    process::ExitCode,
};

#[cfg(unix)]
const INVALID_ARGUMENTS: &str = "invalid_provider_record_arguments";

#[cfg(unix)]
const USAGE: &str = concat!(
    "usage: ekdys-key-provider MODE\n",
    "--seal RECORD DEPLOYMENT SNAPSHOT_HASH PURPOSES CALLER_KEY\n",
    "--seal-refusal RECORD DEPLOYMENT SNAPSHOT_HASH PURPOSES CALLER_KEY STATUS\n",
    "--fetch RECORD RECORD_HASH DEPLOYMENT CALLER_KEY\n",
    "--authorize RECORD_HASH DEPLOYMENT SNAPSHOT_HASH PURPOSES\n",
    "--rewrap SOURCE SOURCE_HASH DEPLOYMENT DESTINATION\n",
    "--replace-identity SOURCE SOURCE_HASH DEPLOYMENT DESTINATION CALLER_KEY\n",
    "PURPOSES: startup,storage,state-recovery,maintenance subset; recovery alone\n",
    "STATUS: locked|missing|unavailable\n",
    "stdin, exact pipe+EOF: seal master32+seed32+root32; seal-refusal master32+seed32;\n",
    "rewrap old_master32+new_master32; replace-identity old_master32+new_master32+new_seed32\n",
    "receipts: status HASH PUBLIC_KEY; --help-supply / --help-snapshot / --help-root / --help-system\n",
    "fetch: request112 -> provider_call_challenge HEX480 -> proof64+master32+EOF -> response192\n",
    "authorize: caller_seed32+challenge240+EOF -> proof64; fetch/authorize stdout pipe only\n",
    "master: independent random32, not password; no cache/retry",
);

#[cfg(unix)]
const SNAPSHOT_USAGE: &str = concat!(
    "usage: ekdys-key-provider --update-snapshot SOURCE SOURCE_HASH DEPLOYMENT DESTINATION SNAPSHOT_HASH\n",
    "stdin: exact pipe old_master32+new_master32+EOF (64B)\n",
    "receipt: provider_record_snapshot_updated HASH PUBLIC_KEY\n",
    "authenticate source, change snapshot binding and outer master, preserve root and identities\n",
    "nonzero different snapshot and master required; separate private source/destination directories\n",
    "create destination or confirm identical authenticated content; never overwrite third content\n",
    "independently approve the new record hash; no current publication or old-record revocation\n",
    "after an unknown receipt, confirm with the same inputs; no automatic retry",
);

#[cfg(unix)]
const ROOT_USAGE: &str = concat!(
    "usage: ekdys-key-provider --replace-root SOURCE SOURCE_HASH DEPLOYMENT DESTINATION SNAPSHOT_HASH\n",
    "stdin: exact pipe old_master32+new_master32+new_root32+EOF (96B)\n",
    "receipt: provider_record_root_replaced HASH PUBLIC_KEY\n",
    "authenticate a Ready source; change supplied root, snapshot and outer master\n",
    "preserve signer, caller, deployment and purposes; refusal records reject\n",
    "nonzero different root, snapshot and master; distinct known key roles\n",
    "separate private directories; create or confirm identical content, never overwrite third content\n",
    "independently select the new record hash and verify its snapshot through the actual consumer\n",
    "no snapshot inspection, current publication, inner data-key rotation or old-copy revocation\n",
    "unknown receipt: explicitly confirm with the same inputs; no automatic retry",
);

#[cfg(unix)]
const SYSTEM_USAGE: &str = concat!(
    "usage: ekdys-key-provider --initialize-system TIMEOUT_MS SYSTEMD_CREDS CREDENTIAL_FILE NAME RECORD RECORD_HASH DEPLOYMENT PCRS\n",
    "--update-system TIMEOUT_MS SYSTEMD_CREDS CREDENTIAL_FILE NAME RECORD RECORD_HASH DEPLOYMENT PCRS OLD_CREDENTIAL_HASH\n",
    "stdin: exact pipe caller_seed32+master32+EOF (64B); stdout pipe only\n",
    "receipt: system_credentials_stored CREDENTIAL_HASH RECORD_HASH\n",
    "Linux TPM-only with pinned SRK; explicit nonempty ascending PCR indices 0..23 joined by +\n",
    "authenticate selected record and caller; encrypt then decrypt/compare before saving ciphertext\n",
    "initialize: create or authenticate same content; update: old hash or same authenticated content\n",
    "same content and PCR policy: sync confirmation, no rewrite; third current rejects\n",
    "one 1..5000ms input+helper+receipt deadline; no hard OS I/O guarantee\n",
    "unknown receipt: explicitly confirm same inputs; no retry, rollback or old-root revocation",
);

#[cfg(unix)]
const SUPPLY_USAGE: &str = concat!(
    "usage: ekdys-key-provider --supply TIMEOUT_MS PROVIDER RECORD RECORD_HASH DEPLOYMENT SNAPSHOT_HASH PURPOSES CALLER_KEY\n",
    "--supply-peer TIMEOUT_MS RECIPIENT_UID RECIPIENT_PID PROVIDER RECORD RECORD_HASH DEPLOYMENT SNAPSHOT_HASH PURPOSES CALLER_KEY\n",
    "--supply-system TIMEOUT_MS RECIPIENT_UID RECIPIENT_PID SYSTEMD_CREDS CREDENTIAL_FILE CREDENTIAL_NAME PROVIDER RECORD DEPLOYMENT SNAPSHOT_HASH PURPOSES CALLER_KEY\n",
    "TIMEOUT_MS: decimal 1..5000, one input+fetch+output deadline; no retry\n",
    "stdin pipe: supply/peer request112+caller_seed32+master32+EOF; system request112+EOF\n",
    "stdout response192: supply FIFO; peer/system verified connected Unix stream\n",
    "paths absolute and independently trusted; UID/PID chosen by launcher\n",
    "system: Linux TPM-only custody, separate owner, independent current record\n",
    "peer credentials are connection snapshots; FD/data forwarding remains possible\n",
    "Host retains independent nonce/signature checks and authorization; no hard OS deadline",
);

#[cfg(unix)]
fn text(value: &std::ffi::OsStr) -> Result<&str, &'static str> {
    value.to_str().ok_or("invalid_provider_record_argument")
}

#[cfg(unix)]
fn supply(
    arguments: &[std::ffi::OsString],
    peer: Option<ekdys_server::provider::peer::PeerIdentity>,
    deadline: std::time::Instant,
) -> Result<(), &'static str> {
    use ekdys_server::{
        bootstrap::provider::REQUEST_BYTES, provider::process::ProviderProcessPlan,
    };
    use std::{path::Path, sync::atomic::AtomicBool};
    use zeroize::Zeroizing;

    let [
        executable,
        record,
        record_hash,
        deployment,
        snapshot,
        purposes,
        caller,
    ] = arguments
    else {
        return Err(INVALID_ARGUMENTS);
    };
    let plan = ProviderProcessPlan::from_hex(
        Path::new(executable),
        Path::new(record),
        text(record_hash)?,
        text(deployment)?,
        text(snapshot)?,
        text(purposes)?,
        text(caller)?,
    )?;
    let output = match peer {
        Some(identity) => supply_io::SupplyOutput::peer(&identity)?,
        None => supply_io::SupplyOutput::pipe()?,
    };
    let input = supply_io::read_input::<176>(deadline)?;
    let request: [u8; REQUEST_BYTES] = input[..REQUEST_BYTES]
        .try_into()
        .map_err(|_| "invalid_provider_record_input")?;
    let mut caller_seed = Zeroizing::new([0; 32]);
    caller_seed.copy_from_slice(&input[REQUEST_BYTES..REQUEST_BYTES + 32]);
    let mut master = Zeroizing::new([0; 32]);
    master.copy_from_slice(&input[REQUEST_BYTES + 32..]);
    drop(input);
    let response = plan.exchange(
        &request,
        caller_seed,
        master,
        deadline,
        &AtomicBool::new(false),
    )?;
    output.write_response(&response, deadline)
}

#[cfg(unix)]
fn supply_system(
    arguments: &[std::ffi::OsString],
    peer: ekdys_server::provider::peer::PeerIdentity,
    deadline: std::time::Instant,
) -> Result<(), &'static str> {
    use ekdys_server::{
        bootstrap::provider::REQUEST_BYTES, provider::process::ProviderProcessPlan,
        provider::system::SystemCredentialPlan,
    };
    use std::{path::Path, sync::atomic::AtomicBool};

    let [
        helper,
        encrypted,
        name,
        executable,
        record,
        deployment,
        snapshot,
        purposes,
        caller,
    ] = arguments
    else {
        return Err(INVALID_ARGUMENTS);
    };
    // The same descriptor validated here is retained until final delivery.
    // A service using system custody must have a distinct OS owner from its
    // recipient; paths and policy come from its trusted launcher configuration.
    let output = supply_io::SupplyOutput::peer(&peer)?;
    if peer.uid() == nix::unistd::geteuid().as_raw() {
        return Err("provider_peer_owner_conflict");
    }
    ProviderProcessPlan::validate_inputs(
        Path::new(executable),
        Path::new(record),
        text(deployment)?,
        text(snapshot)?,
        text(purposes)?,
        text(caller)?,
    )?;
    let credentials =
        SystemCredentialPlan::new(Path::new(helper), Path::new(encrypted), text(name)?)?;
    let request = supply_io::read_input::<REQUEST_BYTES>(deadline)?;
    let cancelled = AtomicBool::new(false);
    let (caller_seed, master, selection) = credentials.load(deadline, &cancelled)?.into_parts();
    let plan = ProviderProcessPlan::from_hex(
        Path::new(executable),
        Path::new(record),
        &selection.record_hash_hex(),
        text(deployment)?,
        text(snapshot)?,
        text(purposes)?,
        text(caller)?,
    )?;
    let response = plan.exchange(&request, caller_seed, master, deadline, &cancelled)?;
    selection.verify_current()?;
    output.write_response(&response, deadline)
}

#[cfg(unix)]
fn store_system(arguments: &[std::ffi::OsString]) -> Result<(), &'static str> {
    use ekdys_server::provider::system::SystemCredentialPlan;
    use std::{path::Path, sync::atomic::AtomicBool, time::Instant};
    use zeroize::Zeroizing;

    let [
        mode,
        timeout,
        helper,
        encrypted,
        name,
        record,
        record_hash,
        deployment,
        pcrs,
        rest @ ..,
    ] = arguments
    else {
        return Err(INVALID_ARGUMENTS);
    };
    let deadline = supply_io::deadline(text(timeout)?, Instant::now())?;
    let system = SystemCredentialPlan::new(Path::new(helper), Path::new(encrypted), text(name)?)?;
    let plan = match (mode.to_str(), rest) {
        (Some("--initialize-system"), []) => system.prepare_initial(
            Path::new(record),
            text(record_hash)?,
            text(deployment)?,
            text(pcrs)?,
        )?,
        (Some("--update-system"), [old_hash]) => system.prepare_update(
            Path::new(record),
            text(record_hash)?,
            text(deployment)?,
            text(pcrs)?,
            text(old_hash)?,
        )?,
        _ => return Err(INVALID_ARGUMENTS),
    };
    if !cfg!(target_os = "linux") {
        return Err("system_credentials_unsupported");
    }
    let output = supply_io::SupplyOutput::pipe()?;
    let input = supply_io::read_input::<64>(deadline)?;
    let mut caller = Zeroizing::new([0; 32]);
    caller.copy_from_slice(&input[..32]);
    let mut master = Zeroizing::new([0; 32]);
    master.copy_from_slice(&input[32..]);
    drop(input);
    let receipt = plan.store(caller, master, deadline, &AtomicBool::new(false))?;
    let receipt = format!(
        "system_credentials_stored {} {}\n",
        receipt.credential_hash, receipt.record_hash
    );
    output
        .write_bytes(receipt.as_bytes(), deadline)
        .map_err(|_| "system_credentials_unknown")
}

#[cfg(unix)]
fn run() -> Result<(), &'static str> {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    ekdys_server::current::input::run(&arguments, run_arguments)
}
#[cfg(unix)]
fn run_arguments(arguments: &[std::ffi::OsString]) -> Result<(), &'static str> {
    use ekdys_server::{
        authorization::sealed::AuthorizationKey,
        bootstrap::provider::REQUEST_BYTES,
        provider::record::{
            self, CALL_CHALLENGE_BYTES, ProviderCallPlan, ProviderCallPolicy, ProviderIdentityPlan,
            ProviderRecordPlan, ProviderRecordReceipt, ProviderRefusal, ProviderRootPlan,
            ProviderSnapshotPlan,
        },
    };
    use nix::sys::stat::{SFlag, fstat};
    use std::{path::Path, time::Instant};
    use zeroize::Zeroizing;

    let arguments = arguments.to_vec();
    if matches!(arguments.as_slice(), [mode] if mode == "--help" || mode == "--help-supply" || mode == "--help-snapshot" || mode == "--help-root" || mode == "--help-system")
    {
        let usage = match arguments[0].to_str() {
            Some("--help-supply") => SUPPLY_USAGE,
            Some("--help-snapshot") => SNAPSHOT_USAGE,
            Some("--help-root") => ROOT_USAGE,
            Some("--help-system") => SYSTEM_USAGE,
            _ => USAGE,
        };
        let mut output = io::stdout().lock();
        writeln!(output, "{usage}")
            .and_then(|()| output.flush())
            .map_err(|_| "provider_record_output")?;
        return Ok(());
    }
    fn write_receipt(status: &str, receipt: ProviderRecordReceipt) -> Result<(), &'static str> {
        let mut output = io::stdout().lock();
        writeln!(
            output,
            "{status} {} {}",
            receipt.record_hash, receipt.provider_public_key
        )
        .and_then(|()| output.flush())
        .map_err(|_| "provider_record_unknown")
    }
    fn require_output_pipe() -> Result<(), &'static str> {
        if ekdys_server::current::files::active().is_some() {
            use std::os::fd::AsFd;
            ekdys_executor::local_channel::LocalChannel::with_output(
                io::stdin().as_fd(),
                io::stdout().as_fd(),
            )?;
            return ekdys_server::current::files::check();
        }
        let status = fstat(io::stdout()).map_err(|_| "provider_record_output_unavailable")?;
        if SFlag::from_bits_truncate(status.st_mode) & SFlag::S_IFMT != SFlag::S_IFIFO {
            return Err("provider_record_output_requires_pipe");
        }
        Ok(())
    }
    let input_errors = [
        "provider_record_input_unavailable",
        "provider_record_input_requires_pipe",
        "invalid_provider_record_input",
    ];
    match arguments.as_slice() {
        [mode, rest @ ..]
            if (mode == "--initialize-system" && rest.len() == 8)
                || (mode == "--update-system" && rest.len() == 9) =>
        {
            store_system(&arguments)
        }
        [mode, timeout, rest @ ..] if mode == "--supply" && rest.len() == 7 => {
            let deadline = supply_io::deadline(text(timeout)?, Instant::now())?;
            supply(rest, None, deadline)
        }
        [mode, timeout, uid, pid, rest @ ..]
            if (mode == "--supply-peer" && rest.len() == 7)
                || (mode == "--supply-system" && rest.len() == 9) =>
        {
            let deadline = supply_io::deadline(text(timeout)?, Instant::now())?;
            let peer =
                ekdys_server::provider::peer::PeerIdentity::from_decimal(text(uid)?, text(pid)?)?;
            if mode == "--supply-system" {
                supply_system(rest, peer, deadline)
            } else {
                supply(rest, Some(peer), deadline)
            }
        }
        [mode, path, deployment, snapshot_hash, purposes, caller_key] if mode == "--seal" => {
            let plan = ProviderRecordPlan::from_hex(
                text(deployment)?,
                text(snapshot_hash)?,
                text(purposes)?,
                text(caller_key)?,
            )?;
            let input = pipe_input::read_exact::<96>(input_errors, true)?;
            let mut master = Zeroizing::new([0; 32]);
            master.copy_from_slice(&input[..32]);
            let mut seed = Zeroizing::new([0; 32]);
            seed.copy_from_slice(&input[32..64]);
            let mut root = Zeroizing::new([0; 32]);
            root.copy_from_slice(&input[64..]);
            drop(input);
            let master = AuthorizationKey::new(master);
            let receipt = plan.store(Path::new(path), &master, seed, root)?;
            drop(master);
            write_receipt("provider_record_ready", receipt)
        }
        [
            mode,
            path,
            deployment,
            snapshot_hash,
            purposes,
            caller_key,
            status,
        ] if mode == "--seal-refusal" => {
            let plan = ProviderRecordPlan::from_hex(
                text(deployment)?,
                text(snapshot_hash)?,
                text(purposes)?,
                text(caller_key)?,
            )?;
            let refusal = ProviderRefusal::parse(text(status)?)?;
            let input = pipe_input::read_exact::<64>(input_errors, true)?;
            let mut master = Zeroizing::new([0; 32]);
            master.copy_from_slice(&input[..32]);
            let mut seed = Zeroizing::new([0; 32]);
            seed.copy_from_slice(&input[32..]);
            drop(input);
            let master = AuthorizationKey::new(master);
            let receipt = plan.store_refusal(Path::new(path), &master, seed, refusal)?;
            drop(master);
            write_receipt("provider_record_refusal_sealed", receipt)
        }
        [mode, source, source_hash, deployment, destination] if mode == "--rewrap" => {
            let source_hash = text(source_hash)?;
            let deployment = text(deployment)?;
            record::validate_reference(source_hash, deployment)?;
            let input = pipe_input::read_exact::<64>(input_errors, true)?;
            let mut source_master = Zeroizing::new([0; 32]);
            source_master.copy_from_slice(&input[..32]);
            let mut destination_master = Zeroizing::new([0; 32]);
            destination_master.copy_from_slice(&input[32..]);
            drop(input);
            let source_master = AuthorizationKey::new(source_master);
            let receipt = record::rewrap(
                Path::new(source),
                source_hash,
                deployment,
                &source_master,
                Path::new(destination),
                destination_master,
            )?;
            drop(source_master);
            write_receipt("provider_record_rewrapped", receipt)
        }
        [
            mode,
            source,
            source_hash,
            deployment,
            destination,
            snapshot_hash,
        ] if mode == "--update-snapshot" => {
            let plan = ProviderSnapshotPlan::from_hex(
                text(source_hash)?,
                text(deployment)?,
                text(snapshot_hash)?,
            )?;
            let input = pipe_input::read_exact::<64>(input_errors, true)?;
            let mut source_master = Zeroizing::new([0; 32]);
            source_master.copy_from_slice(&input[..32]);
            let mut destination_master = Zeroizing::new([0; 32]);
            destination_master.copy_from_slice(&input[32..]);
            drop(input);
            let source_master = AuthorizationKey::new(source_master);
            let receipt = plan.store(
                Path::new(source),
                &source_master,
                Path::new(destination),
                destination_master,
            )?;
            drop(source_master);
            write_receipt("provider_record_snapshot_updated", receipt)
        }
        [
            mode,
            source,
            source_hash,
            deployment,
            destination,
            snapshot_hash,
        ] if mode == "--replace-root" => {
            let plan = ProviderRootPlan::from_hex(
                text(source_hash)?,
                text(deployment)?,
                text(snapshot_hash)?,
            )?;
            let input = pipe_input::read_exact::<96>(input_errors, true)?;
            let mut source_master = Zeroizing::new([0; 32]);
            source_master.copy_from_slice(&input[..32]);
            let mut destination_master = Zeroizing::new([0; 32]);
            destination_master.copy_from_slice(&input[32..64]);
            let mut root = Zeroizing::new([0; 32]);
            root.copy_from_slice(&input[64..]);
            drop(input);
            let source_master = AuthorizationKey::new(source_master);
            let receipt = plan.store(
                Path::new(source),
                &source_master,
                Path::new(destination),
                destination_master,
                root,
            )?;
            drop(source_master);
            write_receipt("provider_record_root_replaced", receipt)
        }
        [
            mode,
            source,
            source_hash,
            deployment,
            destination,
            caller_key,
        ] if mode == "--replace-identity" => {
            let plan = ProviderIdentityPlan::from_hex(
                text(source_hash)?,
                text(deployment)?,
                text(caller_key)?,
            )?;
            let input = pipe_input::read_exact::<96>(input_errors, true)?;
            let mut old_master = Zeroizing::new([0; 32]);
            old_master.copy_from_slice(&input[..32]);
            let mut new_master = Zeroizing::new([0; 32]);
            new_master.copy_from_slice(&input[32..64]);
            let mut new_seed = Zeroizing::new([0; 32]);
            new_seed.copy_from_slice(&input[64..]);
            drop(input);
            let old_master = AuthorizationKey::new(old_master);
            let receipt = plan.store(
                Path::new(source),
                &old_master,
                Path::new(destination),
                new_master,
                new_seed,
            )?;
            drop(old_master);
            write_receipt("provider_record_identity_replaced", receipt)
        }
        [mode, record_hash, deployment, snapshot_hash, purposes] if mode == "--authorize" => {
            let policy = ProviderCallPolicy::from_hex(
                text(record_hash)?,
                text(deployment)?,
                text(snapshot_hash)?,
                text(purposes)?,
            )?;
            require_output_pipe()?;
            let input =
                pipe_input::read_exact::<{ 32 + CALL_CHALLENGE_BYTES }>(input_errors, true)?;
            let mut seed = Zeroizing::new([0; 32]);
            seed.copy_from_slice(&input[..32]);
            let challenge: &[u8; CALL_CHALLENGE_BYTES] = input[32..]
                .try_into()
                .map_err(|_| "invalid_provider_record_input")?;
            let proof = policy.authorize(seed, challenge)?;
            drop(input);
            let mut output = io::stdout().lock();
            output
                .write_all(proof.as_ref())
                .and_then(|()| output.flush())
                .map_err(|_| "provider_record_output")
        }
        [mode, path, record_hash, deployment, caller_key] if mode == "--fetch" => {
            let plan = ProviderCallPlan::from_hex(
                text(record_hash)?,
                text(deployment)?,
                text(caller_key)?,
            )?;
            require_output_pipe()?;
            let request = pipe_input::read_exact::<REQUEST_BYTES>(input_errors, false)?;
            let call = plan.challenge(&request)?;
            drop(request);
            {
                let mut output = io::stdout().lock();
                write!(output, "provider_call_challenge ").map_err(|_| "provider_record_output")?;
                for byte in call.challenge() {
                    write!(output, "{byte:02x}").map_err(|_| "provider_record_output")?;
                }
                writeln!(output)
                    .and_then(|()| output.flush())
                    .map_err(|_| "provider_record_output")?;
            }
            let proof = pipe_input::read_exact::<64>(input_errors, false)?;
            let call = call.authorize(&proof)?;
            drop(proof);
            // No record I/O or master read occurs until the caller has proved
            // possession for this provider challenge and exact public request.
            let master = AuthorizationKey::new(pipe_input::read_exact::<32>(input_errors, true)?);
            let response = record::respond(Path::new(path), &master, call)?;
            drop(master);
            ekdys_server::current::files::check()?;
            let mut output = io::stdout().lock();
            output
                .write_all(response.as_ref())
                .and_then(|()| output.flush())
                .map_err(|_| "provider_record_output")
        }
        _ => Err(INVALID_ARGUMENTS),
    }
}

fn main() -> ExitCode {
    #[cfg(unix)]
    let result = ekdys_executor::disable_core_dumps().and_then(|()| run());
    #[cfg(not(unix))]
    let result: Result<(), &'static str> = Err("provider_record_unsupported");
    if let Err(error) = result {
        #[cfg(unix)]
        let _ = supply_io::report_error(error);
        #[cfg(not(unix))]
        {
            let mut diagnostic = io::stderr().lock();
            let _ = writeln!(diagnostic, "{error}").and_then(|()| diagnostic.flush());
        }
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
