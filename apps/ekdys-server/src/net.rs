//! Optional loopback TLS transport. Each bounded connection has one I/O owner.
//!
//! The listener owns connection threads; protocol parsing, sessions and TLS I/O
//! remain private adapters behind the existing `Net` API.

mod connection;
mod http;
mod listener;
mod metrics;
#[cfg(test)]
mod rules_tests;
mod session;
#[cfg(test)]
mod tests;
mod threads;
mod tls;
#[cfg(test)]
pub(crate) mod trace;
mod websocket;

use crate::{
    Command,
    bootstrap::credentials::BootstrapCredentials,
    queue::{QueueMetrics, Sender},
};
use rustls::ServerConfig;
use std::{
    io,
    net::{SocketAddr, TcpListener},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

use connection::connection;
use session::Sessions;
use threads::ConnectionThreads;
use tls::{secret_file, tls_config};

pub use metrics::{Metrics, Snapshot};
pub use session::SessionControl;

pub struct Config {
    bind: std::net::Ipv4Addr,
    port: u16,
    tls: ServerConfig,
    credentials: BootstrapCredentials,
}

impl Config {
    /// Prepare startup credentials once, before consent or application execution.
    /// The returned configuration owns no paths and opens no listener.
    pub fn load(
        bind: std::net::Ipv4Addr,
        port: u16,
        cert: &Path,
        key: &Path,
        credentials: BootstrapCredentials,
    ) -> Result<Self, &'static str> {
        let certificate_bytes = secret_file(cert, false)?;
        let tls = {
            let key_bytes = Zeroizing::new(secret_file(key, true)?);
            tls_config(&certificate_bytes, &key_bytes)
        }?;
        Ok(Self {
            bind,
            port,
            tls,
            credentials,
        })
    }
}

pub struct Net {
    admission: ekdys_peer::admission::Admission,
    listener: TcpListener,
    address: SocketAddr,
    shared: Arc<Shared>,
}

struct Shared {
    #[cfg(unix)]
    current: Option<crate::current::files::Files>,
    tls: Arc<ServerConfig>,
    authority: String,
    sessions: Arc<Mutex<Sessions>>,
    login_rate_limit: Mutex<RateLimit>,
    bus: Sender<Command>,
    metrics: Metrics,
    outbound_metrics: QueueMetrics,
    shutdown: Arc<AtomicBool>,
}

impl Shared {
    fn check_current(&self, deadline: Instant) -> Result<(), &'static str> {
        #[cfg(unix)]
        if let Some(current) = &self.current
            && let Err(error) = current.check_until(deadline)
        {
            self.shutdown.store(true, Ordering::Release);
            return Err(error);
        }
        let _ = deadline;
        Ok(())
    }
}

/// A fixed window deliberately rejects bursts instead of buffering work.
struct RateLimit {
    start: Instant,
    used: u32,
    limit: u32,
}
impl RateLimit {
    fn new(limit: u32) -> Self {
        Self {
            start: Instant::now(),
            used: 0,
            limit,
        }
    }
    fn allow(&mut self, now: Instant) -> bool {
        if now.duration_since(self.start) >= Duration::from_secs(1) {
            self.start = now;
            self.used = 0;
        }
        if self.used >= self.limit {
            return false;
        }
        self.used += 1;
        true
    }
}

impl Net {
    pub fn configured_authority(address: SocketAddr) -> String {
        if address.ip().is_loopback() {
            format!("localhost:{}", address.port())
        } else {
            address.to_string()
        }
    }

