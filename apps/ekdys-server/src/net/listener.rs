//! Readiness belongs to the listener owner; accepted sockets keep their own deadlines.

use std::{
    io,
    net::{SocketAddr, TcpListener, TcpStream},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

pub(super) struct Listener {
    #[cfg(windows)]
    socket: mio::net::TcpListener,
    #[cfg(not(windows))]
    socket: TcpListener,
    #[cfg(windows)]
    poll: mio::Poll,
    #[cfg(windows)]
    events: mio::Events,
}

impl Listener {
    pub(super) fn bind(address: SocketAddr, shutdown: &AtomicBool) -> Result<Self, &'static str> {
        let check = || {
            if shutdown.load(Ordering::Acquire) {
                Err("listener_bind_failed")
            } else {
                Ok(())
            }
        };
        #[cfg(unix)]
        let socket =
            ekdys_executor::with_descriptor_setup(None, check, "listener_bind_failed", || {
                TcpListener::bind(address).map_err(|_| "listener_bind_failed")
            })?;
        #[cfg(not(unix))]
        let socket = {
            check()?;
            TcpListener::bind(address).map_err(|_| "listener_bind_failed")?
        };
        Self::new(socket).map_err(|_| "listener_configuration_failed")
    }

    pub(super) fn new(socket: TcpListener) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        #[cfg(windows)]
        {
            let mut socket = mio::net::TcpListener::from_std(socket);
            let poll = mio::Poll::new()?;
            poll.registry()
                .register(&mut socket, mio::Token(0), mio::Interest::READABLE)?;
            Ok(Self {
                socket,
                poll,
                events: mio::Events::with_capacity(1),
            })
        }
        #[cfg(not(windows))]
        {
            Ok(Self { socket })
        }
    }

    pub(super) fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    pub(super) fn accept(&self, shutdown: &AtomicBool) -> io::Result<(TcpStream, SocketAddr)> {
        let check = || -> io::Result<()> {
            if shutdown.load(Ordering::Acquire) {
                Err(io::ErrorKind::Interrupted.into())
            } else {
                Ok(())
            }
        };
        #[cfg(unix)]
        {
            ekdys_executor::with_descriptor_setup(None, check, io::ErrorKind::Other.into(), || {
                self.accept_socket()
            })
        }
        #[cfg(not(unix))]
        {
            check()?;
            self.accept_socket()
        }
    }

    fn accept_socket(&self) -> io::Result<(TcpStream, SocketAddr)> {
        #[cfg(windows)]
        {
            self.socket
                .accept()
                .map(|(socket, address)| (socket.into(), address))
        }
        #[cfg(not(windows))]
        {
            self.socket.accept()
        }
    }

    pub(super) fn wait(&mut self) -> io::Result<()> {
        self.wait_for(super::tls::POLL)
    }

    #[cfg(unix)]
    fn wait_for(&mut self, maximum: Duration) -> io::Result<()> {
        wait_for(&self.socket, maximum)
    }

    #[cfg(windows)]
    fn wait_for(&mut self, maximum: Duration) -> io::Result<()> {
        self.poll.poll(&mut self.events, Some(maximum))?;
        if self
            .events
            .iter()
            .any(|event| event.is_error() || event.is_read_closed())
        {
            return Err(io::Error::other("listener wait failed"));
        }
        Ok(())
    }
}

#[cfg(unix)]
fn wait_for(listener: &TcpListener, maximum: Duration) -> io::Result<()> {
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

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;
    use std::{net::TcpStream, time::Duration};

    #[test]
    fn ready_listener_does_not_wait_for_the_review_period_or_consume_the_connection() {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut listener = Listener::new(listener).unwrap();
        let shutdown = AtomicBool::new(false);
        let started = std::time::Instant::now();
        // A long independent observation budget distinguishes readiness from a
        // sleep without asserting a 25ms scheduler guarantee on the test host.
        listener.wait_for(Duration::from_secs(2)).unwrap();
        assert!(started.elapsed() < Duration::from_secs(1));
        let (accepted, _) = listener.accept(&shutdown).unwrap();
        assert_eq!(accepted.peer_addr().unwrap(), peer.local_addr().unwrap());
        assert_eq!(
            listener.accept(&shutdown).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        let second = TcpStream::connect(accepted.local_addr().unwrap()).unwrap();
        let started = std::time::Instant::now();
        listener.wait_for(Duration::from_secs(2)).unwrap();
        assert!(started.elapsed() < Duration::from_secs(1));
        let (accepted, _) = listener.accept(&shutdown).unwrap();
        assert_eq!(accepted.peer_addr().unwrap(), second.local_addr().unwrap());
    }

    #[test]
    fn shutdown_refuses_bind_and_preserves_pending_connections_before_accept() {
        let address = (std::net::Ipv4Addr::LOCALHOST, 0).into();
        let shutdown = AtomicBool::new(true);
        assert!(matches!(
            Listener::bind(address, &shutdown),
            Err("listener_bind_failed")
        ));
        shutdown.store(false, Ordering::Release);
        let mut listener = Listener::bind(address, &shutdown).unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        listener.wait_for(Duration::from_secs(2)).unwrap();
        shutdown.store(true, Ordering::Release);
        assert_eq!(
            listener.accept(&shutdown).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        shutdown.store(false, Ordering::Release);
        let (accepted, _) = listener.accept(&shutdown).unwrap();
        assert_eq!(accepted.peer_addr().unwrap(), peer.local_addr().unwrap());
    }
}
