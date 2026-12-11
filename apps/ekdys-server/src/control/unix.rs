//! Unix input readiness, owner exit notifications and secret source validation.

use super::InputSource;
use nix::{
    errno::Errno,
    sys::{
        select::{FD_SETSIZE, FdSet, select},
        time::TimeVal,
    },
    unistd::read,
};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};

use std::{io, os::unix::net::UnixStream};

pub(crate) type ExitNotification = UnixStream;

pub(crate) fn notification() -> Result<(UnixStream, UnixStream), &'static str> {
    UnixStream::pair().map_err(|_| "owner_notification_failed")
}

pub(crate) type Owner<'a> = BorrowedFd<'a>;

pub(crate) fn owner(exit: &ExitNotification) -> Owner<'_> {
    exit.as_fd()
}

pub(crate) fn stdin() -> Result<io::Stdin, &'static str> {
    Ok(io::stdin())
}

const MAX_OWNERS: usize = 3;

impl<Fd: AsFd> InputSource for Fd {
    type Owner<'a> = BorrowedFd<'a>;

    #[cfg(feature = "sqlcipher")]
    fn require_secret_source(&self) -> Result<(), &'static str> {
        use nix::sys::stat::{SFlag, fstat};

        // Protected supervision uses a verified anonymous socket. Standalone
        // storage accepts only inherited FIFO input for its wrapping root.
        if ekdys_server::current::files::active().is_some() {
            ekdys_executor::local_channel::LocalChannel::new(self.as_fd())?;
            return Ok(());
        }
        let status = fstat(self).map_err(|_| "storage_root_unavailable")?;
        if SFlag::from_bits_truncate(status.st_mode) & SFlag::S_IFMT != SFlag::S_IFIFO {
            return Err("storage_root_requires_pipe");
        }
        Ok(())
    }

    fn owner_exited(&self, owners: &[BorrowedFd<'_>]) -> io::Result<bool> {
        wait_for_owner_or_input(None, owners)
    }

    fn read(&self, bytes: &mut [u8], owners: &[BorrowedFd<'_>]) -> io::Result<Option<usize>> {
        loop {
            if wait_for_owner_or_input(Some(self.as_fd()), owners)? {
                return Ok(None);
            }
            match read(self, bytes) {
                Err(Errno::EINTR | Errno::EAGAIN) => continue,
                result => return result.map(Some).map_err(Into::into),
            }
        }
    }
}

/// Each background owner has one write endpoint. EOF on any endpoint
/// stops management without a reader thread or periodic timeout.
fn wait_for_owner_or_input(
    input: Option<BorrowedFd<'_>>,
    owners: &[BorrowedFd<'_>],
) -> io::Result<bool> {
    if input.is_none() && owners.is_empty() {
        return Ok(false);
    }
    // nix asserts this boundary when inserting descriptors. Reject an
    // unsupported inherited descriptor explicitly instead of panicking.
    if owners.len() > MAX_OWNERS
        || input
            .into_iter()
            .chain(owners.iter().copied())
            .any(|fd| !usize::try_from(fd.as_raw_fd()).is_ok_and(|fd| fd < FD_SETSIZE))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    loop {
        // select can alter both its sets and timeout on interruption, so
        // rebuild them before every retry. Unlike macOS poll, it also
        // supports terminal and /dev/null control inputs.
        let mut readable = FdSet::new();
        if let Some(input) = input {
            readable.insert(input);
        }
        for owner in owners {
            readable.insert(*owner);
        }
        let mut zero = TimeVal::new(0, 0);
        match select(
            None,
            Some(&mut readable),
            None,
            None,
            if input.is_some() {
                None
            } else {
                Some(&mut zero)
            },
        ) {
            Ok(_) => return Ok(owners.iter().any(|owner| readable.contains(*owner))),
            Err(Errno::EINTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
}
