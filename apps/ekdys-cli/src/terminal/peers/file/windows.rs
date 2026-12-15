use super::{LocalChannel, selected_path};
use ekdys_private::files;
use std::{
    fs::{File, Metadata},
    path::Path,
};

pub(super) fn selected(
    channel: &mut LocalChannel<'_>,
    receiving: bool,
    _: bool,
) -> Result<File, &'static str> {
    open(&selected_path(channel)?, receiving)
}

pub(super) fn private(file: &File, _: &Metadata) -> bool {
    files::has_private_access(file) && files::has_single_link(file)
}

pub(super) fn open_source(bytes: &[u8]) -> Result<File, &'static str> {
    open(bytes, false)
}

fn open(bytes: &[u8], receiving: bool) -> Result<File, &'static str> {
    let path = Path::new(std::str::from_utf8(bytes).map_err(|_| "peer_file_invalid")?);
    files::open_local_file(path, receiving).map_err(|_| "peer_file_invalid")
}
