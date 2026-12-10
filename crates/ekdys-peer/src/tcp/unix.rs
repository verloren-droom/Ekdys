use ekdys_executor::with_descriptor_setup;
use nix::{
    errno::Errno,
    fcntl::{FcntlArg, FdFlag, OFlag, fcntl},
    poll::{PollFd, PollFlags, PollTimeout, poll},
    sys::socket::{AddressFamily, SockFlag, SockType, SockaddrIn, socket},
};
pub(crate) use std::net::TcpListener as Listener;
pub(crate) use std::net::TcpStream as IoStream;
pub use std::net::TcpStream as Stream;
use std::{
    io,
    net::{Shutdown, SocketAddrV4, TcpStream},
    os::fd::{AsFd, AsRawFd},
    time::Instant,
};

pub(crate) fn prepare_pending(socket: &IoStream) -> io::Result<()> {
    socket.set_nonblocking(true)?;
    socket.set_nodelay(true)
}

pub(crate) fn bind(address: SocketAddrV4) -> io::Result<Listener> {
    let socket = Listener::bind(address)?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}

pub(crate) fn from_socket(socket: IoStream) -> io::Result<Stream> {
    Ok(socket)
}

pub(crate) use from_socket as from_pending;

// std's Darwin TCP constructors set SO_NOSIGPIPE; converting an OwnedFd does
// not. Reuse nix's existing typed option macro, including its bool ABI, rather
// than changing a process-wide signal handler or adding first-party FFI.
#[cfg(target_vendor = "apple")]
mod apple {
    use nix::{getsockopt_impl, libc, setsockopt_impl, sockopt_impl};
    sockopt_impl!(NoSigPipe, Both, libc::SOL_SOCKET, libc::SO_NOSIGPIPE, bool);
}

pub fn connect(
    address: SocketAddrV4,
    deadline: Instant,
    check: &dyn Fn() -> Result<(), &'static str>,
    failed: &'static str,
) -> Result<TcpStream, &'static str> {
    let stream = with_descriptor_setup(Some(deadline), check, failed, || {
        // Darwin cannot atomically create a socket with SOCK_CLOEXEC. The
        // existing launch gate excludes inheriting launches until verification.
        let fd = socket(
            AddressFamily::Inet,
            SockType::Stream,
            SockFlag::empty(),
            None,
        )
        .map_err(|_| failed)?;
        fcntl(&fd, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC)).map_err(|_| failed)?;
        let stream = TcpStream::from(fd);
        stream.set_nonblocking(true).map_err(|_| failed)?;
        let flags = fcntl(&stream, FcntlArg::F_GETFD).map_err(|_| failed)?;
        let status = fcntl(&stream, FcntlArg::F_GETFL).map_err(|_| failed)?;
        if !FdFlag::from_bits_truncate(flags).contains(FdFlag::FD_CLOEXEC)
            || !OFlag::from_bits_truncate(status).contains(OFlag::O_NONBLOCK)
        {
            return Err(failed);
        }
        #[cfg(target_vendor = "apple")]
        {
            use nix::sys::socket::{getsockopt, setsockopt};
            setsockopt(&stream, apple::NoSigPipe, &true).map_err(|_| failed)?;
            if !getsockopt(&stream, apple::NoSigPipe).map_err(|_| failed)? {
                return Err(failed);
            }
        }
        Ok(stream)
    })
    .map_err(|_| check().err().unwrap_or(failed))?;
    let result = (|| {
        check()?;
        match nix::sys::socket::connect(stream.as_raw_fd(), &SockaddrIn::from(address)) {
            Ok(()) => {}
            Err(Errno::EINPROGRESS | Errno::EINTR | Errno::EALREADY) => {
                wait_connected(&stream, deadline, check, failed)?;
            }
            Err(_) => return Err(failed),
        }
        if stream.take_error().map_err(|_| failed)?.is_some()
            || stream.peer_addr().map_err(|_| failed)? != address.into()
        {
            return Err(failed);
        }
        stream.set_nonblocking(false).map_err(|_| failed)
    })();
    // Original domain-specific precedence also applies to refusal/setup errors
    // and to cancellation arriving concurrently with successful readiness.
    let result = match check() {
        Err(error) => Err(error),
        Ok(()) => result,
    };
    match result {
        Ok(()) => Ok(stream),
        Err(error) => {
            let stopped = stream.shutdown(Shutdown::Both);
            drop(stream);
            match stopped {
                Ok(()) => Err(error),
                Err(e) if e.kind() == io::ErrorKind::NotConnected => Err(error),
                Err(_) => Err(failed),
            }
        }
    }
}

fn wait_connected(
    stream: &TcpStream,
    deadline: Instant,
    check: &dyn Fn() -> Result<(), &'static str>,
    failed: &'static str,
) -> Result<(), &'static str> {
    let mut descriptors = [PollFd::new(stream.as_fd(), PollFlags::POLLOUT)];
    loop {
        check()?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(failed);
        }
        let window = remaining.min(super::CANCEL_REVIEW_INTERVAL);
        let timeout = PollTimeout::try_from(window.as_millis().max(1)).map_err(|_| failed)?;
        let ready = poll(&mut descriptors, timeout);
        check()?;
        match ready {
            Ok(0) | Err(Errno::EINTR) => continue,
            Ok(_) => return Ok(()), // Caller checks SO_ERROR and peer state.
            Err(_) => return Err(failed),
        }
    }
}
