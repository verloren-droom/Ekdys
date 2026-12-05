//! Native bulk transport for a trusted controller. stdin is its anonymous
//! control socket; descriptor 1 is the already selected regular file.
mod progress;
use super::{LocalChannel, Pairing, approve, deliver, input_error, ready};
use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_peer::{
    COMPRESSIBLE_FILE_SCOPE, Control, FILE_TRANSFER_SCOPE, FileContent, FilePrefix, FileTransfers,
    Listener,
};
use ekdys_private::{
    envelope::ConfidentialKey,
    stream::{SealedReader, SealedWriter},
};
use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{self, Read, Seek},
    net::SocketAddrV4,
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    time::Duration,
};
use zeroize::Zeroizing;

const USAGE: &str = "p2p file (send|forward) IPV4:PORT TLS_NAME PEER_CERT_SHA256 | p2p file (receive|resume-receive|repair-receive) IPV4:PORT PEER_CERT_SHA256 [--compress] [--progress]";

pub(super) fn run(args: &[OsString]) -> Result<(), &'static str> {
    let mut args = args;
    let (mut compression, mut show_progress) = (false, false);
    while let [rest @ .., flag] = args {
        if flag == "--compress" && !compression {
            compression = true;
        } else if flag == "--progress" && !show_progress {
            show_progress = true;
        } else {
            break;
        }
        args = rest;
    }
    let (mode, address, name, pin) = match args {
        [_, mode, address, name, pin] if mode == "send" || mode == "forward" => {
            (mode, address, name.to_str().ok_or(USAGE)?, pin)
        }
        [_, mode, address, pin]
            if mode == "receive" || mode == "resume-receive" || mode == "repair-receive" =>
        {
            (mode, address, "", pin)
        }
        _ => return Err(USAGE),
    };
    let resuming = mode == "resume-receive";
    let repairing = mode == "repair-receive";
    let receiving = mode == "receive" || resuming || repairing;
    let sealed = mode != "send";
    let address: SocketAddrV4 = address.to_str().ok_or(USAGE)?.parse().map_err(|_| USAGE)?;
    ekdys_peer::validate_address(address, receiving)?;
    if !receiving {
        rustls::pki_types::ServerName::try_from(name).map_err(|_| "peer_name_invalid")?;
    }
    let pin = parse_hex::<32>(pin.to_str().ok_or(USAGE)?).ok_or("peer_reference_invalid")?;
    let input = io::stdin();
    let mut channel = LocalChannel::new(input.as_fd()).map_err(|_| "peer_channel_required")?;
    let mut file = File::from(
        io::stdout()
            .as_fd()
            .try_clone_to_owned()
            .map_err(|_| "peer_file_invalid")?,
    );
    let stat = file.metadata().map_err(|_| "peer_file_invalid")?;
    if !stat.is_file()
        || file.stream_position().map_err(|_| "peer_file_invalid")? != 0
        || sealed
            && (stat.mode() & 0o077 != 0
                || stat.uid() != nix::unistd::geteuid().as_raw()
                || stat.nlink() > 1)
    {
        return Err("peer_file_invalid");
    }
    if receiving {
        file.try_lock().map_err(|_| "peer_file_candidate_busy")?;
        if resuming {
            let flags = nix::fcntl::fcntl(&file, nix::fcntl::FcntlArg::F_GETFL)
                .map(nix::fcntl::OFlag::from_bits_retain)
                .map_err(|_| "peer_file_invalid")?;
            if flags.contains(nix::fcntl::OFlag::O_APPEND)
                || flags & nix::fcntl::OFlag::O_ACCMODE != nix::fcntl::OFlag::O_RDWR
            {
                return Err("peer_file_invalid");
            }
        }
        if !resuming && file.metadata().map_err(|_| "peer_file_invalid")?.len() != 0 {
            return Err("peer_file_invalid");
        }
    }
    let scope = if compression {
        COMPRESSIBLE_FILE_SCOPE
    } else {
        FILE_TRANSFER_SCOPE
    };
    let pairing = Pairing::read_local(&mut channel, &pin, scope)?;
    let mut length = [0; 8];
    let mut digest = [0; 32];
    let mut seconds = [0; 4];
    channel
        .read_exact(&mut length)
        .and_then(|()| channel.read_exact(&mut digest))
        .and_then(|()| channel.read_exact(&mut seconds))
        .map_err(input_error)?;
    let length = u64::from_be_bytes(length);
    let seconds = u32::from_be_bytes(seconds);
    if seconds == 0 || !sealed && stat.len() != length {
        return Err("peer_file_invalid");
    }
    let content = FileContent::new(length, digest)?;
    let key = if sealed {
        let mut bytes = Zeroizing::new([0u8; 32]);
        channel.read_exact(bytes.as_mut()).map_err(input_error)?;
        Some(ConfidentialKey::new(bytes))
    } else {
        None
    };
    let original = if repairing {
        Some(repair_source(&mut channel, &stat)?)
    } else {
        None
    };
    let mut description = serde_json::json!({
        "mode": mode.to_str().ok_or(USAGE)?, "address": address, "tlsName": name,
        "peer": encode_hex(&pin), "sha256": encode_hex(&digest), "bytes": length.to_string(), "seconds": seconds,
        "device":stat.dev().to_string(), "inode":stat.ino().to_string()
    });
    if compression {
        description["compression"] = "lz4".into();
    }
    if show_progress {
        description["progress"] = true.into();
    }
    if let Some((_, source)) = &original {
        description["sourceDevice"] = source.dev().to_string().into();
        description["sourceInode"] = source.ino().to_string().into();
    }
    approve(&mut channel, Some((10, &description.to_string())))?;
    let expires = channel
        .started
        .checked_add(Duration::from_secs(u64::from(seconds)))
        .ok_or("peer_file_invalid")?;
    let idle = channel.idle_observer();
    let cancelled = || !idle();
    let slots = FileTransfers::new(1, 1, None)?;
    let transfer = slots.admit(pin, content, expires, &cancelled, &|| Ok(()))?;
    let output = std::cell::RefCell::new(progress::Output::new(input.as_fd()));
    let report = |value| output.borrow_mut().update(value);
    let transfer = if show_progress {
        transfer.with_progress(&report)
    } else {
        transfer
    };
    if receiving {
        let key = key.as_ref().ok_or("peer_file_invalid")?;
        let mut prefix = FilePrefix::default();
        let observe = |bytes: &[u8]| {
            if std::time::Instant::now() >= expires || cancelled() {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            prefix.extend(bytes)
        };
        let mut candidate = if let Some((source, _)) = original {
            SealedWriter::recover_from(&mut file, source, key, &digest, length, observe)
                .map_err(checkpoint_error)?
        } else if resuming {
            SealedWriter::resume(&mut file, key, &digest, length, observe)
                .map_err(checkpoint_error)?
        } else {
            SealedWriter::new(&mut file, key, &digest, length)
        };
        let listener = Listener::bind(
            address,
            &Control::new(channel.started, &cancelled).with_deadline(expires),
        )?;
        ready(&mut channel, listener.local_addr()?)?;
        transfer.receive_from(&listener, pairing, &mut candidate, prefix)?;
        candidate
            .finish()
            .and_then(|file| file.sync_all())
            .map_err(ekdys_peer::file_candidate_error)?;
    } else {
        ready(&mut channel, address)?;
        if let Some(key) = key {
            transfer.send(
                pairing,
                address,
                name,
                &mut SealedReader::new(&mut file, &key, &digest, length),
            )?;
        } else {
            transfer.send(pairing, address, name, &mut file)?;
        }
    }
    channel.deadline = expires;
    output
        .into_inner()
        .finish(&mut channel)
        .map_err(|_| "peer_exchange_unknown")?;
    deliver(&mut channel, 11, &digest)
}

