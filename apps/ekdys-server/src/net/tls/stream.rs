//! TCP stream adapter. Unix pairs socket readiness with the outbound queue.

use super::{IoControl, OutboundQueue, POLL};
#[cfg(unix)]
use nix::poll::PollFlags;
#[cfg(any(target_os = "aix", not(unix)))]
use std::io::Read;
#[cfg(any(target_vendor = "apple", target_os = "aix", not(unix)))]
use std::io::Write;
#[cfg(unix)]
use std::os::fd::AsFd;
#[cfg(any(target_vendor = "apple", target_os = "aix", not(unix)))]
use std::time::Duration;
use std::{io, net::TcpStream};

pub(in crate::net) struct Transport {
    pub(in crate::net) tcp: TcpStream,
    #[cfg(unix)]
    wakeup: Option<crate::queue::Notification<zeroize::Zeroizing<String>>>,
    // Only cache options that the OS successfully applied to this stream.
    #[cfg(any(target_os = "aix", not(unix)))]
    applied_read_timeout: Option<Duration>,
    #[cfg(any(target_vendor = "apple", target_os = "aix", not(unix)))]
    applied_write_timeout: Option<Duration>,
    #[cfg(test)]
    pub(in crate::net) timeout_updates: (usize, usize),
    #[cfg(test)]
    pub(in crate::net) write_blocked: Option<std::sync::mpsc::SyncSender<()>>,
}

impl Transport {
    pub(super) fn new(tcp: TcpStream) -> io::Result<Self> {
        tcp.set_nonblocking(false)?;
        Ok(Self {
            tcp,
            #[cfg(unix)]
            wakeup: None,
            #[cfg(any(target_os = "aix", not(unix)))]
            applied_read_timeout: None,
            #[cfg(any(target_vendor = "apple", target_os = "aix", not(unix)))]
            applied_write_timeout: None,
            #[cfg(test)]
            timeout_updates: (0, 0),
            #[cfg(test)]
            write_blocked: None,
        })
    }

    pub(super) fn bind_outbound(
        &mut self,
        control: &IoControl,
        capacity: usize,
        metrics: crate::queue::QueueMetrics,
    ) -> io::Result<OutboundQueue> {
        #[cfg(unix)]
        {
            let (outbound, inbox, wakeup) =
                crate::queue::bounded_notified(capacity, metrics, control.deadline, || {
                    control.stopped()
                })?;
            self.wakeup = Some(wakeup);
            Ok((outbound, inbox))
        }
        #[cfg(not(unix))]
        Ok(crate::queue::bounded(capacity, metrics))
    }

    pub(super) fn read(&mut self, control: &IoControl, out: &mut [u8]) -> io::Result<usize> {
        #[cfg(unix)]
        loop {
            self.wait_readable(control)?;
            let result = self.read_available(control, out);
            if self.wakeup.is_none()
                && result
                    .as_ref()
                    .is_err_and(|error| error.kind() == io::ErrorKind::WouldBlock)
            {
                // Handshake/HTTP owners have no outbound queue to flush. A
                // stale readiness result must retain their original deadline.
                continue;
            }
            return result;
        }
        #[cfg(not(unix))]
        self.read_available(control, out)
    }

