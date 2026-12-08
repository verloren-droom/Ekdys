//! Owned TCP I/O with original deadline, local cancellation and bounded waits.
use super::{Control, tcp};
#[cfg(unix)]
use nix::{
    errno::Errno,
    poll::{PollFd, PollFlags, PollTimeout, poll},
};
use std::{
    io::{self, Read, Write},
    net::Shutdown,
};
#[cfg(unix)]
use std::{
    net::TcpListener,
    os::fd::{AsFd, BorrowedFd},
    time::{Duration, Instant},
};

#[cfg(unix)]
pub(super) fn wait_listener(
    listener: &TcpListener,
    control: &Control<'_>,
) -> Result<(), &'static str> {
    wait(listener.as_fd(), PollFlags::POLLIN, control).map_err(|error| {
        control.check().err().unwrap_or_else(|| match error.kind() {
            io::ErrorKind::TimedOut => "peer_deadline_exceeded",
            _ => "peer_listen_failed",
        })
    })
}

#[cfg(unix)]
fn wait(fd: BorrowedFd<'_>, event: PollFlags, control: &Control<'_>) -> io::Result<()> {
    control.check().map_err(io::Error::other)?;
    let idle = control
        .live
        .is_some_and(crate::account::live::Lifetime::waiting);
    let remaining = control.deadline().saturating_duration_since(Instant::now());
    let mut network = [PollFd::new(fd, event)];
    let mut supervisor = control.idle_wakeup.filter(|_| idle).map(|supervisor| {
        [
            PollFd::new(fd, event),
            PollFd::new(supervisor, PollFlags::POLLIN),
        ]
    });
    let (descriptors, remaining) = match &mut supervisor {
        Some(descriptors) => (descriptors.as_mut_slice(), remaining),
        None => (
            network.as_mut_slice(),
            remaining.min(Duration::from_millis(25)),
        ),
    };
    let timeout = PollTimeout::try_from(remaining.as_millis().max(1))
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    let result = poll(descriptors, timeout);
    control.check().map_err(io::Error::other)?;
    match result {
        Ok(_)
            if descriptors.iter().any(|descriptor| {
                descriptor
                    .revents()
                    .is_some_and(|events| events.contains(PollFlags::POLLNVAL))
            }) =>
        {
            Err(io::ErrorKind::BrokenPipe.into())
        }
        Ok(_) | Err(Errno::EINTR) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(all(test, unix))]
#[path = "socket_tests.rs"]
mod tests;

pub(super) struct Socket<'a, 'b> {
    socket: tcp::Stream,
    control: &'a Control<'b>,
}
impl<'a, 'b> Socket<'a, 'b> {
    pub(super) fn peer_ipv4(&self) -> Result<std::net::Ipv4Addr, &'static str> {
        match self.socket.peer_addr() {
            Ok(std::net::SocketAddr::V4(address)) => Ok(*address.ip()),
            _ => Err("peer_address_invalid"),
        }
    }
    pub(super) fn is_same_host(&self) -> bool {
        matches!(
            (self.socket.local_addr(), self.socket.peer_addr()),
            (Ok(local), Ok(remote)) if local.ip() == remote.ip()
        )
    }

    pub(super) fn new(socket: tcp::Stream, control: &'a Control<'b>) -> Result<Self, &'static str> {
        let configured = control.check().and_then(|()| {
            #[cfg(unix)]
            socket
                .set_nonblocking(true)
                .map_err(|_| "peer_transport_failed")?;
            socket
                .set_nodelay(true)
                .map_err(|_| "peer_transport_failed")?;
            control.check()
        });
        if let Err(error) = configured {
            return match socket.shutdown(Shutdown::Both) {
                Ok(()) => Err(error),
                Err(closed) if closed.kind() == io::ErrorKind::NotConnected => Err(error),
                Err(_) => Err("peer_cleanup_failed"),
            };
        }
        Ok(Self { socket, control })
    }
    pub(super) fn close(&self) -> Result<(), &'static str> {
        match self.socket.shutdown(Shutdown::Both) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotConnected => Ok(()),
            Err(_) => Err("peer_cleanup_failed"),
        }
    }
    fn transfer(
        &mut self,
        writing: bool,
        call: impl FnMut(&mut tcp::IoStream) -> io::Result<usize>,
    ) -> io::Result<usize> {
        let bytes = self.transfer_bytes(writing, call)?;
        if let Some(traffic) = self.control.traffic {
            traffic.transferred(writing, bytes);
        }
        Ok(bytes)
    }

    #[cfg(windows)]
    fn transfer_bytes(
        &mut self,
        writing: bool,
        call: impl FnMut(&mut tcp::IoStream) -> io::Result<usize>,
    ) -> io::Result<usize> {
        self.socket.transfer(
            writing,
            self.control.deadline(),
            &|| self.control.check(),
            call,
        )
    }

    #[cfg(unix)]
    fn transfer_bytes(
        &mut self,
        writing: bool,
        mut call: impl FnMut(&mut tcp::IoStream) -> io::Result<usize>,
    ) -> io::Result<usize> {
        loop {
            self.control.check().map_err(io::Error::other)?;
            match call(&mut self.socket) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => wait(
                    self.socket.as_fd(),
                    if writing {
                        PollFlags::POLLOUT
                    } else {
                        PollFlags::POLLIN
                    },
                    self.control,
                )?,
                result => return result,
            }
        }
    }
}
impl Read for Socket<'_, '_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        self.transfer(false, |s| s.read(out))
    }
}
impl Write for Socket<'_, '_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        self.transfer(true, |s| s.write(bytes))
    }
    fn write_vectored(&mut self, bytes: &[io::IoSlice<'_>]) -> io::Result<usize> {
        self.transfer(true, |socket| socket.write_vectored(bytes))
    }
    fn flush(&mut self) -> io::Result<()> {
        self.control.check().map_err(io::Error::other)
    }
}
