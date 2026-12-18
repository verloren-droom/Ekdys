//! Optional diagnostic for a validated private terminal command. The caller
//! owns the transaction and restores the terminal before returning its result.
use nix::{
    fcntl::{OFlag, openat},
    sys::stat::Mode,
    unistd::close,
};
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Seek, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

pub fn split(args: &[OsString]) -> (Option<&Path>, &[OsString]) {
    match args {
        [flag, path, rest @ ..] if flag == "--log" => (Some(Path::new(path)), rest),
        _ => (None, args),
    }
}

pub fn run(
    path: Option<&Path>,
    area: &'static str,
    action: &str,
    execute: impl FnOnce() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let Some(path) = path else {
        return execute();
    };
    // Only call after matching the command's allowlist. Never serialize argv,
    // terminal output, the error text or any transaction data.
    let name = path.file_name().ok_or("terminal_summary_create_failed")?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let directory = File::options()
        .read(true)
        .custom_flags(nix::libc::O_DIRECTORY)
        .open(parent)
        .map_err(|_| "terminal_summary_create_failed")?;
    let flags =
        OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    let mut file = File::from(
        openat(&directory, name, flags, Mode::S_IRUSR | Mode::S_IWUSR)
            .map_err(|_| "terminal_summary_create_failed")?,
    );
    let write = |file: &mut File, status: &str, code: &str| -> io::Result<()> {
        file.rewind()?;
        writeln!(
            file,
            r#"{{"version":1,"operation":"{area}.{action}","status":"{status}","exitCode":{code}}}"#
        )?;
        let length = file.stream_position()?;
        file.set_len(length)?;
        file.sync_all()
    };
    write(&mut file, "running", "null")
        .and_then(|()| directory.sync_all())
        .map_err(|_| "terminal_summary_create_failed")?;
    drop(directory);
    let result = execute();
    let written = match result {
        Ok(()) => write(&mut file, "succeeded", "0"),
        Err(_) => write(&mut file, "failed", "1"),
    };
    let closed = close(file);
    if written.is_err() || closed.is_err() {
        return Err("terminal_summary_failed_operation_unknown");
    }
    result
}
