//! Exact secret input shared by the two trusted command-line entry points.

use nix::{
    errno::Errno,
    sys::stat::{SFlag, fstat},
    unistd::read,
};
use std::{
    io::{self, Read},
    os::fd::AsFd,
};
use zeroize::Zeroizing;

pub(super) fn read_exact<const BYTES: usize>(
    [unavailable, requires_pipe, invalid]: [&'static str; 3],
    require_eof: bool,
) -> Result<Zeroizing<[u8; BYTES]>, &'static str> {
    let input = io::stdin();
    if let Some(files) = ekdys_server::current::files::active() {
        files.check()?;
        let mut input = ekdys_executor::local_channel::LocalChannel::new(input.as_fd())?;
        input.deadline = input.deadline.min(files.deadline()?);
        let mut bytes = Zeroizing::new([0; BYTES]);
        input.read_exact(&mut *bytes).map_err(|_| unavailable)?;
        if require_eof {
            let mut extra = Zeroizing::new([0; 1]);
            if input.read(&mut *extra).map_err(|_| unavailable)? != 0 {
                return Err(invalid);
            }
        }
        files.check()?;
        return Ok(bytes);
    }

    let status = fstat(&input).map_err(|_| unavailable)?;
    if SFlag::from_bits_truncate(status.st_mode) & SFlag::S_IFMT != SFlag::S_IFIFO {
        return Err(requires_pipe);
    }
    // Borrow the descriptor, avoiding std's additional shared stdin buffer.
    let mut bytes = Zeroizing::new([0; BYTES]);
    let mut size = 0;
    while size < bytes.len() {
        match read(&input, &mut bytes[size..]) {
            Ok(0) => return Err(invalid),
            Ok(count) => size += count,
            Err(Errno::EINTR) => continue,
            Err(_) => return Err(unavailable),
        }
    }
    if require_eof {
        let mut extra = Zeroizing::new([0; 1]);
        loop {
            match read(&input, extra.as_mut()) {
                Ok(0) => break,
                Ok(_) => return Err(invalid),
                Err(Errno::EINTR) => continue,
                Err(_) => return Err(unavailable),
            }
        }
    }
    Ok(bytes)
}
