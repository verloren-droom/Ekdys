//! Validate the actual Darwin launch resources before reading any request.

use std::io;

pub(super) fn apply() -> Result<(), &'static str> {
    check_channel()?;
    check_descriptors()
}

fn check_descriptors() -> Result<(), &'static str> {
    use nix::{
        dir::Dir,
        fcntl::OFlag,
        sys::{stat::Mode, statfs::fstatfs},
    };
    use std::os::fd::AsRawFd;

    const UNAVAILABLE: &str = "worker_limits_unavailable";
    // devfs enumerates actual open descriptors, including inherited numbers
    // above the newly lowered NOFILE limit. Never follow or read their targets.
    let directory = Dir::open(
        "/dev/fd",
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW,
        Mode::empty(),
    )
    .map_err(|_| UNAVAILABLE)?;
    if fstatfs(&directory)
        .map_err(|_| UNAVAILABLE)?
        .filesystem_type_name()
        != "devfs"
    {
        return Err(UNAVAILABLE);
    }
    let directory_fd = directory.as_raw_fd();
    if directory_fd < 3 {
        return Err(UNAVAILABLE);
    }
    let mut seen = 0;
    // Allow at most stdio, this directory, and optional dot entries. Refuse
    // unexpected ownership immediately; do not close someone else's handles.
    for (index, entry) in directory.into_iter().enumerate() {
        if index >= 6 {
            return Err(UNAVAILABLE);
        }
        let entry = entry.map_err(|_| UNAVAILABLE)?;
        let name = entry.file_name().to_bytes();
        if matches!(name, b"." | b"..") {
            continue;
        }
        let descriptor = std::str::from_utf8(name)
            .ok()
            .and_then(|name| name.parse::<i32>().ok())
            .ok_or(UNAVAILABLE)?;
        seen |= match descriptor {
            0 => 1,
            1 => 2,
            2 => 4,
            fd if fd == directory_fd => 8,
            _ => return Err(UNAVAILABLE),
        };
    }
    if seen != 15 {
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
