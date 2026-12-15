//! Validate the actual Darwin launch resources before reading any request.

use std::io;

pub(super) fn apply() -> Result<(), &'static str> {
    check_channel()?;
    check_descriptors()
}

fn check_descriptors() -> Result<(), &'static str> {
    const UNAVAILABLE: &str = "worker_limits_unavailable";
    // A fourth slot detects extra descriptors even above the new NOFILE limit.
    let mut buffer = [nix::libc::proc_fdinfo {
        proc_fd: -1,
        proc_fdtype: 0,
    }; 4];
    let [a, b, c] = nix::unistd::open_fds(&mut buffer).map_err(|_| UNAVAILABLE)? else {
        return Err(UNAVAILABLE);
    };
    let mut descriptors = [a.proc_fd, b.proc_fd, c.proc_fd];
    descriptors.sort_unstable();
    if descriptors != [0, 1, 2] {
        return Err(UNAVAILABLE);
    }
    Ok(())
}

fn check_channel() -> Result<(), &'static str> {
    use nix::{
        sys::{
            socket::{SockType, UnixAddr, getpeername, getsockname, getsockopt, sockopt},
            stat::{SFlag, fstat, stat},
        },
        unistd::{getegid, geteuid, getpeereid, getppid},
    };
    use std::os::fd::{AsFd, AsRawFd};

    const UNAVAILABLE: &str = "worker_limits_unavailable";
    // Darwin returns padded NUL bytes for an unnamed socketpair address.
    let anonymous = |address: UnixAddr| {
        address.path().is_none_or(|path| {
            path.as_os_str()
                .as_encoded_bytes()
                .iter()
                .all(|byte| *byte == 0)
        })
    };
    let stdin = io::stdin();
    let channel = stdin.as_fd();
    let parent = getppid();
    let input = fstat(channel).map_err(|_| UNAVAILABLE)?;
    let output = fstat(io::stdout().as_fd()).map_err(|_| UNAVAILABLE)?;
    let diagnostic = fstat(io::stderr().as_fd()).map_err(|_| UNAVAILABLE)?;
    // The fixed OS device is an expected sink, never caller-provided metadata.
    let null = stat("/dev/null").map_err(|_| UNAVAILABLE)?;
    if input.st_mode & SFlag::S_IFMT.bits() != SFlag::S_IFSOCK.bits()
        || output.st_mode & SFlag::S_IFMT.bits() != SFlag::S_IFSOCK.bits()
        || (input.st_dev, input.st_ino) != (output.st_dev, output.st_ino)
        || diagnostic.st_mode & SFlag::S_IFMT.bits() != SFlag::S_IFCHR.bits()
        || null.st_mode & SFlag::S_IFMT.bits() != SFlag::S_IFCHR.bits()
        || diagnostic.st_rdev != null.st_rdev
        || parent.as_raw() <= 1
        || getsockopt(&channel, sockopt::SockType).map_err(|_| UNAVAILABLE)? != SockType::Stream
        || getsockopt(&channel, sockopt::LocalPeerPid).map_err(|_| UNAVAILABLE)? != parent.as_raw()
        || getpeereid(channel).map_err(|_| UNAVAILABLE)? != (geteuid(), getegid())
        || !getsockname::<UnixAddr>(channel.as_raw_fd())
            .map_err(|_| UNAVAILABLE)
            .map(anonymous)?
        || !getpeername::<UnixAddr>(channel.as_raw_fd())
            .map_err(|_| UNAVAILABLE)
            .map(anonymous)?
        || getppid() != parent
    {
        return Err(UNAVAILABLE);
    }
    Ok(())
}
