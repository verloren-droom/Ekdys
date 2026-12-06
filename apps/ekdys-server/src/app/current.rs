//! Explicit independent-service commands; roots and TLS keys only enter through a pipe.
use super::write_stdout;
use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_peer::{
    Control, Listener, Pairing, Reference, Revocations, Service,
    current::{SCOPE, Selection},
};
use ekdys_server::current::Authority;
use std::os::fd::{AsFd, BorrowedFd};
use std::{
    ffi::OsString,
    net::SocketAddrV4,
    path::Path,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const USAGE: &str = "usage: ekdys-server current MODE\ninit FILE DEPLOYMENT INSTANCE REVISION CURRENT_HASH\ninspect FILE DEPLOYMENT STATE_HASH\nactivate FILE DEPLOYMENT STATE_HASH GENERATION INSTANCE REVISION CURRENT_HASH\nrevoke FILE DEPLOYMENT STATE_HASH GENERATION\nserve FILE DEPLOYMENT STATE_HASH ADDRESS ROOTS CHAIN CRLS CRL_HASH CLIENT_PIN REQUESTS\nsupervise FILE DEPLOYMENT STATE_HASH ADDRESS ROOTS CHAIN CRLS CRL_HASH CLIENT_PIN REQUESTS SECONDS\ndeployment FILE DEPLOYMENT STATE_HASH ADDRESS ROOTS CHAIN CRLS CRL_HASH CLIENT_PIN REQUESTS SECONDS\nSecrets: stdin anonymous pipe; 32 raw state-key bytes, followed by TLS PEM private key only for serve/supervise/deployment. Public selections are independently supplied. REQUESTS=1..64; serve lifetime at most 15 seconds; supervise SECONDS=1..900 with 15-second requests; admission: 4 pending, 64 total connections. Explicit deployment mode accepts REQUESTS=1..4096 (32768 for the loopback current authority) with the same 900-second lifetime, TLS and per-request limits.";
fn number(value: &str) -> Result<u64, &'static str> {
    value
        .parse::<u64>()
        .ok()
        .filter(|n| n.to_string() == value)
        .ok_or("current_arguments_invalid")
}
fn hex(value: &str) -> Result<[u8; 32], &'static str> {
    parse_hex(value)
        .filter(|n| *n != [0; 32])
        .ok_or("current_arguments_invalid")
}
fn read(path: &str, limit: usize) -> Result<Vec<u8>, &'static str> {
    ekdys_private::files::read(Path::new(path), limit, false)
        .map_err(|_| "current_material_unavailable")
}
fn report(owner: &Authority, deadline: Instant) -> Result<(), &'static str> {
    let state = owner.state()?;
    public(
        format_args!(
            "{}\n",
            serde_json::json!({
                "version":1, "stateHash":owner.record_hash()?, "generation":state.generation,
                "active":state.active, "pending":state.pending.is_some(),
                "instance":encode_hex(&state.selection.instance), "revision":state.selection.revision,
                "currentHash":encode_hex(&state.selection.hash),
                "candidate":state.pending.map(|s| serde_json::json!({"revision":s.revision,"currentHash":encode_hex(&s.hash)}))
            })
        ),
        deadline,
    )
}
fn public(arguments: std::fmt::Arguments<'_>, deadline: Instant) -> Result<(), &'static str> {
    ekdys_executor::local_channel::write_public(
        std::io::stdout().as_fd(),
        arguments.to_string().as_bytes(),
        deadline,
    )
    .map_err(|_| "current_receipt_unknown")
}
pub(super) fn run(args: &[OsString]) -> Result<(), &'static str> {
    let args: Vec<&str> = args
        .iter()
        .map(|s| s.to_str().ok_or("current_arguments_invalid"))
        .collect::<Result<_, _>>()?;
    if args.as_slice() == ["--help"] {
        return write_stdout(format_args!("{USAGE}\n"));
    }
    let mode = args.first().copied().ok_or("current_arguments_invalid")?;
    let valid = matches!(
        (mode, args.len()),
        ("init", 6)
            | ("inspect", 4)
            | ("activate", 8)
            | ("revoke", 5)
            | ("serve", 11)
            | ("supervise" | "deployment", 12)
    );
    if !valid {
        return Err("current_arguments_invalid");
    }
    // Validate every public selector before touching files or consuming secrets.
    let deployment = hex(args[2])?;
    let expected = if mode != "init" {
        Some(hex(args[3])?)
    } else {
        None
    };
    let selection = match mode {
        "init" => Some(Selection {
            deployment,
            instance: hex(args[3])?,
            revision: number(args[4])?,
            hash: hex(args[5])?,
        }),
        "activate" => Some(Selection {
            deployment,
            instance: hex(args[5])?,
            revision: number(args[6])?,
            hash: hex(args[7])?,
        }),
        _ => None,
    };
    let generation = if matches!(mode, "activate" | "revoke") {
        number(args[4])?
    } else {
        0
    };
    let service_lifetime = if matches!(mode, "supervise" | "deployment") {
        let seconds = number(args[11])?;
        if !(1..=900).contains(&seconds) {
            return Err("current_arguments_invalid");
        }
        Some(Duration::from_secs(seconds))
    } else {
        None
    };
    let serving = matches!(mode, "serve" | "supervise" | "deployment");
    let network = if serving {
        let address = args[4]
            .parse::<SocketAddrV4>()
            .map_err(|_| "current_arguments_invalid")?;
        let requests = number(args[10])?;
        let maximum = if mode == "deployment" {
            if address.ip().is_loopback() {
                Service::MAX_LOCAL_CURRENT_ACCEPTED
            } else {
                Service::MAX_DEPLOYMENT_ACCEPTED
            }
        } else {
            Service::MAX_ACCEPTED
        };
        if !(1..=maximum as u64).contains(&requests) {
            return Err("current_arguments_invalid");
        }
        let reference = Reference::new(args[9], SCOPE)?;
        let revocations =
            Revocations::new(args[8], &read(args[7], ekdys_peer::MAX_REVOCATION_BYTES)?)?;
        Some((
            address,
            requests,
            reference,
            revocations,
            read(args[5], ekdys_peer::MAX_ROOTS_BYTES)?,
            read(args[6], ekdys_peer::MAX_CHAIN_BYTES)?,
        ))
    } else {
        None
    };
    let deadline = Instant::now() + Duration::from_secs(900);
    let mut bytes = Zeroizing::new([0; 32 + ekdys_peer::MAX_KEY_BYTES + 1]);
    let size = secret_input(
        std::io::stdin().as_fd(),
        bytes.as_mut(),
        deadline.min(Instant::now() + Duration::from_secs(15)),
    )?;
    if (serving && size <= 32) || (!serving && size != 32) {
        return Err("current_secret_input_invalid");
    }
    let key = Zeroizing::new(bytes[..32].try_into().expect("checked input"));
    let check = || {
        if Instant::now() < deadline {
            Ok(())
        } else {
            Err("current_deadline_exceeded")
        }
    };
    let mut owner = if mode == "init" {
        Authority::initialize(Path::new(args[1]), selection.expect("init"), key, &check)?
    } else {
        Authority::open(
            Path::new(args[1]),
            deployment,
            expected.expect("open"),
            key,
            &check,
        )?
    };
    let result = (|| {
        match mode {
            "activate" => owner.activate(generation, selection.expect("activate"), &check)?,
            "revoke" => owner.revoke(generation, &check)?,
            "serve" | "supervise" | "deployment" => {
                let (address, requests, reference, revocations, roots, chain) =
                    network.expect("serve");
                let pairing = Pairing::new(
                    reference,
                    &roots,
                    &chain,
                    Zeroizing::new(bytes[32..size].to_vec()),
                    revocations,
                )?;
                let control = Control::new(Instant::now(), &|| false).with_deadline(deadline);
                let listener = Listener::bind(address, &control)?;
                public(
                    format_args!("current_listening {}\n", listener.local_addr()?),
                    deadline.min(Instant::now() + Duration::from_secs(15)),
                )?;
                let mut service = match service_lifetime {
                    Some(lifetime) if mode == "deployment" => Service::deployment(
                        listener,
                        pairing,
                        (Instant::now() + lifetime).min(deadline),
                        &|| false,
                        requests as usize,
                    )?,
                    Some(lifetime) => Service::supervised(
                        listener,
                        pairing,
                        (Instant::now() + lifetime).min(deadline),
                        &|| false,
                    )?,
                    None => Service::new(listener, pairing, &control),
                };
                let result: Result<(), &'static str> = (|| {
                    for _ in 0..requests {
                        let served = if service_lifetime.is_some() {
                            service.respond_next(1024, |raw, network| {
                                owner.respond(raw, &|| network.check_release())
                            })
                        } else {
                            owner.serve(&mut service, &control)
                        };
                        // Attempt the public receipt even if a response was lost,
                        // retaining any original publication/unknown failure.
                        let reported = report(
                            &owner,
                            deadline.min(Instant::now() + Duration::from_secs(15)),
                        );
                        served?;
                        reported?;
                    }
                    Ok(())
                })();
                match (result, service.close()) {
                    (result, Ok(())) => result?,
                    (Err(code), Err(_)) if code.contains("unknown") => {
                        return Err("current_unknown_cleanup_failed");
                    }
                    (_, Err(_)) => return Err("current_cleanup_failed"),
                }
            }
            _ => (),
        }
        report(
            &owner,
            deadline.min(Instant::now() + Duration::from_secs(15)),
        )
    })();
    match (result, owner.close()) {
        (result, Ok(())) => result,
        (Err(code), Err(_)) if code.contains("unknown") => Err("current_unknown_cleanup_failed"),
        (_, Err(_)) => Err("current_cleanup_failed"),
    }
}

