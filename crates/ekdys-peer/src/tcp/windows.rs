pub(crate) use mio::net::TcpListener as Listener;
pub(crate) use mio::net::TcpStream as IoStream;
use mio::{Events, Interest, Poll, Token, net::TcpStream};
use std::{
    io,
    net::{Shutdown, SocketAddr, SocketAddrV4},
    time::Instant,
};

/// One owned socket and its readiness queue. Mio creates it non-inheritable
/// and nonblocking through Winsock before issuing connect.
pub struct Stream {
    socket: TcpStream,
    poll: Poll,
    events: Events,
}

pub(crate) fn prepare_pending(socket: &IoStream) -> io::Result<()> {
    socket.set_nodelay(true)
}

pub(crate) fn bind(address: SocketAddrV4) -> io::Result<Listener> {
    Listener::bind(address.into())
}

/// Register one uniquely owned socket for this connection lifetime.
pub(crate) fn from_socket(mut socket: IoStream) -> io::Result<Stream> {
    let poll = Poll::new()?;
    poll.registry().register(
        &mut socket,
        Token(0),
        Interest::READABLE | Interest::WRITABLE,
    )?;
    Ok(Stream {
        socket,
        poll,
        events: Events::with_capacity(2),
    })
}

pub(crate) fn from_pending(socket: IoStream) -> io::Result<Stream> {
    // Mio binds an event source to its original poll for the source lifetime.
    // The pool has deregistered it. Move the same OS socket into a fresh source.
    from_socket(TcpStream::from_std(socket.into()))
}

pub fn connect(
    address: SocketAddrV4,
    deadline: Instant,
    check: &dyn Fn() -> Result<(), &'static str>,
    failed: &'static str,
) -> Result<Stream, &'static str> {
    check()?;
    let result = (|| {
        let mut stream = from_socket(TcpStream::connect(address.into())?)?;
        loop {
            stream.wait(true, deadline, check)?;
            if let Some(error) = stream.socket.take_error()? {
                return Err(error);
            }
            match stream.socket.try_io(|| {
                stream.peer_addr().map_err(|error| {
                    if error.kind() == io::ErrorKind::NotConnected {
                        io::ErrorKind::WouldBlock.into()
                    } else {
                        error
                    }
                })
            }) {
                Ok(peer) if peer == address.into() => break,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                Ok(_) => return Err(io::ErrorKind::NotConnected.into()),
                Err(error) => return Err(error),
            }
        }
        Ok(stream)
    })();
    check()?;
    result.map_err(|_: io::Error| failed)
}

impl Stream {
    pub(crate) fn set_nodelay(&self, enabled: bool) -> io::Result<()> {
        self.socket.set_nodelay(enabled)
    }

    pub(crate) fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.socket.peer_addr()
    }

    pub(crate) fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    pub(crate) fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        self.socket.shutdown(how)
    }

    fn wait(
        &mut self,
        writing: bool,
        deadline: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> io::Result<()> {
        loop {
            check().map_err(io::Error::other)?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match self.poll.poll(
                &mut self.events,
                Some(remaining.min(super::CANCEL_REVIEW_INTERVAL)),
            ) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            }
            check().map_err(io::Error::other)?;
            if self.events.iter().any(|event| {
                event.is_error()
                    || if writing {
                        event.is_writable() || event.is_write_closed()
                    } else {
                        event.is_readable() || event.is_read_closed()
                    }
            }) {
                return Ok(());
            }
        }
    }

    pub(crate) fn transfer<T>(
        &mut self,
        writing: bool,
        deadline: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
        mut operation: impl FnMut(&mut TcpStream) -> io::Result<T>,
    ) -> io::Result<T> {
        loop {
            check().map_err(io::Error::other)?;
            match operation(&mut self.socket) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    self.wait(writing, deadline, check)?;
                }
                result => return result,
            }
        }
    }
}
