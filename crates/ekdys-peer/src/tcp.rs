//! One caller-owned IPv4 connection; shared by peer exchange, package HTTPS and SMTP.
use ekdys_executor::with_descriptor_setup;
use nix::{
    errno::Errno,
    fcntl::{FcntlArg, FdFlag, OFlag, fcntl},
    poll::{PollFd, PollFlags, PollTimeout, poll},
    sys::socket::{AddressFamily, SockFlag, SockType, SockaddrIn, socket},
};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpStream},
    os::fd::{AsFd, AsRawFd},
    time::{Duration, Instant},
};

// std's Darwin TCP constructors set SO_NOSIGPIPE; converting an OwnedFd does
// not. Reuse nix's existing typed option macro, including its bool ABI, rather
// than changing a process-wide signal handler or adding first-party FFI.
#[cfg(target_vendor = "apple")]
mod apple {
    use nix::{getsockopt_impl, libc, setsockopt_impl, sockopt_impl};
    sockopt_impl!(NoSigPipe, Both, libc::SOL_SOCKET, libc::SO_NOSIGPIPE, bool);
}

/// Destination policy for package downloads and SMTP submission. LAN transports have separate rules.
pub fn is_public_ipv4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !address.is_private()
        && !address.is_loopback()
        && !address.is_link_local()
        && !address.is_broadcast()
        && !address.is_documentation()
        && a != 0
        && a < 224
        && !(a == 100 && (64..=127).contains(&b))
        && !(a == 192 && b == 0 && c == 0)
        // RFC 7526 retired the public 6to4 relay anycast prefix.
        && !(a == 192 && b == 88 && c == 99)
        && !(a == 198 && (b == 18 || b == 19))
}

/// Select the concrete address once so the socket uses the validated DNS result.
pub fn first_public_ipv4(endpoints: impl IntoIterator<Item = SocketAddr>) -> Option<Ipv4Addr> {
    endpoints
        .into_iter()
        .find_map(|endpoint| match endpoint.ip() {
            IpAddr::V4(address) if is_public_ipv4(address) => Some(address),
            _ => None,
        })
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
        let window = remaining.min(Duration::from_millis(25));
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

#[cfg(test)]
mod tests {
    use super::{first_public_ipv4, is_public_ipv4};

    #[test]
    fn dns_selection_skips_disallowed_addresses_and_returns_the_validated_ip() {
        let private = "10.1.2.3:443".parse().unwrap();
        let link_local = "169.254.1.2:443".parse().unwrap();
        let public: std::net::SocketAddr = "1.1.1.1:443".parse().unwrap();
        assert_eq!(first_public_ipv4([private, link_local]), None);
        assert_eq!(
            first_public_ipv4([private, public, link_local]).map(std::net::IpAddr::V4),
            Some(public.ip())
        );
    }

    #[test]
    fn public_destinations_exclude_special_ranges_at_their_boundaries() {
        for address in [
            "0.0.0.0",
            "10.0.0.1",
            "127.0.0.1",
            "169.254.1.1",
            "192.0.2.1",
            "100.64.0.0",
            "100.127.255.255",
            "192.0.0.255",
            "192.88.99.0",
            "192.88.99.255",
            "198.18.0.0",
            "198.19.255.255",
            "224.0.0.0",
            "255.255.255.255",
        ] {
            assert!(!is_public_ipv4(address.parse().unwrap()), "{address}");
        }
        for address in [
            "100.63.255.255",
            "100.128.0.0",
            "192.0.1.0",
            "192.88.98.255",
            "192.88.100.0",
            "198.17.255.255",
            "198.20.0.0",
            "223.255.255.255",
        ] {
            assert!(is_public_ipv4(address.parse().unwrap()), "{address}");
        }
    }
}
