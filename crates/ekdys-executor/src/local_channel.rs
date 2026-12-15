//! One verified anonymous local channel and one caller-owned absolute deadline.
use nix::{
    errno::Errno,
    fcntl::{FcntlArg, OFlag, fcntl},
    poll::{PollFd, PollFlags, PollTimeout, poll},
    sys::socket::{SockType, UnixAddr, getpeername, getsockname, getsockopt, sockopt},
    unistd::{geteuid, read, write},
};
use std::{
    io::{self, Read, Write},
    os::fd::{AsRawFd, BorrowedFd},
    time::{Duration, Instant},
};

fn anonymous(address: UnixAddr) -> bool {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        address.is_unnamed()
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        // Darwin reports a padded zero sun_path for socketpair, rather than
        // a zero path length. A filesystem pathname cannot consist of NULs.
        address.path().is_none_or(|path| {
            path.as_os_str()
                .as_encoded_bytes()
                .iter()
                .all(|byte| *byte == 0)
        })
    }
}

/// Borrowed verified socketpair; the caller retains FD and deadline ownership.
/// This transports local bytes, and does not grant account or plugin authority.
pub struct LocalChannel<'a> {
    fd: BorrowedFd<'a>,
    output: BorrowedFd<'a>,
    pub deadline: Instant,
    pub started: Instant,
}
impl<'a> LocalChannel<'a> {
    /// Start the fixed 15-second command budget before consuming any input.
    pub fn new(fd: BorrowedFd<'a>) -> Result<Self, &'static str> {
        Self::with_output(fd, fd)
    }
    /// Trusted runtime adapters may inherit separate anonymous input/output
    /// sockets. Both are verified before consuming secrets; no pipe fallback.
    pub fn with_output(fd: BorrowedFd<'a>, output: BorrowedFd<'a>) -> Result<Self, &'static str> {
        let started = Instant::now();
        verify(fd)?;
        if output.as_raw_fd() != fd.as_raw_fd() {
            verify(output)?;
            nonblocking(output)?;
        }
        nonblocking(fd)?;
        Ok(Self {
            fd,
            output,
            deadline: started + Duration::from_secs(15),
            started,
        })
    }
    /// Only use after the command consumed its complete approved input. EOF or
    /// any extra byte revokes the caller's operation; no byte is consumed here.
    pub fn peer_is_idle(&self) -> bool {
        self.idle_observer()()
    }
    /// Write a best-effort progress sample without waiting for a slow reader.
    pub fn progress_writer(
        &self,
        deadline: Instant,
    ) -> impl Fn(&[u8]) -> io::Result<usize> + use<'a> {
        let output = self.output;
        move |bytes| {
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            nix::sys::socket::send(
                output.as_raw_fd(),
                bytes,
                nix::sys::socket::MsgFlags::MSG_DONTWAIT,
            )
            .map_err(Into::into)
        }
    }
    /// Borrow the verified FD without borrowing this channel's mutable I/O
    /// wrapper. No duplicate FD, flag mutation or ownership transfer is made.
    /// Invoke only after complete input; extra input/EOF is not an approval.
    pub fn idle_observer(&self) -> impl Fn() -> bool + use<'a> {
        let fd = self.fd;
        move || {
            let mut byte = zeroize::Zeroizing::new([0; 1]);
            matches!(
                nix::sys::socket::recv(
                    fd.as_raw_fd(),
                    &mut *byte,
                    nix::sys::socket::MsgFlags::MSG_PEEK | nix::sys::socket::MsgFlags::MSG_DONTWAIT,
                ),
                Err(Errno::EAGAIN)
            )
        }
    }
    fn wait(&self, descriptor: BorrowedFd<'_>, event: PollFlags) -> io::Result<()> {
        loop {
            let remaining = self
                .deadline
                .checked_duration_since(Instant::now())
                .filter(|remaining| !remaining.is_zero())
                .ok_or(io::ErrorKind::TimedOut)?;
            // Round upward so a sub-millisecond remainder cannot become a busy wait.
            let timeout = PollTimeout::try_from(remaining.as_millis().saturating_add(1))
                .map_err(|_| io::ErrorKind::InvalidInput)?;
            let mut fd = [PollFd::new(descriptor, event)];
            match poll(&mut fd, timeout) {
                Ok(0) | Err(Errno::EINTR) => continue,
                Ok(_)
                    if fd[0]
                        .revents()
                        .is_some_and(|flags| flags.contains(PollFlags::POLLNVAL)) =>
                {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                Ok(_) => return Ok(()),
                Err(error) => return Err(error.into()),
            }
        }
    }
}