fn secret_input(
    input: BorrowedFd<'_>,
    bytes: &mut [u8],
    deadline: Instant,
) -> Result<usize, &'static str> {
    use nix::{
        errno::Errno,
        poll::{PollFd, PollFlags, PollTimeout, poll},
        sys::stat::{SFlag, fstat},
        unistd::read,
    };
    let metadata = fstat(input).map_err(|_| "current_secret_input_unavailable")?;
    if SFlag::from_bits_truncate(metadata.st_mode) & SFlag::S_IFMT != SFlag::S_IFIFO {
        return Err("current_secret_input_requires_pipe");
    }
    #[cfg(target_os = "linux")]
    let anonymous = {
        use nix::sys::statfs::{FsType, fstatfs};

        // Linux reports a link for pipe(2) descriptors. Named FIFOs belong to
        // their backing filesystem, even after unlink.
        const PIPEFS_MAGIC: FsType = FsType(0x5049_5045);
        fstatfs(input)
            .map_err(|_| "current_secret_input_unavailable")?
            .filesystem_type()
            == PIPEFS_MAGIC
    };
    #[cfg(not(target_os = "linux"))]
    let anonymous = metadata.st_nlink == 0;
    if !anonymous {
        return Err("current_secret_input_requires_pipe");
    }
    let mut size = 0;
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or("current_secret_input_expired")?;
        let mut pollfd = [PollFd::new(input, PollFlags::POLLIN)];
        let timeout = PollTimeout::try_from(remaining.as_millis().clamp(1, 25))
            .map_err(|_| "current_secret_input_expired")?;
        match poll(&mut pollfd, timeout) {
            Ok(0) | Err(Errno::EINTR) => continue,
            Err(_) => return Err("current_secret_input_unavailable"),
            Ok(_) => (),
        }
        if Instant::now() >= deadline {
            return Err("current_secret_input_expired");
        }
        match read(input, &mut bytes[size..]) {
            Ok(0) => return Ok(size),
            Ok(count) => {
                size += count;
                if size == bytes.len() {
                    return Err("current_secret_input_invalid");
                }
            }
            Err(Errno::EINTR) => (),
            Err(_) => return Err("current_secret_input_unavailable"),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn secret_input_rejects_named_fifo_after_unlink() {
        use nix::{
            fcntl::{OFlag, open},
            sys::stat::Mode,
            unistd::{mkdtemp, mkfifo},
        };

        let directory = mkdtemp(&std::env::temp_dir().join("ekdys-current-pipe-XXXXXX")).unwrap();
        let path = directory.join("input");
        mkfifo(&path, Mode::S_IRUSR | Mode::S_IWUSR).unwrap();
        let input = open(
            &path,
            OFlag::O_RDONLY | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .unwrap();
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(directory).unwrap();
        assert_eq!(
            secret_input(
                input.as_fd(),
                &mut [0; 33],
                Instant::now() + Duration::from_secs(1),
            ),
            Err("current_secret_input_requires_pipe")
        );
    }

    #[test]
    fn secret_pipe_timeout_overflow_and_exact_eof_are_bounded() {
        use nix::unistd::{pipe, write};
        let (input, output) = pipe().unwrap();
        let mut bytes = Zeroizing::new([0; 33]);
        assert_eq!(
            secret_input(
                input.as_fd(),
                bytes.as_mut(),
                Instant::now() + Duration::from_millis(20)
            ),
            Err("current_secret_input_expired")
        );
        write(&output, &[7; 32]).unwrap();
        drop(output);
        assert_eq!(
            secret_input(
                input.as_fd(),
                bytes.as_mut(),
                Instant::now() + Duration::from_secs(1)
            ),
            Ok(32)
        );
        let (input, output) = pipe().unwrap();
        write(&output, &[7; 33]).unwrap();
        assert_eq!(
            secret_input(
                input.as_fd(),
                bytes.as_mut(),
                Instant::now() + Duration::from_secs(1)
            ),
            Err("current_secret_input_invalid")
        );
    }
}