    pub fn bind(
        config: Config,
        bus: Sender<Command>,
        shutdown: Arc<AtomicBool>,
        admission: ekdys_peer::admission::Admission,
    ) -> Result<Self, &'static str> {
        #[cfg(unix)]
        let listener = ekdys_executor::with_descriptor_setup(
            None,
            || {
                if shutdown.load(Ordering::Acquire) {
                    Err("listener_bind_failed")
                } else {
                    Ok(())
                }
            },
            "listener_bind_failed",
            || TcpListener::bind((config.bind, config.port)).map_err(|_| "listener_bind_failed"),
        )?;
        #[cfg(not(unix))]
        let listener =
            TcpListener::bind((config.bind, config.port)).map_err(|_| "listener_bind_failed")?;
        listener
            .set_nonblocking(true)
            .map_err(|_| "listener_configuration_failed")?;
        let address = listener
            .local_addr()
            .map_err(|_| "listener_configuration_failed")?;
        Ok(Self {
            admission,
            listener,
            address,
            shared: Arc::new(Shared {
                #[cfg(unix)]
                current: crate::current::files::active(),
                tls: Arc::new(config.tls),
                authority: Self::configured_authority(address),
                sessions: Arc::new(Mutex::new(Sessions {
                    credentials: config.credentials,
                    slots: Default::default(),
                })),
                login_rate_limit: Mutex::new(RateLimit::new(8)),
                bus,
                metrics: Metrics::default(),
                outbound_metrics: QueueMetrics::default(),
                shutdown,
            }),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.address
    }

    pub fn session_control(&self) -> SessionControl {
        SessionControl::new(Arc::clone(&self.shared.sessions))
    }

    pub fn outbound_metrics(&self) -> QueueMetrics {
        self.shared.outbound_metrics.clone()
    }

    pub fn metrics(&self) -> Metrics {
        self.shared.metrics.clone()
    }

    pub fn run(self) -> Result<(), &'static str> {
        let mut owners = ConnectionThreads::new(&self.shared.shutdown);
        let mut accept_rate_limit = RateLimit::new(8);
        let mut failed = false;
        while !self.shared.shutdown.load(Ordering::Acquire) {
            if owners.reap_finished().is_err() {
                failed = true;
                break;
            }
            #[cfg(unix)]
            let accepted = ekdys_executor::with_descriptor_setup(
                None,
                || {
                    if self.shared.shutdown.load(Ordering::Acquire) {
                        Err(io::ErrorKind::Interrupted.into())
                    } else {
                        Ok(())
                    }
                },
                io::ErrorKind::Other.into(),
                || self.listener.accept(),
            );
            #[cfg(not(unix))]
            let accepted = self.listener.accept();
            match accepted {
                Ok((stream, address)) => {
                    self.shared.metrics.update(|m| {
                        m.tcp_accepted = m.tcp_accepted.saturating_add(1);
                    });
                    let SocketAddr::V4(remote) = address else {
                        continue;
                    };
                    let permit = match self.admission.acquire(*remote.ip()) {
                        Ok(permit) => permit,
                        Err(reason) => {
                            self.shared.metrics.update(|m| {
                                let counter =
                                    if reason == ekdys_peer::admission::Rejection::Capacity {
                                        &mut m.connection_limit_rejected
                                    } else {
                                        &mut m.network_policy_rejected
                                    };
                                *counter = counter.saturating_add(1);
                            });
                            continue;
                        }
                    };
                    if !accept_rate_limit.allow(Instant::now()) {
                        self.shared.metrics.update(|m| {
                            m.accept_rate_rejected = m.accept_rate_rejected.saturating_add(1);
                        });
                        drop(stream);
                        continue;
                    }
                    let shared = self.shared.clone();
                    if let Ok(owner) = thread::Builder::new()
                        .name("server-connection".into())
                        .spawn(move || {
                            let _permit = permit;
                            let metrics = shared.metrics.clone();
                            if connection(stream, shared).is_err() {
                                metrics.update(|m| {
                                    m.connection_failed = m.connection_failed.saturating_add(1);
                                });
                            }
                        })
                    {
                        owners.push(owner);
                    } else {
                        self.shared.metrics.update(|m| {
                            m.spawn_failed = m.spawn_failed.saturating_add(1);
                        });
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if let Err(error) = listener::wait(&self.listener)
                        && error.kind() != io::ErrorKind::Interrupted
                    {
                        self.shared.shutdown.store(true, Ordering::Release);
                        failed = true;
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    self.shared.shutdown.store(true, Ordering::Release);
                    failed = true;
                    break;
                }
            }
        }
        drop(self.listener);
        failed |= owners.finish().is_err();
        if failed {
            Err("network_owner_failed")
        } else {
            Ok(())
        }
    }
}