fn verify(fd: BorrowedFd<'_>) -> Result<(), &'static str> {
    if getsockopt(&fd, sockopt::SockType).ok() != Some(SockType::Stream)
        || !getsockname::<UnixAddr>(fd.as_raw_fd()).is_ok_and(anonymous)
        || !getpeername::<UnixAddr>(fd.as_raw_fd()).is_ok_and(anonymous)
        || !same_user(fd)?
    {
        return Err("local_channel_required");
    }
    Ok(())
}
fn nonblocking(fd: BorrowedFd<'_>) -> Result<(), &'static str> {
    let flags =
        OFlag::from_bits_retain(fcntl(fd, FcntlArg::F_GETFL).map_err(|_| "local_channel_io")?);
    fcntl(fd, FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK)).map_err(|_| "local_channel_io")?;
    Ok(())
}
/// Bounded public output to a caller-owned descriptor. This does not authenticate
/// its recipient and must not be used as a secret-delivery channel.
/// The original flags are restored on success, failure and unwinding.
pub fn write_public(fd: BorrowedFd<'_>, bytes: &[u8], deadline: Instant) -> io::Result<()> {
    struct Flags<'a>(BorrowedFd<'a>, OFlag, bool);
    impl Drop for Flags<'_> {
        fn drop(&mut self) {
            if self.2 {
                let _ = fcntl(self.0, FcntlArg::F_SETFL(self.1));
            }
        }
    }
    let mut flags = Flags(
        fd,
        OFlag::from_bits_retain(fcntl(fd, FcntlArg::F_GETFL)?),
        true,
    );
    fcntl(fd, FcntlArg::F_SETFL(flags.1 | OFlag::O_NONBLOCK))?;
    // Reuse the original absolute-deadline writer; do not expose this unchecked
    // wrapper as a verified LocalChannel or allow it to read secret input.
    let mut writer = LocalChannel {
        fd,
        output: fd,
        deadline,
        started: Instant::now(),
    };
    let result = writer.write_all(bytes).and_then(|()| writer.flush());
    let restored = fcntl(fd, FcntlArg::F_SETFL(flags.1))
        .map(|_| ())
        .map_err(io::Error::from);
    flags.2 = restored.is_err();
    result.and(restored)
}

impl Read for LocalChannel<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            self.wait(self.fd, PollFlags::POLLIN)?;
            match read(self.fd, out) {
                Err(Errno::EAGAIN | Errno::EINTR) => continue,
                result => return result.map_err(Into::into),
            }
        }
    }
}
impl Write for LocalChannel<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        loop {
            self.wait(self.output, PollFlags::POLLOUT)?;
            match write(self.output, bytes) {
                Err(Errno::EAGAIN | Errno::EINTR) => continue,
                result => return result.map_err(Into::into),
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        if Instant::now() < self.deadline {
            Ok(())
        } else {
            Err(io::ErrorKind::TimedOut.into())
        }
    }
}

