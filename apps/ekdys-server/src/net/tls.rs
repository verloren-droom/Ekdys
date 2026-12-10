//! TLS configuration and socket I/O with absolute read/write deadlines.

use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
#[cfg(unix)]
use std::os::fd::AsFd;
use std::{
    io::{self, Read, Write},
    net::TcpStream,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub(super) const HANDSHAKE_TIME: Duration = Duration::from_secs(3);
pub(super) const POLL: Duration = Duration::from_millis(25);
pub(super) const WRITE_TIME: Duration = Duration::from_millis(250);

pub(super) fn tls_config(
    certificate_bytes: &[u8],
    key_bytes: &[u8],
) -> Result<ServerConfig, &'static str> {
    let certificates = CertificateDer::pem_slice_iter(certificate_bytes)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "invalid_certificate")?;
    if certificates.is_empty() {
        return Err("invalid_certificate");
    }
    let key = PrivateKeyDer::from_pem_slice(key_bytes).map_err(|_| "invalid_private_key")?;
    ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| "tls_configuration_failed")?
        .with_no_client_auth()
        .with_single_cert(certificates, key)
        .map_err(|_| "tls_configuration_failed")
}

pub(super) fn secret_file(path: &Path, private: bool) -> Result<Vec<u8>, &'static str> {
    use ekdys_private::files::{self, ReadError};
    files::read(path, 65_536, private).map_err(|error| match error {
        ReadError::Unavailable => "tls_file_unavailable",
        ReadError::Invalid => "invalid_tls_file",
        ReadError::Permissions => "private_key_permissions",
        ReadError::Unsupported => "tls_file_unsupported",
    })
}

type OutboundQueue = (
    crate::queue::Sender<zeroize::Zeroizing<String>>,
    crate::queue::Receiver<zeroize::Zeroizing<String>>,
);

#[cfg(windows)]
mod windows;

pub(super) struct Socket {
    #[cfg(windows)]
    platform: windows::Socket,
    #[cfg(not(windows))]
    pub(super) tcp: TcpStream,
    // The connection's sole I/O owner also owns its socket options. Retain only
    // the last successfully applied values, never an authorization/deadline.
    #[cfg(any(target_os = "aix", not(any(unix, windows))))]
    pub(super) applied_read_timeout: Option<Duration>,
    #[cfg(any(target_vendor = "apple", target_os = "aix", not(any(unix, windows))))]
    pub(super) applied_write_timeout: Option<Duration>,
    #[cfg(all(test, not(windows)))]
    pub(super) timeout_updates: (usize, usize),
    #[cfg(test)]
    pub(super) write_blocked: Option<std::sync::mpsc::SyncSender<()>>,
    pub(super) deadline: Instant,
    pub(super) write_deadline: Instant,
    pub(super) poll: Duration,
    pub(super) shutdown: Arc<AtomicBool>,
    pub(super) close: Option<Arc<AtomicBool>>,
    #[cfg(unix)]
    pub(super) wakeup: Option<crate::queue::Notification<zeroize::Zeroizing<String>>>,
}
impl Socket {
    pub(super) fn new(
        tcp: TcpStream,
        deadline: Instant,
        poll: Duration,
        shutdown: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        #[cfg(windows)]
        let platform = windows::Socket::new(tcp)?;
        #[cfg(not(windows))]
        tcp.set_nonblocking(false)?;
        Ok(Self {
            #[cfg(windows)]
            platform,
            #[cfg(not(windows))]
            tcp,
            #[cfg(any(target_os = "aix", not(any(unix, windows))))]
            applied_read_timeout: None,
            #[cfg(any(target_vendor = "apple", target_os = "aix", not(any(unix, windows))))]
            applied_write_timeout: None,
            #[cfg(all(test, not(windows)))]
            timeout_updates: (0, 0),
            #[cfg(test)]
            write_blocked: None,
            deadline,
            write_deadline: deadline,
            poll,
            shutdown,
            close: None,
            #[cfg(unix)]
            wakeup: None,
        })
    }

    /// Bind one connection-owned outbound mailbox to TCP readiness before publishing its sender.
    pub(super) fn outbound_queue(
        &mut self,
        capacity: usize,
        metrics: crate::queue::QueueMetrics,
    ) -> io::Result<OutboundQueue> {
        self.io_timeout(false)?;
        #[cfg(unix)]
        {
            let (outbound, inbox, wakeup) =
                crate::queue::bounded_notified(capacity, metrics, self.deadline, || {
                    self.io_timeout(false).is_err()
                })?;
            self.wakeup = Some(wakeup);
            Ok((outbound, inbox))
        }
        #[cfg(windows)]
        {
            let (outbound, mut inbox) = crate::queue::bounded(capacity, metrics);
            inbox.set_readable_signal(self.platform.outbound_signal()?);
            Ok((outbound, inbox))
        }
        #[cfg(not(any(unix, windows)))]
        Ok(crate::queue::bounded(capacity, metrics))
    }

