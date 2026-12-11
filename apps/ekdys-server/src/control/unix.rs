//! Unix input readiness, owner exit notifications and secret source validation.

use super::{InputSource, Ready};
use nix::{
    errno::Errno,
    sys::{
        select::{FD_SETSIZE, FdSet, select},
        time::TimeVal,
    },
    unistd::read,
};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};

use std::io;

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

    fn read(&self, bytes: &mut [u8]) -> io::Result<usize> {
        read(self, bytes).map_err(Into::into)
    }

    /// Each background owner has one write endpoint. EOF on any endpoint
    /// stops management without a reader thread or periodic timeout.
    fn ready(&self, owners: &[BorrowedFd<'_>], wait: bool) -> Result<Ready, &'static str> {
        if owners.len() > MAX_OWNERS {
            return Err("control_io");
        }
        let input = self.as_fd();
        // nix asserts this boundary when inserting descriptors. Reject an
        // unsupported inherited descriptor explicitly instead of panicking.
        if std::iter::once(input)
            .chain(owners.iter().copied())
            .any(|fd| !usize::try_from(fd.as_raw_fd()).is_ok_and(|fd| fd < FD_SETSIZE))
        {
            return Err("control_io");
        }
        loop {
            // select can alter both its sets and timeout on interruption, so
            // rebuild them before every retry. Unlike macOS poll, it also
            // supports terminal and /dev/null control inputs.
            let mut readable = FdSet::new();
            readable.insert(input);
            for owner in owners {
                readable.insert(*owner);
            }
            let mut zero = TimeVal::new(0, 0);
            match select(
                None,
                Some(&mut readable),
                None,
                None,
                if wait { None } else { Some(&mut zero) },
            ) {
                Ok(_) => {
                    // Exit always takes precedence over input, including
                    // commands already prefetched into the fixed buffer.
                    if owners.iter().any(|owner| readable.contains(*owner)) {
                        return Ok(Ready::OwnerExited);
                    }
                    if readable.contains(input) {
                        return Ok(Ready::Input);
                    }
                    if !wait {
                        return Ok(Ready::None);
                    }
                }
                Err(Errno::EINTR) => {}
                Err(_) => return Err("control_io"),
            }
        }
    }
}