#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "dragonfly",
    target_os = "netbsd",
    target_os = "openbsd"
))]
fn same_user(fd: BorrowedFd<'_>) -> Result<bool, &'static str> {
    nix::unistd::getpeereid(fd)
        .map(|(uid, _)| uid == geteuid())
        .map_err(|_| "local_channel_required")
}
#[cfg(any(target_os = "linux", target_os = "android"))]
fn same_user(fd: BorrowedFd<'_>) -> Result<bool, &'static str> {
    getsockopt(&fd, sockopt::PeerCredentials)
        .map(|peer| peer.uid() == geteuid().as_raw())
        .map_err(|_| "local_channel_required")
}
#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "dragonfly",
    target_os = "netbsd",
    target_os = "openbsd"
)))]
fn same_user(_: BorrowedFd<'_>) -> Result<bool, &'static str> {
    Err("local_channel_unsupported")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsFd;
    use std::os::unix::net::{UnixListener, UnixStream};
    #[test]
    fn public_receipt_backpressure_times_out_and_restores_flags() {
        let (output, mut receiver) = UnixStream::pair().unwrap();
        let flags = fcntl(output.as_fd(), FcntlArg::F_GETFL).unwrap();
        let result = write_public(
            output.as_fd(),
            &vec![7; 1024 * 1024],
            Instant::now() + Duration::from_millis(20),
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        // Darwin may add internal status bits after the first socket write;
        // compare all public OFlag bits, including the restored blocking mode.
        assert_eq!(
            OFlag::from_bits_truncate(fcntl(output.as_fd(), FcntlArg::F_GETFL).unwrap()),
            OFlag::from_bits_truncate(flags)
        );
        receiver.set_nonblocking(true).unwrap();
        let mut buffer = [0; 4096];
        while receiver.read(&mut buffer).is_ok() {}
        write_public(
            output.as_fd(),
            b"fresh",
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(receiver.read(&mut buffer).unwrap(), 5);
        assert_eq!(&buffer[..5], b"fresh");
    }
    #[test]
    fn separate_runtime_sockets_validate_output_and_keep_input_cancellation() {
        let (input, mut controller) = UnixStream::pair().unwrap();
        let (output, mut receiver) = UnixStream::pair().unwrap();
        let file = std::fs::File::open("/dev/null").unwrap();
        assert_eq!(
            LocalChannel::with_output(input.as_fd(), file.as_fd()).err(),
            Some("local_channel_required")
        );
        let mut channel = LocalChannel::with_output(input.as_fd(), output.as_fd()).unwrap();
        assert!(channel.peer_is_idle());
        controller.write_all(b"request").unwrap();
        let mut request = [0; 7];
        channel.read_exact(&mut request).unwrap();
        assert_eq!(&request, b"request");
        channel.write_all(b"reply").unwrap();
        let mut reply = [0; 5];
        receiver.read_exact(&mut reply).unwrap();
        assert_eq!(&reply, b"reply");
        controller.write_all(b"cancel").unwrap();
        assert!(!channel.peer_is_idle());
        channel.deadline = Instant::now();
        assert_eq!(
            channel.write(b"late").unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
    }
    #[test]
    fn channel_refuses_named_and_non_socket_inputs_and_observes_absolute_deadline() {
        let (a, _b) = UnixStream::pair().unwrap();
        assert_eq!(getsockopt(&a, sockopt::SockType).unwrap(), SockType::Stream);
        let local = getsockname::<UnixAddr>(a.as_raw_fd()).unwrap();
        let peer = getpeername::<UnixAddr>(a.as_raw_fd()).unwrap();
        assert!(anonymous(local), "local anonymous address: {local:?}");
        assert!(anonymous(peer), "peer anonymous address: {peer:?}");
        assert!(same_user(a.as_fd()).unwrap());
        let mut channel = LocalChannel::new(a.as_fd()).unwrap();
        channel.deadline = Instant::now();
        assert_eq!(
            channel.read(&mut [0; 1]).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert_eq!(
            channel.write(b"x").unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert_eq!(
            LocalChannel::new(std::fs::File::open("/dev/null").unwrap().as_fd()).err(),
            Some("local_channel_required")
        );
        struct SocketPath(std::path::PathBuf);
        impl Drop for SocketPath {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let named = SocketPath(
            std::env::temp_dir().join(format!("ekdys-account-channel-{}.sock", std::process::id())),
        );
        let listener = UnixListener::bind(&named.0).unwrap();
        let client = UnixStream::connect(&named.0).unwrap();
        let (server, _) = listener.accept().unwrap();
        for fd in [client.as_fd(), server.as_fd()] {
            assert_eq!(LocalChannel::new(fd).err(), Some("local_channel_required"));
        }
    }
}
