//! Partial TCP writes retain the original owner's absolute deadline.

use super::*;

impl Socket {
    #[cfg(all(unix, not(any(target_vendor = "apple", target_os = "aix"))))]
    fn wait_writable(&self) -> io::Result<()> {
        use nix::{
            errno::Errno,
            poll::{PollFd, PollFlags, PollTimeout, poll},
        };
        loop {
            // Even handshake writes must observe shutdown/revocation. Round a
            // submillisecond remainder up to one poll tick to avoid busy waiting.
            let wait = self.io_timeout(true)?.min(POLL);
            let timeout = PollTimeout::try_from(wait.max(Duration::from_millis(1)))
                .map_err(io::Error::other)?;
            let mut descriptors = [PollFd::new(self.tcp.as_fd(), PollFlags::POLLOUT)];
            match poll(&mut descriptors, timeout) {
                Ok(_) => {}
                Err(Errno::EINTR) => continue,
                Err(error) => return Err(io::Error::from_raw_os_error(error as i32)),
            }
            self.io_timeout(true)?;
            let events = descriptors[0].revents().unwrap_or(PollFlags::empty());
            if events.intersects(PollFlags::POLLERR | PollFlags::POLLNVAL) {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "socket wait failed",
                ));
            }
            if events.intersects(PollFlags::POLLOUT | PollFlags::POLLHUP) {
                return Ok(());
            }
            // A short poll timeout only rechecks owner state; it does not end
            // the write or establish a fresh write/session deadline.
        }
    }

    fn write_available(&mut self, bytes: &[u8]) -> io::Result<usize> {
        #[cfg(windows)]
        {
            self.io_timeout(true)?;
            self.platform.write(bytes)
        }
        #[cfg(all(unix, not(any(target_vendor = "apple", target_os = "aix"))))]
        {
            use nix::sys::socket::{MsgFlags, send};
            use std::os::fd::AsRawFd;

            self.io_timeout(true)?;
            // Per-call flags preserve O_NONBLOCK and both socket timeout
            // options. A closed peer must never signal this process.
            let flags = MsgFlags::MSG_DONTWAIT | MsgFlags::MSG_NOSIGNAL;
            send(self.tcp.as_raw_fd(), bytes, flags)
                .map_err(|error| io::Error::from_raw_os_error(error as i32))
        }
        #[cfg(any(target_vendor = "apple", target_os = "aix", not(any(unix, windows))))]
        {
            // Apple send flags alone do not bound a blocked write in the
            // native regression. Keep its short blocking timeout adapter.
            let timeout = self.io_timeout(true)?.min(POLL);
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
}

impl Write for Socket {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        loop {
            match self.write_available(bytes) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    // No bytes were accepted by this attempt. Return successful
                    // partial writes unchanged: rustls/write_all owns the suffix,
                    // so neither TLS records nor WS frames are replayed here.
                    self.io_timeout(true)?;
                    #[cfg(test)]
                    if let Some(observer) = self.write_blocked.take() {
                        let _ = observer.try_send(());
                    }
                    #[cfg(all(unix, not(any(target_vendor = "apple", target_os = "aix"))))]
                    self.wait_writable()?;
                    #[cfg(windows)]
                    {
                        let timeout = self.io_timeout(true)?.min(POLL);
                        self.platform.wait(true, timeout)?;
                    }
                }
                result => return result,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        #[cfg(windows)]
        return self.platform.flush();
        #[cfg(not(windows))]
        self.tcp.flush()
    }
}
