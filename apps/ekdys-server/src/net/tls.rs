//! TLS configuration and socket I/O with absolute read/write deadlines.

use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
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

#[cfg_attr(windows, path = "tls/windows.rs")]
#[cfg_attr(not(windows), path = "tls/stream.rs")]
mod platform;

pub(super) struct Socket {
    transport: platform::Transport,
    pub(super) control: IoControl,
    read_mode: ReadMode,
}

/// HTTP and TLS handshakes can wait inside Read. A WebSocket holds a shared
/// mailbox reservation during parsing, so its transport yields before waiting.
enum ReadMode {
    Blocking,
    Probe,
    Waiting,
}

/// The connection owner alone can change its deadlines or bind a session.
pub(super) struct IoControl {
    pub(super) deadline: Instant,
    pub(super) write_deadline: Instant,
    pub(super) poll: Duration,
    pub(super) shutdown: Arc<AtomicBool>,
    pub(super) close: Option<Arc<AtomicBool>>,
}

impl Socket {
    pub(super) fn new(
        tcp: TcpStream,
        deadline: Instant,
        poll: Duration,
        shutdown: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        Ok(Self {
            transport: platform::Transport::new(tcp)?,
            read_mode: ReadMode::Blocking,
            control: IoControl {
                deadline,
                write_deadline: deadline,
                poll,
                shutdown,
                close: None,
            },
        })
    }

    #[cfg(all(test, unix))]
    pub(super) fn transport(&mut self) -> &mut platform::Transport {
        &mut self.transport
    }

    /// Bind the connection's queue before publishing its sender.
    pub(super) fn outbound_queue(
        &mut self,
        capacity: usize,
        metrics: crate::queue::QueueMetrics,
    ) -> io::Result<OutboundQueue> {
        self.control.timeout(false)?;
        self.transport
            .bind_outbound(&self.control, capacity, metrics)
    }

    pub(super) fn begin_websocket_reads(&mut self) {
        self.read_mode = ReadMode::Probe;
    }

    /// Parser budget yields and buffered data need another turn immediately.
    /// Only an actual empty transport read should wait for a notification.
    pub(super) fn input_ready(&mut self) -> io::Result<bool> {
        if !matches!(self.read_mode, ReadMode::Waiting) {
            return Ok(true);
        }
        match self.transport.wait_readable(&self.control) {
            Ok(()) => {
                self.read_mode = ReadMode::Probe;
                Ok(true)
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(false),
            Err(error) => Err(error),
        }
    }
}

impl IoControl {
    fn stopped(&self) -> bool {
        self.shutdown.load(Ordering::Acquire)
            || self
                .close
                .as_ref()
                .is_some_and(|close| close.load(Ordering::Acquire))
    }

    pub(super) fn timeout(&self, writing: bool) -> io::Result<Duration> {
        if self.stopped() {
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
}

impl Read for Socket {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if matches!(self.read_mode, ReadMode::Blocking) {
            return self.transport.read(&self.control, out);
        }
        let result = self.transport.read_available(&self.control, out);
        self.read_mode = match &result {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => ReadMode::Waiting,
            _ => ReadMode::Probe,
        };
        result
    }
}

impl Write for Socket {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        loop {
            // A retry follows an interrupted call or a wait with no bytes sent.
            // rustls owns the suffix of a successful partial write.
            match self.transport.write(&self.control, bytes) {
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) =>
                {
                    continue;
                }
                result => return result,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.transport.tcp.flush()
    }
}

pub(super) type Tls = StreamOwned<ServerConnection, Socket>;

#[cfg(all(test, unix, not(target_os = "aix")))]
mod ready_tests;
#[cfg(all(test, unix))]
mod tests;
