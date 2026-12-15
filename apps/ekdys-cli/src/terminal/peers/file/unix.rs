use super::LocalChannel;
use std::{
    ffi::OsStr,
    fs::{File, Metadata},
    io,
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::Path,
};

pub(super) fn selected(
    _: &mut LocalChannel<'_>,
    _: bool,
    resuming: bool,
) -> Result<File, &'static str> {
    let file = File::from(
        io::stdout()
            .as_fd()
            .try_clone_to_owned()
            .map_err(|_| "peer_file_invalid")?,
    );
    if resuming {
        use nix::fcntl::{FcntlArg, OFlag, fcntl};
        let flags = fcntl(&file, FcntlArg::F_GETFL)
            .map(OFlag::from_bits_retain)
            .map_err(|_| "peer_file_invalid")?;
        if flags.contains(OFlag::O_APPEND) || flags & OFlag::O_ACCMODE != OFlag::O_RDWR {
            return Err("peer_file_invalid");
        }
    }
    Ok(file)
}

pub(super) fn private(_: &File, stat: &Metadata) -> bool {
    stat.mode() & 0o077 == 0 && stat.uid() == nix::unistd::geteuid().as_raw() && stat.nlink() == 1
}

pub(super) fn open_source(bytes: &[u8]) -> Result<File, &'static str> {
    let path = Path::new(OsStr::from_bytes(bytes));
    if !path.is_absolute() {
        return Err("peer_file_invalid");
    }
    let flags = nix::fcntl::OFlag::O_NOFOLLOW | nix::fcntl::OFlag::O_NONBLOCK;
    File::options()
        .read(true)
        .custom_flags(flags.bits())
        .open(path)
        .map_err(|_| "peer_file_invalid")
}
