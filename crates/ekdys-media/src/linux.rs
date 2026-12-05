use super::*;
use nix::{
    fcntl::{FcntlArg, OFlag, fcntl},
    poll::{PollFd, PollFlags, PollTimeout, poll},
};
use ring::digest::{SHA256, digest};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::{
            fs::{MetadataExt, OpenOptionsExt},
            net::UnixStream,
            process::{CommandExt, ExitStatusExt},
        },
    },
    process::{Command, Stdio},
    time::Duration,
};

fn hex(bytes: &[u8]) -> String {
    ekdys_core::encoding::encode_hex(bytes)
}
fn selected(path: &std::path::Path, hash: &[u8; 32]) -> Result<File, MediaError> {
    if !path.is_absolute() {
        return Err(MediaError::new("media_backend_path", "select"));
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_CLOEXEC | nix::libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| MediaError::io("media_backend_unavailable", "select", e))?;
    let meta = file
        .metadata()
        .map_err(|e| MediaError::io("media_backend_metadata", "select", e))?;
    if !meta.is_file()
        || meta.mode() & 0o022 != 0
        || meta.len() > 16 * 1024 * 1024
        || meta.len() < 64
    {
        return Err(MediaError::new("media_backend_type", "select"));
    }
    let mut data = Vec::new();
    (&mut file)
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut data)
        .map_err(|e| MediaError::io("media_backend_read", "select", e))?;
    if !(64..=16 * 1024 * 1024).contains(&data.len()) {
        return Err(MediaError::new("media_backend_type", "select"));
    }
    if digest(&SHA256, &data).as_ref() != hash {
        return Err(MediaError::new("media_backend_digest", "select"));
    }
    // Qualified aarch64 static PIE only. No interpreter or dynamic dependencies.
    if data.get(..6) != Some(b"\x7fELF\x02\x01") || data[18..20] != 183_u16.to_le_bytes() {
        return Err(MediaError::new("media_backend_target", "select"));
    }
    let offset = u64::from_le_bytes(data[32..40].try_into().unwrap());
    let size = u16::from_le_bytes(data[54..56].try_into().unwrap());
    let count = u16::from_le_bytes(data[56..58].try_into().unwrap());
    if size != 56 || count == 0 || count > 128 {
        return Err(MediaError::new("media_backend_elf", "select"));
    }
    for index in 0..u64::from(count) {
        let start = offset
            .checked_add(index * 56)
            .and_then(|v| usize::try_from(v).ok())
            .ok_or_else(|| MediaError::new("media_backend_elf", "select"))?;
        let header = data
            .get(start..start.saturating_add(56))
            .ok_or_else(|| MediaError::new("media_backend_elf", "select"))?;
        let kind = u32::from_le_bytes(header[..4].try_into().unwrap());
        if kind == 2 {
            let offset = usize::try_from(u64::from_le_bytes(header[8..16].try_into().unwrap()))
                .map_err(|_| MediaError::new("media_backend_elf", "select"))?;
            let length = usize::try_from(u64::from_le_bytes(header[32..40].try_into().unwrap()))
                .map_err(|_| MediaError::new("media_backend_elf", "select"))?;
            let table = data
                .get(
                    offset
                        ..offset
                            .checked_add(length)
                            .ok_or_else(|| MediaError::new("media_backend_elf", "select"))?,
                )
                .ok_or_else(|| MediaError::new("media_backend_elf", "select"))?;
            if !length.is_multiple_of(16)
                || !table.as_chunks::<16>().0.iter().any(|e| e[..8] == [0; 8])
                || table
                    .as_chunks::<16>()
                    .0
                    .iter()
                    .any(|e| e[..8] == 1_u64.to_le_bytes())
            {
                return Err(MediaError::new("media_backend_dynamic", "select"));
            }
        }
        if kind == 3 {
            return Err(MediaError::new("media_backend_dynamic", "select"));
        }
    }
    Ok(file)
}
fn nonblocking(fd: impl AsFd) -> Result<(), MediaError> {
    let flags = fcntl(fd.as_fd(), FcntlArg::F_GETFL).map_err(|e| MediaError {
        errno: Some(e as i32),
        ..MediaError::new("media_channel_flags", "channel")
    })?;
    fcntl(
        fd.as_fd(),
        FcntlArg::F_SETFL(OFlag::from_bits_retain(flags) | OFlag::O_NONBLOCK),
    )
    .map_err(|_| MediaError::new("media_channel_flags", "channel"))?;
    Ok(())
}
struct OwnedChild {
    child: std::process::Child,
    cleaned: bool,
    terminal: Option<std::process::ExitStatus>,
}
impl OwnedChild {
    fn cleanup(&mut self) -> Result<(), MediaError> {
        // Only the trusted helper may run before isolation; afterward the
        // kernel permits threads only. Killing the direct process kills every
        // thread. std Child caches terminal ownership and never signals a reaped
        // numeric PID, so no process-group signal can hit a recycled PID.
        self.child
            .kill()
            .map_err(|e| MediaError::io("media_cleanup_signal", "cleanup", e))?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self
                .child
                .try_wait()
                .map_err(|e| MediaError::io("media_cleanup_wait", "cleanup", e))?
            {
                self.terminal = Some(status);
                self.cleaned = true;
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(MediaError::new("media_cleanup_timeout", "cleanup"));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if !self.cleaned {
            let _ = self.cleanup();
        }
    }
}
pub(super) fn decode(
    runtime: &MediaRuntime,
    input: &[u8],
    preview: Preview,
    deadline: Instant,
    current: &dyn Fn() -> Result<(), &'static str>,
) -> Result<Zeroizing<Vec<u8>>, MediaError> {
    if std::env::consts::ARCH != "aarch64" {
        return Err(MediaError::new("media_platform_unqualified", "platform"));
    }
    let _backend = selected(&runtime.backend, &runtime.backend_sha256)?;
    if !runtime.worker.is_absolute() {
        return Err(MediaError::new("media_worker_path", "select"));
    }
    current().map_err(|e| MediaError::new(e, "spawn"))?;
    let (mut channel, peer) =
        UnixStream::pair().map_err(|e| MediaError::io("media_channel_create", "spawn", e))?;
    let peer_output = peer
        .try_clone()
        .map_err(|e| MediaError::io("media_channel_clone", "spawn", e))?;
    channel
        .set_nonblocking(true)
        .map_err(|e| MediaError::io("media_channel_flags", "spawn", e))?;
    let child = Command::new(&runtime.worker)
        .args([
            runtime.backend.as_os_str(),
            std::ffi::OsStr::new(&hex(&runtime.backend_sha256)),
            std::ffi::OsStr::new(preview.argument()),
        ])
        .current_dir("/")
        .env_clear()
        .process_group(0)
        .stdin(Stdio::from(std::os::fd::OwnedFd::from(peer)))
        .stdout(Stdio::from(std::os::fd::OwnedFd::from(peer_output)))
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| MediaError::io("media_worker_spawn", "spawn", e))?;
    let mut owner = OwnedChild {
        child,
        cleaned: false,
        terminal: None,
    };
    let mut stderr = owner
        .child
        .stderr
        .take()
        .expect("requested diagnostic pipe");