fn checkpoint_error(error: io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::InvalidData => "peer_file_checkpoint_invalid",
        io::ErrorKind::ConnectionAborted => "peer_file_interrupted",
        _ => ekdys_peer::file_candidate_error(error),
    }
}

// The trusted local controller selects both file identities before approval;
// only the empty destination is writable. No source path enters the wire.
fn repair_source(
    channel: &mut LocalChannel<'_>,
    target: &std::fs::Metadata,
) -> Result<(File, std::fs::Metadata), &'static str> {
    let mut count = [0u8; 2];
    channel.read_exact(&mut count).map_err(input_error)?;
    let count = usize::from(u16::from_be_bytes(count));
    if !(1..=4096).contains(&count) {
        return Err("peer_file_invalid");
    }
    let mut bytes = Zeroizing::new(vec![0; count]);
    channel.read_exact(&mut bytes).map_err(input_error)?;
    let path = std::path::Path::new(std::ffi::OsStr::from_bytes(&bytes));
    if !path.is_absolute() {
        return Err("peer_file_invalid");
    }
    let flags = nix::fcntl::OFlag::O_NOFOLLOW | nix::fcntl::OFlag::O_NONBLOCK;
    let source = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits())
        .open(path)
        .map_err(|_| "peer_file_invalid")?;
    let stat = source.metadata().map_err(|_| "peer_file_invalid")?;
    if !stat.is_file()
        || stat.mode() & 0o077 != 0
        || stat.uid() != nix::unistd::geteuid().as_raw()
        || stat.nlink() != 1
        || (stat.dev(), stat.ino()) == (target.dev(), target.ino())
    {
        return Err("peer_file_invalid");
    }
    source
        .try_lock_shared()
        .map_err(|_| "peer_file_candidate_busy")?;
    Ok((source, stat))
}
