use super::{ReadKind, Reader};
use nix::{
    errno::Errno,
    sys::stat::{SFlag, fstat},
    unistd::read,
};
use std::{
    io::{self, Read},
    os::fd::AsFd,
};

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

pub(super) fn with_reader<T>(
    unavailable: &'static str,
    requires_pipe: &'static str,
    kind: ReadKind,
    consume: impl FnOnce(&mut Reader<'_>, bool) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let input = io::stdin();
    if let Some(files) = crate::current::files::active() {
        let check_each_read = matches!(kind, ReadKind::Bounded);
        if !check_each_read {
            files.check()?;
        }
        let mut source = ekdys_executor::local_channel::LocalChannel::new(input.as_fd())?;
        source.deadline = source.deadline.min(files.deadline()?);
        let value = consume(
            &mut |bytes| {
                // A fixed frame is checked before reading and again before
                // delivery. A bounded stream is also checked at each refill.
                if check_each_read {
                    files.check()?;
                }
                source.read(bytes).map_err(|_| unavailable)
            },
            true,
        )?;
        files.check()?;
        return Ok(value);
    }
    require_pipe(&input, unavailable, requires_pipe)?;
    consume(&mut |bytes| read_pipe(&input, bytes, unavailable), false)
}
