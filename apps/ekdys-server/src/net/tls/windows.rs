//! Windows socket readiness. The parent transport owns deadlines and TLS I/O.

use super::{IoControl, OutboundQueue, POLL};
use mio::{Events, Interest, Poll, Token, Waker, net::TcpStream};
use std::{
    io::{self, Read, Write},
    time::Duration,
};

const TCP: Token = Token(0);
const OUTBOUND: Token = Token(1);

pub(in crate::net) struct Transport {
    pub(super) tcp: TcpStream,
    poll: Poll,
    events: Events,
    writing: bool,
    outbound_enabled: bool,
    outbound_pending: bool,
}

impl Transport {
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

    fn wait(&mut self, writing: bool, timeout: Duration) -> io::Result<bool> {
        if writing != self.writing {
            let interest = if writing {
                Interest::WRITABLE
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

    pub(super) fn bind_outbound(
        &mut self,
        _control: &IoControl,
        capacity: usize,
        metrics: crate::queue::QueueMetrics,
    ) -> io::Result<OutboundQueue> {
        let waker = Waker::new(self.poll.registry(), OUTBOUND)?;
        let (outbound, mut inbox) = crate::queue::bounded(capacity, metrics);
        inbox.set_readable_signal(move || {
            // A wake is advisory. The owner also drains the queue after a bounded wait.
            let _ = waker.wake();
        });
        self.outbound_enabled = true;
        Ok((outbound, inbox))
    }

    pub(super) fn read(&mut self, control: &IoControl, out: &mut [u8]) -> io::Result<usize> {
        loop {
            control.timeout(false)?;
            if std::mem::take(&mut self.outbound_pending) {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            match self.tcp.read(out) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    let timeout = control.timeout(false)?;
                    let timeout = if self.outbound_enabled {
                        timeout
                    } else {
                        timeout.min(POLL)
                    };
                    let readable = self.wait(false, timeout)?;
                    if !readable && self.outbound_enabled {
                        control.timeout(false)?;
                        return Err(io::ErrorKind::WouldBlock.into());
                    }
                }
                result => return result,
            }
        }
    }

    pub(super) fn read_available(
        &mut self,
        control: &IoControl,
        out: &mut [u8],
    ) -> io::Result<usize> {
        control.timeout(false)?;
        self.tcp.read(out)
    }

    pub(super) fn wait_readable(&mut self, control: &IoControl) -> io::Result<()> {
        let timeout = control.timeout(false)?;
        // The poll may report both TCP and outbound. Probe the socket on
        // every edge, even when the queued wake won the current turn.
        if std::mem::take(&mut self.outbound_pending)
            || self.wait(false, timeout)?
            || !self.events.is_empty()
        {
            return Ok(());
        }
        Err(io::ErrorKind::WouldBlock.into())
    }

    pub(super) fn write(&mut self, control: &IoControl, bytes: &[u8]) -> io::Result<usize> {
        control.timeout(true)?;
        let result = self.tcp.write(bytes);
        if let Err(error) = &result
            && error.kind() == io::ErrorKind::WouldBlock
        {
            self.wait(true, control.timeout(true)?.min(POLL))?;
        }
        result
    }
}
