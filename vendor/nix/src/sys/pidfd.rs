//! Linux process descriptors (since Linux 5.3).

use crate::{errno::Errno, unistd::Pid, Result};
use std::os::fd::{FromRawFd, OwnedFd};

/// Open a close-on-exec descriptor referring to `pid`.
///
/// The descriptor becomes readable when the process exits. This operation
/// does not wait for, reap, signal, or establish parenthood of the process.
/// See [`pidfd_open(2)`](https://man7.org/linux/man-pages/man2/pidfd_open.2.html).
pub fn pidfd_open(pid: Pid) -> Result<OwnedFd> {
    // SAFETY: pidfd_open takes scalar arguments and returns a new descriptor.
    // Zero flags requests the kernel's atomically close-on-exec default.
    let descriptor = unsafe { libc::syscall(libc::SYS_pidfd_open, pid.as_raw(), 0u32) };
    let descriptor = Errno::result(descriptor)?;
    // SAFETY: a successful syscall returns a newly owned, valid descriptor.
    Ok(unsafe { OwnedFd::from_raw_fd(descriptor as libc::c_int) })
}