    /// Wait only when rustls needs actual TCP bytes. Its buffered plaintext and
    /// tungstenite's partial frames stay with their original owners on WouldBlock.
    #[cfg(unix)]
    fn wait_readable(&self) -> io::Result<()> {
        use nix::{
            errno::Errno,
            poll::{PollFd, PollFlags, PollTimeout, poll},
        };
        let wakeup = self.wakeup.as_ref();
        loop {
            let wait = self.io_timeout(false)?;
            let timeout = PollTimeout::try_from(if wakeup.is_some() {
                wait
            } else {
                wait.min(POLL)
            })
            .map_err(io::Error::other)?;
            let wait_for_events = |descriptors: &mut [PollFd<'_>]| {
                poll(descriptors, timeout).map(|_| {
                    [
                        descriptors[0].revents().unwrap_or(PollFlags::empty()),
                        descriptors
                            .get(1)
                            .and_then(PollFd::revents)
                            .unwrap_or(PollFlags::empty()),
                    ]
                })
            };
            let tcp = PollFd::new(self.tcp.as_fd(), PollFlags::POLLIN);
            let ready = match wakeup {
                Some(wakeup) => {
                    wait_for_events(&mut [tcp, PollFd::new(wakeup.as_fd(), PollFlags::POLLIN)])
                }
                None => wait_for_events(&mut [tcp]),
            };
            let events = match ready {
                Ok(events) => events,
                Err(Errno::EINTR) => continue,
                Err(error) => return Err(io::Error::from_raw_os_error(error as i32)),
            };
            // Revocation, shutdown and the absolute session deadline take
            // priority even when both network data and outbound work are ready.
            self.io_timeout(false)?;
            if events
                .iter()
                .any(|flags| flags.intersects(PollFlags::POLLERR | PollFlags::POLLNVAL))
            {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "socket wait failed",
                ));
            }
            if let Some(wakeup) = wakeup
                && events[1].intersects(PollFlags::POLLIN | PollFlags::POLLHUP)
            {
                // A fixed read bounds notification work under concurrent sends.
                // EOF also returns to the queue: it alone owns the decision to
                // deliver buffered values and then report sender disconnection.
                match wakeup.acknowledge() {
                    Ok(_) => return Err(io::ErrorKind::WouldBlock.into()),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                    Err(error) => return Err(error),
                }
            }
            if events[0].intersects(PollFlags::POLLIN | PollFlags::POLLHUP) {
                return Ok(());
            }
            if wakeup.is_some() {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            // Handshake and HTTP readers have no outbound notification. Their
            // short polls only recheck owner state; retain the original absolute
            // deadline instead of returning an early timeout to rustls.
        }
    }

    pub(super) fn io_timeout(&self, writing: bool) -> io::Result<Duration> {
        if self.shutdown.load(Ordering::Acquire)
            || self
                .close
                .as_ref()
                .is_some_and(|close| close.load(Ordering::Acquire))
        {
            // rustls retries Interrupted internally; use a terminal error.
            // Recheck owner revocation even if WS reads never finish a message.
            return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "stopping"));
        }
        let deadline = if writing {
            self.deadline.min(self.write_deadline)
        } else {
            self.deadline
        };
        deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .map(|d| d.min(self.poll))
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "deadline"))
    }

    #[cfg(not(windows))]
    fn read_available(&mut self, out: &mut [u8]) -> io::Result<usize> {
        #[cfg(all(unix, not(target_os = "aix")))]
        {
            use nix::sys::socket::{MsgFlags, recv};
            use std::os::fd::AsRawFd;

            self.io_timeout(false)?;
            // Readiness is advisory. Never enter a second blocking wait after
            // poll, where an outbound notification could no longer interrupt us.
            // Per-call nonblocking leaves the sole owner's write mode unchanged.
            recv(self.tcp.as_raw_fd(), out, MsgFlags::MSG_DONTWAIT)
                .map_err(|error| io::Error::from_raw_os_error(error as i32))
        }
        #[cfg(any(target_os = "aix", not(any(unix, windows))))]
        {
            let timeout = self.io_timeout(false)?;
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
}
impl Read for Socket {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        #[cfg(unix)]
        loop {
            self.wait_readable()?;
            let result = self.read_available(out);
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
        #[cfg(windows)]
        loop {
            self.io_timeout(false)?;
            match self.platform.read(out) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    let timeout = self.io_timeout(false)?;
                    let timeout = if self.platform.outbound_enabled() {
                        timeout
                    } else {
                        timeout.min(POLL)
                    };
                    let readable = self.platform.wait(false, timeout)?;
                    self.io_timeout(false)?;
                    if !readable && self.platform.outbound_enabled() {
                        return Err(io::ErrorKind::WouldBlock.into());
                    }
                }
                result => return result,
            }
        }
        #[cfg(not(any(unix, windows)))]
        self.read_available(out)
    }
}
mod write;
pub(super) type Tls = StreamOwned<ServerConnection, Socket>;

#[cfg(all(test, unix, not(target_os = "aix")))]
mod ready_tests;
#[cfg(all(test, unix))]
mod tests;
