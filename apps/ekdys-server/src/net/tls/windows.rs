//! Windows socket readiness. The parent transport owns deadlines and TLS I/O.

use mio::{Events, Interest, Poll, Token, Waker, net::TcpStream};
use std::{
    io::{self, Read, Write},
    time::Duration,
};

const TCP: Token = Token(0);
const OUTBOUND: Token = Token(1);

pub(super) struct Socket {
    tcp: TcpStream,
    poll: Poll,
    events: Events,
    writing: bool,
    outbound_enabled: bool,
    outbound_pending: bool,
}

impl Socket {
    pub(super) fn new(tcp: std::net::TcpStream) -> io::Result<Self> {
        tcp.set_nonblocking(true)?;
        let mut tcp = TcpStream::from_std(tcp);
        let poll = Poll::new()?;
        poll.registry()
            .register(&mut tcp, TCP, Interest::READABLE)?;
        Ok(Self {
            tcp,
            poll,
            events: Events::with_capacity(4),
            writing: false,
            outbound_enabled: false,
            outbound_pending: false,
        })
    }

    pub(super) fn outbound_signal(
        &mut self,
    ) -> io::Result<impl Fn() + Send + Sync + 'static + use<>> {
        let waker = Waker::new(self.poll.registry(), OUTBOUND)?;
        self.outbound_enabled = true;
        Ok(move || {
            // The TLS owner also checks its queue after its bounded wait.
            let _ = waker.wake();
        })
    }

    pub(super) fn outbound_enabled(&self) -> bool {
        self.outbound_enabled
    }

    pub(super) fn wait(&mut self, writing: bool, timeout: Duration) -> io::Result<bool> {
        if !writing && std::mem::take(&mut self.outbound_pending) {
            return Ok(false);
        }
        if writing != self.writing {
            let interest = if writing {
                Interest::READABLE | Interest::WRITABLE
            } else {
                Interest::READABLE
            };
            self.poll
                .registry()
                .reregister(&mut self.tcp, TCP, interest)?;
            self.writing = writing;
        }
        match self.poll.poll(&mut self.events, Some(timeout)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return Ok(false),
            Err(error) => return Err(error),
        }
        let mut readable = false;
        for event in &self.events {
            if event.token() == OUTBOUND {
                self.outbound_pending = true;
            } else if event.token() == TCP {
                // EOF and errors are observed by the next read itself.
                readable |= event.is_readable() || event.is_read_closed() || event.is_error();
            }
        }
        if !writing && std::mem::take(&mut self.outbound_pending) {
            return Ok(false);
        }
        Ok(readable)
    }
}

impl Read for Socket {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.tcp.read(output)
    }
}

impl Write for Socket {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        self.tcp.write(input)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}
