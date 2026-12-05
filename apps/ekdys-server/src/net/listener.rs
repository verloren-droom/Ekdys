//! Readiness belongs to the listener owner; accepted sockets keep their own deadlines.

#[cfg(unix)]
pub(super) fn wait(listener: &std::net::TcpListener) -> std::io::Result<()> {
    wait_for(listener, super::tls::POLL)
}

#[cfg(unix)]
fn wait_for(listener: &std::net::TcpListener, maximum: std::time::Duration) -> std::io::Result<()> {
    use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
    use std::{io, os::fd::AsFd};
    let mut descriptors = [PollFd::new(listener.as_fd(), PollFlags::POLLIN)];
    let timeout = PollTimeout::try_from(maximum).map_err(io::Error::other)?;
    poll(&mut descriptors, timeout).map_err(|error| io::Error::from_raw_os_error(error as i32))?;
    if descriptors[0]
        .revents()
        .unwrap_or(PollFlags::empty())
        .intersects(PollFlags::POLLERR | PollFlags::POLLHUP | PollFlags::POLLNVAL)
    {
        return Err(io::Error::other("listener wait failed"));
    }
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn wait(_listener: &std::net::TcpListener) -> std::io::Result<()> {
    std::thread::sleep(std::time::Duration::from_millis(5));
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{net::TcpStream, time::Duration};

    #[test]
    fn ready_listener_does_not_wait_for_the_review_period_or_consume_the_connection() {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let started = std::time::Instant::now();
        // A long independent observation budget distinguishes readiness from a
        // sleep without asserting a 25ms scheduler guarantee on the test host.
        wait_for(&listener, Duration::from_secs(2)).unwrap();
        assert!(started.elapsed() < Duration::from_secs(1));
        let (accepted, _) = listener.accept().unwrap();
        assert_eq!(accepted.peer_addr().unwrap(), peer.local_addr().unwrap());
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