    // Reserve each complete bound before receiving confidential bytes.
    // Zeroizing alone cannot erase allocations released by Vec growth.
    let mut diagnostic = Zeroizing::new(Vec::with_capacity(8192));
    let result = (|| {
        nonblocking(&stderr)?;
        let mut output = Zeroizing::new(Vec::with_capacity(MAX_OUTPUT));
        let mut sent = 0;
        let mut half_closed = false;
        let mut eof = false;
        let mut diagnostic_eof = false;
        loop {
            current().map_err(|e| MediaError::new(e, "decode"))?;
            if sent == input.len() && !half_closed {
                channel
                    .shutdown(std::net::Shutdown::Write)
                    .map_err(|e| MediaError::io("media_input_close", "decode", e))?;
                half_closed = true;
            }
            let mut flags = PollFlags::empty();
            if !eof {
                flags |= PollFlags::POLLIN;
            }
            if sent < input.len() {
                flags |= PollFlags::POLLOUT;
            }
            let mut fds = Vec::with_capacity(2);
            if !eof || sent < input.len() {
                fds.push(PollFd::new(channel.as_fd(), flags));
            }
            if !diagnostic_eof {
                fds.push(PollFd::new(stderr.as_fd(), PollFlags::POLLIN));
            }
            let remaining = deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(10));
            let timeout = PollTimeout::try_from(remaining.as_millis().saturating_add(1))
                .map_err(|_| MediaError::new("media_deadline_invalid", "decode"))?;
            match poll(&mut fds, timeout) {
                Ok(_) => {}
                Err(nix::errno::Errno::EINTR) => continue,
                Err(_) => return Err(MediaError::new("media_channel_poll", "decode")),
            }
            if sent < input.len() {
                match channel.write(&input[sent..]) {
                    Ok(0) => return Err(MediaError::new("media_input_closed", "decode")),
                    Ok(n) => sent += n,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(e) => return Err(MediaError::io("media_input_write", "decode", e)),
                }
            }
            let mut buffer = Zeroizing::new([0; 4096]);
            if !eof {
                match channel.read(&mut *buffer) {
                    Ok(0) => eof = true,
                    Ok(n) => {
                        if output.len() + n > MAX_OUTPUT {
                            return Err(MediaError::new("media_output_limit", "decode"));
                        }
                        output.extend_from_slice(&buffer[..n]);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(e) => return Err(MediaError::io("media_output_read", "decode", e)),
                }
            }
            if !diagnostic_eof {
                match stderr.read(&mut *buffer) {
                    Ok(0) => diagnostic_eof = true,
                    Ok(n) => {
                        if diagnostic.len() + n > 8192 {
                            return Err(MediaError::new("media_diagnostic_limit", "decode"));
                        }
                        diagnostic.extend_from_slice(&buffer[..n]);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(e) => return Err(MediaError::io("media_diagnostic_read", "decode", e)),
                }
            }
            if let Some(status) = owner
                .child
                .try_wait()
                .map_err(|e| MediaError::io("media_worker_wait", "decode", e))?
            {
                if !status.success() {
                    return Err(MediaError {
                        exit_status: Some(status.into_raw()),
                        ..MediaError::new("media_backend_failed", "decode")
                    });
                }
                if eof && diagnostic_eof {
                    if output.is_empty()
                        || (matches!(preview, Preview::RgbaFrame) && output.len() != 64 * 64 * 4)
                        || (matches!(preview, Preview::MonoPcm)
                            && (!output.len().is_multiple_of(2) || output.len() > 24_000))
                    {
                        return Err(MediaError::new("media_output_invalid", "decode"));
                    }
                    return Ok(output);
                }
            }
        }
    })();
    let cleanup = owner.cleanup();
    match (result, cleanup) {
        (result, Err(mut e)) => {
            e.prior = result.err().map(Box::new);
            Err(e)
        }
        (Err(mut e), Ok(())) => {
            if e.exit_status.is_none() {
                e.exit_status = owner.terminal.map(ExitStatusExt::into_raw);
            }
            e.helper_code = [
                "media_worker_arguments",
                "media_backend_path",
                "media_backend_unavailable",
                "media_backend_metadata",
                "media_backend_type",
                "media_backend_read",
                "media_backend_digest",
                "media_backend_target",
                "media_backend_elf",
                "media_backend_dynamic",
                "media_backend_hash",
                "media_inherited_descriptors",
                "media_worker_profile",
                "media_channel_metadata",
                "media_channel_type",
                "media_parent_binding",
                "media_filter_unavailable",
                "media_limits_unavailable",
                "media_root_forbidden",
                "media_filter_install",
                "media_backend_exec",
            ]
            .into_iter()
            .find(|code| diagnostic.starts_with(format!("{code} stage=").as_bytes()));
            e.diagnostic_sha256 = Some(hex(digest(&SHA256, &diagnostic).as_ref()));
            Err(e)
        }
        (Ok(bytes), Ok(())) => Ok(bytes),
    }
}
pub(super) fn worker(arguments: Vec<OsString>) -> Result<(), MediaError> {
    if std::env::consts::ARCH != "aarch64" {
        return Err(MediaError::new("media_platform_unqualified", "platform"));
    }
    let [backend, hash, preview] = arguments.as_slice() else {
        return Err(MediaError::new("media_worker_arguments", "validate"));
    };
    let hash = hash
        .to_str()
        .and_then(ekdys_core::encoding::parse_hex::<32>)
        .ok_or_else(|| MediaError::new("media_backend_hash", "validate"))?;
    let file = selected(std::path::Path::new(backend), &hash)?;
    // With exactly the intended stdio, the first application descriptor is 3.
    if file.as_raw_fd() != 3 {
        return Err(MediaError::new("media_inherited_descriptors", "isolate"));
    }
    let common = [
        "ekdys-media-backend",
        "-hide_banner",
        "-nostdin",
        "-v",
        "error",
        "-xerror",
        "-threads",
        "1",
        "-err_detect",
        "explode",
        "-protocol_whitelist",
        "pipe",
        "-i",
        "pipe:0",
        "-threads",
        "1",
        "-filter_threads",
        "1",
    ];
    let extra: &[&str] = match preview.to_str() {
        Some("rgba") => &[
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-vf",
            "scale=64:64",
            "-pix_fmt",
            "rgba",
            "-f",
            "rawvideo",
            "pipe:1",
        ],
        Some("pcm") => &[
            "-map",
            "0:a:0",
            "-t",
            "0.25",
            "-ac",
            "1",
            "-ar",
            "48000",
            "-c:a",
            "pcm_s16le",
            "-f",
            "s16le",
            "pipe:1",
        ],
        _ => return Err(MediaError::new("media_worker_profile", "validate")),
    };
    let args: Vec<_> = common
        .iter()
        .chain(extra)
        .map(|v| std::ffi::CString::new(*v).expect("fixed argument"))
        .collect();
    super::sandbox::apply()?;
    nix::unistd::execveat(
        &file,
        c"",
        &args,
        &[] as &[std::ffi::CString],
        nix::fcntl::AtFlags::AT_EMPTY_PATH,
    )
    .map_err(|e| MediaError {
        errno: Some(e as i32),
        ..MediaError::new("media_backend_exec", "exec")
    })?;
    unreachable!("exec replaces the worker")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::PermissionsExt,
        sync::atomic::{AtomicU64, Ordering},
    };
    struct Directory(PathBuf);
    impl Directory {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "ekdys-media-select-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            Self(path)
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }
    #[test]
    fn backend_fifo_and_truncated_elf_fail_before_execution() {
        let directory = Directory::new();
        let path = directory.0.join("backend");
        nix::unistd::mkfifo(
            &path,
            nix::sys::stat::Mode::S_IRUSR | nix::sys::stat::Mode::S_IWUSR,
        )
        .unwrap();
        assert_eq!(
            selected(&path, &[1; 32]).err().unwrap().code,
            "media_backend_type"
        );
        std::fs::remove_file(&path).unwrap();
        for bytes in [b"\x7fELF\x02\x01".as_slice(), &[0; 64]] {
            std::fs::write(&path, bytes).unwrap();
            let hash: [u8; 32] = digest(&SHA256, bytes).as_ref().try_into().unwrap();
            let error = selected(&path, &hash).err().unwrap();
            assert!(matches!(
                error.code,
                "media_backend_type" | "media_backend_target"
            ));
        }
    }
}