    /// Wait only when rustls needs actual TCP bytes. Its buffered plaintext and
    /// tungstenite's partial frames stay with their original owners on WouldBlock.
    #[cfg(unix)]
    pub(super) fn wait_readable(&self, control: &IoControl) -> io::Result<()> {
        loop {
            let (tcp, outbound) = self.poll_ready(control, PollFlags::POLLIN)?;
            if let Some(wakeup) = &self.wakeup
                && outbound.intersects(PollFlags::POLLIN | PollFlags::POLLHUP)
            {
                // One acknowledgement per turn. Only the queue can distinguish
                // buffered values from a disconnected sender.
                match wakeup.acknowledge() {
                    Ok(_) => return Err(io::ErrorKind::WouldBlock.into()),
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                        ) =>
                    {
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
            if tcp.intersects(PollFlags::POLLIN | PollFlags::POLLHUP) {
                return Ok(());
            }
            if self.wakeup.is_some() {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            // Handshake and HTTP readers have no outbound notification. Their
            // short polls only recheck owner state; retain the original absolute
            // deadline instead of returning an early timeout to rustls.
        }
    }

    #[cfg(not(unix))]
    pub(super) fn wait_readable(&self, control: &IoControl) -> io::Result<()> {
        // A native timed read has already waited on fallback targets.
        control.timeout(false).map(|_| ())
    }

    pub(super) fn read_available(
        &mut self,
        control: &IoControl,
        out: &mut [u8],
    ) -> io::Result<usize> {
        #[cfg(all(unix, not(target_os = "aix")))]
        {
            use nix::sys::socket::{MsgFlags, recv};
            use std::os::fd::AsRawFd;

            control.timeout(false)?;
            // Readiness is advisory. Never enter a second blocking wait after
            // poll, where an outbound notification could no longer interrupt us.
            // Per-call nonblocking leaves the sole owner's write mode unchanged.
            recv(self.tcp.as_raw_fd(), out, MsgFlags::MSG_DONTWAIT)
                .map_err(|error| io::Error::from_raw_os_error(error as i32))
        }
        #[cfg(any(target_os = "aix", not(unix)))]
        {
            let timeout = control.timeout(false)?;
            if self.applied_read_timeout != Some(timeout) {
                self.tcp.set_read_timeout(Some(timeout))?;
                self.applied_read_timeout = Some(timeout);
                #[cfg(test)]
                {
                    self.timeout_updates.0 += 1;
                }
            }
            self.tcp.read(out)
        }
    }

    #[cfg(unix)]
    fn poll_ready(
        &self,
        control: &IoControl,
        interest: PollFlags,
    ) -> io::Result<(PollFlags, PollFlags)> {
        use nix::{
            errno::Errno,
            poll::{PollFd, PollTimeout, poll},
        };
        let writing = interest == PollFlags::POLLOUT;
        // An outbound wake belongs to the reader. Leave it pending during a write.
        let wakeup = self.wakeup.as_ref().filter(|_| !writing);
        let tcp = PollFd::new(self.tcp.as_fd(), interest);
        let active: &mut [_] = match wakeup {
            Some(signal) => &mut [tcp, PollFd::new(signal.as_fd(), PollFlags::POLLIN)],
            None => &mut [tcp],
        };
        loop {
            let remaining = control.timeout(writing)?;
            let wait = if wakeup.is_some() {
                remaining
            } else {
                remaining.min(POLL)
            };
            // poll uses millisecond ticks. Check the absolute deadline on return.
            let timeout =
                PollTimeout::try_from(wait.as_millis().max(1)).map_err(io::Error::other)?;
            match poll(active, timeout) {
                Ok(_) => break,
                Err(Errno::EINTR) => continue,
                Err(error) => return Err(io::Error::from_raw_os_error(error as i32)),
            }
        }
        control.timeout(writing)?;
        let tcp = active[0].revents().unwrap_or(PollFlags::empty());
        let outbound = active
            .get(1)
            .and_then(PollFd::revents)
            .unwrap_or(PollFlags::empty());
        if (tcp | outbound).intersects(PollFlags::POLLERR | PollFlags::POLLNVAL) {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "socket wait failed",
            ));
        }
        Ok((tcp, outbound))
    }

    pub(super) fn write(&mut self, control: &IoControl, bytes: &[u8]) -> io::Result<usize> {
        let timeout = control.timeout(true)?.min(POLL);
        let result = self.write_available(bytes, timeout);
        let Err(error) = &result else { return result };
        if !matches!(
            error.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
        ) {
            return result;
        }
        #[cfg(test)]
        if let Some(observer) = self.write_blocked.take() {
            let _ = observer.try_send(());
        }
        // Only nonblocking sends need a readiness wait. A native write timeout
        // has already yielded for the current slice of the owner's deadline.
        #[cfg(all(unix, not(any(target_vendor = "apple", target_os = "aix"))))]
        loop {
            let (tcp, _) = self.poll_ready(control, PollFlags::POLLOUT)?;
            if tcp.intersects(PollFlags::POLLOUT | PollFlags::POLLHUP) {
                break;
            }
        }
        Err(io::ErrorKind::WouldBlock.into())
    }

    #[cfg(all(unix, not(any(target_vendor = "apple", target_os = "aix"))))]
    fn write_available(
        &mut self,
        bytes: &[u8],
        _timeout: std::time::Duration,
    ) -> io::Result<usize> {
        use nix::sys::socket::{MsgFlags, send};
        use std::os::fd::AsRawFd;

        // Per-call flags preserve O_NONBLOCK and both socket timeout
        // options. A closed peer must never signal this process.
        let flags = MsgFlags::MSG_DONTWAIT | MsgFlags::MSG_NOSIGNAL;
        send(self.tcp.as_raw_fd(), bytes, flags)
            .map_err(|error| io::Error::from_raw_os_error(error as i32))
    }

    #[cfg(any(target_vendor = "apple", target_os = "aix", not(unix)))]
    fn write_available(&mut self, bytes: &[u8], timeout: Duration) -> io::Result<usize> {
        // Apple send flags alone do not bound a blocked write in the
        // native regression. Keep its short blocking timeout adapter.
        if self.applied_write_timeout != Some(timeout) {
            self.tcp.set_write_timeout(Some(timeout))?;
            self.applied_write_timeout = Some(timeout);
            #[cfg(test)]
            {
                self.timeout_updates.1 += 1;
            }
        }
        self.tcp.write(bytes)
    }
}
