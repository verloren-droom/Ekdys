//! TLS transport on one selected IPv4 address. Each connection has one I/O owner.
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
    net::SocketAddr,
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
    /// Accept only an explicitly selected loopback or RFC1918 IPv4 address.
    fn validate_bind_address(bind: std::net::Ipv4Addr) -> Result<(), &'static str> {
        if bind == std::net::Ipv4Addr::LOCALHOST || bind.is_private() {
            Ok(())
        } else {
            Err("listener_address_invalid")
        }
    }

    /// Use the selected private address, or ask the IPv4 routing table which
    /// local address it would use for LAN egress. UDP connect performs only a
    /// local route lookup and sends no datagram. Binding still uses the exact
    /// returned address, never a wildcard listener.
    pub fn resolve_bind_address(
        configured: Option<std::net::Ipv4Addr>,
    ) -> Result<std::net::Ipv4Addr, &'static str> {
        Self::select_bind_address(configured, Self::default_lan_address)
    }

    fn select_bind_address(
        configured: Option<std::net::Ipv4Addr>,
        route_source: impl FnOnce() -> Result<std::net::Ipv4Addr, &'static str>,
    ) -> Result<std::net::Ipv4Addr, &'static str> {
        let bind = match configured {
            Some(bind) => bind,
            None => {
                let bind = route_source()?;
                if !bind.is_private() {
                    return Err("listener_address_unavailable");
                }
                bind
            }
        };
        Self::validate_bind_address(bind)?;
        Ok(bind)
    }

    fn default_lan_address() -> Result<std::net::Ipv4Addr, &'static str> {
        use std::net::{Ipv4Addr, UdpSocket};

        let route = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
            .map_err(|_| "listener_address_unavailable")?;
        route
            .connect((Ipv4Addr::new(1, 1, 1, 1), 9))
            .map_err(|_| "listener_address_unavailable")?;
        let std::net::SocketAddr::V4(address) = route
            .local_addr()
            .map_err(|_| "listener_address_unavailable")?
        else {
            return Err("listener_address_unavailable");
        };
        Ok(*address.ip())
    }

    /// Prepare startup credentials once, before consent or application execution.
    /// The returned configuration owns no paths and opens no listener.
    pub fn load(
        bind: std::net::Ipv4Addr,
        port: u16,
        cert: &Path,
        key: &Path,
        credentials: BootstrapCredentials,
    ) -> Result<Self, &'static str> {
        Self::validate_bind_address(bind)?;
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
    listener: listener::Listener,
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
        let listener = listener::Listener::bind((config.bind, config.port).into(), &shutdown)?;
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

    pub fn run(mut self) -> Result<(), &'static str> {
        let mut owners = ConnectionThreads::new(&self.shared.shutdown);
        let mut accept_rate_limit = RateLimit::new(8);
        let mut failed = false;
        while !self.shared.shutdown.load(Ordering::Acquire) {
            if owners.reap_finished().is_err() {
                failed = true;
                break;
            }
            let accepted = self.listener.accept(&self.shared.shutdown);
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
                    if let Err(error) = self.listener.wait()
                        && error.kind() != io::ErrorKind::Interrupted
                    {
                        self.shared.shutdown.store(true, Ordering::Release);
                        failed = true;
                        break;
                    }
                }
                Err(e) if ekdys_peer::tcp::retry_accept(e.kind()) => continue,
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

#[cfg(test)]
mod bind_tests {
    use super::Config;
    use std::net::Ipv4Addr;

    #[test]
    fn listener_address_policy_accepts_loopback_or_rfc1918_addresses_only() {
        for address in [
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::new(10, 0, 0, 8),
            Ipv4Addr::new(172, 16, 2, 3),
            Ipv4Addr::new(192, 168, 1, 5),
            // The final octet alone cannot identify a directed broadcast
            // without the interface's subnet prefix.
            Ipv4Addr::new(192, 168, 1, 255),
        ] {
            assert_eq!(Config::validate_bind_address(address), Ok(()), "{address}");
        }

        for address in [
            Ipv4Addr::UNSPECIFIED,
            Ipv4Addr::new(8, 8, 8, 8),
            Ipv4Addr::new(169, 254, 1, 1),
            Ipv4Addr::new(192, 0, 2, 1),
            Ipv4Addr::new(224, 0, 0, 1),
            Ipv4Addr::BROADCAST,
        ] {
            assert_eq!(
                Config::validate_bind_address(address),
                Err("listener_address_invalid"),
                "{address} must not be used for a server listener"
            );
        }
    }

    #[test]
    fn omitted_bind_address_uses_the_route_source_and_rejects_nonprivate_routes() {
        let selected = || Ok(Ipv4Addr::new(192, 168, 1, 8));
        assert_eq!(
            Config::select_bind_address(None, selected),
            Ok(Ipv4Addr::new(192, 168, 1, 8))
        );

        let nonprivate = || Ok(Ipv4Addr::new(8, 8, 8, 8));
        assert_eq!(
            Config::select_bind_address(None, nonprivate),
            Err("listener_address_unavailable")
        );

        let loopback = || Ok(Ipv4Addr::LOCALHOST);
        assert_eq!(
            Config::select_bind_address(None, loopback),
            Err("listener_address_unavailable")
        );

        let explicit = || panic!("an explicit bind address must not inspect the route");
        assert_eq!(
            Config::select_bind_address(Some(Ipv4Addr::LOCALHOST), explicit),
            Ok(Ipv4Addr::LOCALHOST)
        );
    }
}
