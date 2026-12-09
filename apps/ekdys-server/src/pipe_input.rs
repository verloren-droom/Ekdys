//! Unbuffered secret input from a verified supervisor channel or anonymous pipe.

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

fn require_pipe(
    input: &io::Stdin,
    unavailable: &'static str,
    requires_pipe: &'static str,
) -> Result<(), &'static str> {
    let status = fstat(input).map_err(|_| unavailable)?;
    if SFlag::from_bits_truncate(status.st_mode) & SFlag::S_IFMT != SFlag::S_IFIFO {
        return Err(requires_pipe);
    }
    Ok(())
}

fn read_pipe(
    input: &io::Stdin,
    bytes: &mut [u8],
    unavailable: &'static str,
) -> Result<usize, &'static str> {
    // Avoid creating an additional copy of the input in the shared stdin buffer.
    loop {
        match read(input, bytes) {
            Err(Errno::EINTR) => continue,
            result => return result.map_err(|_| unavailable),
        }
    }
}

fn fill(
    bytes: &mut [u8],
    mut read: impl FnMut(&mut [u8]) -> Result<usize, &'static str>,
) -> Result<usize, &'static str> {
    let mut size = 0;
    while size < bytes.len() {
        let count = read(&mut bytes[size..])?;
        if count == 0 {
            break;
        }
        size += count;
    }
    Ok(size)
}

/// Read to EOF into caller-owned storage with one spare byte to detect overflow.
pub fn read_bounded(
    bytes: &mut [u8],
    [unavailable, requires_pipe, invalid]: [&'static str; 3],
    minimum: usize,
) -> Result<usize, &'static str> {
    let input = io::stdin();
    if let Some(files) = crate::current::files::active() {
        let mut source = ekdys_executor::local_channel::LocalChannel::new(input.as_fd())?;
        source.deadline = source.deadline.min(files.deadline()?);
        let size = fill(bytes, |remaining| {
            files.check()?;
            source.read(remaining).map_err(|_| unavailable)
        })?;
        if size < minimum || size == bytes.len() {
            return Err(invalid);
        }
        files.check()?;
        return Ok(size);
    }
    require_pipe(&input, unavailable, requires_pipe)?;
    let size = fill(bytes, |remaining| read_pipe(&input, remaining, unavailable))?;
    if size < minimum || size == bytes.len() {
        return Err(invalid);
    }
    Ok(size)
}

/// Read one fixed-size secret, optionally requiring that it ends the stream.
pub fn read_exact<const BYTES: usize>(
    [unavailable, requires_pipe, invalid]: [&'static str; 3],
    require_eof: bool,
) -> Result<Zeroizing<[u8; BYTES]>, &'static str> {
    let input = io::stdin();
    if let Some(files) = crate::current::files::active() {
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

    require_pipe(&input, unavailable, requires_pipe)?;
    let mut bytes = Zeroizing::new([0; BYTES]);
    if fill(bytes.as_mut(), |remaining| {
        read_pipe(&input, remaining, unavailable)
    })? != BYTES
    {
        return Err(invalid);
    }
    if require_eof {
        let mut extra = Zeroizing::new([0; 1]);
        if read_pipe(&input, extra.as_mut(), unavailable)? != 0 {
            return Err(invalid);
        }
    }
    Ok(bytes)
}
