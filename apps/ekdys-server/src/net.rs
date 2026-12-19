//! TLS transport on one selected IPv4 address. Each connection has one I/O owner.
//!
//! The listener owns connection threads; protocol parsing, sessions and TLS I/O
//! remain private adapters behind the existing `Net` API.

mod connection;
mod http;
mod limits;
mod listener;
mod metrics;
#[cfg(test)]
mod rules_tests;
mod session;
#[cfg(test)]
mod tests;
mod tls;
#[cfg(test)]
pub(crate) mod trace;
mod websocket;

use crate::{
    Command,
    bootstrap::credentials::BootstrapCredentials,
    connections::{self, RateLimit, Rejected},
    queue::{QueueMetrics, Sender},
};
use rustls::ServerConfig;
use std::{
    io,
    net::{SocketAddr, TcpStream},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use zeroize::Zeroizing;

use connection::connection;
pub use limits::RuntimeLimits;
use session::Sessions;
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
    limits: RuntimeLimits,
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

// Closing first releases the descriptor, then its admission slot.
struct Accepted {
    stream: TcpStream,
    _permit: ekdys_peer::admission::Permit,
    started: Instant,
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
        limits: RuntimeLimits,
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
                login_rate_limit: Mutex::new(RateLimit::new(limits.logins_per_second)),
                limits,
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
        let Self {
            mut listener,
            admission,
            shared,
            ..
        } = self;
        let limits = shared.limits.connections;
        let owner = &shared;
        connections::run(
            limits.workers,
            |accepted: Accepted| {
                if shared.shutdown.load(Ordering::Acquire) {
                    return;
                }
                if connection(accepted.stream, shared.clone(), accepted.started).is_err() {
                    shared.metrics.update(|m| {
                        m.connection_failed = m.connection_failed.saturating_add(1);
                    });
                }
            },
            || shared.shutdown.store(true, Ordering::Release),
            move |submit| {
                let mut rate = RateLimit::new(limits.accepts_per_second);
                while !owner.shutdown.load(Ordering::Acquire) {
                    let (stream, address) = match listener.accept(&owner.shutdown) {
                        Ok(peer) => peer,
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            if let Err(error) = listener.wait()
                                && error.kind() != io::ErrorKind::Interrupted
                            {
                                return Err("network_owner_failed");
                            }
                            continue;
                        }
                        Err(e) if ekdys_peer::tcp::retry_accept(e.kind()) => continue,
                        Err(_) => return Err("network_owner_failed"),
                    };
                    let Some(job) =
                        Accepted::admit(stream, address, &admission, &mut rate, &owner.metrics)
                    else {
                        continue;
                    };
                    match submit(job) {
                        Ok(()) => (),
                        Err(Rejected::Stopped) => break,
                        Err(Rejected::Full) => owner.metrics.update(|m| {
                            m.connection_limit_rejected =
                                m.connection_limit_rejected.saturating_add(1);
                        }),
                        Err(Rejected::Spawn) => owner.metrics.update(|m| {
                            m.spawn_failed = m.spawn_failed.saturating_add(1);
                        }),
                    }
                }
                Ok(())
            },
        )?
    }
}

impl Accepted {
    fn admit(
        stream: TcpStream,
        address: SocketAddr,
        admission: &ekdys_peer::admission::Admission,
        rate: &mut RateLimit,
        metrics: &Metrics,
    ) -> Option<Self> {
        let started = Instant::now();
        metrics.update(|m| m.tcp_accepted = m.tcp_accepted.saturating_add(1));
        let SocketAddr::V4(remote) = address else {
            return None;
        };
        let permit = match admission.acquire(*remote.ip()) {
            Ok(permit) => permit,
            Err(reason) => {
                metrics.update(|m| {
                    let counter = if reason == ekdys_peer::admission::Rejection::Capacity {
                        &mut m.connection_limit_rejected
                    } else {
                        &mut m.network_policy_rejected
                    };
                    *counter = counter.saturating_add(1);
                });
                return None;
            }
        };
        let accepted = Self {
            stream,
            _permit: permit,
            started,
        };
        if !rate.allow(started) {
            metrics.update(|m| {
                m.accept_rate_rejected = m.accept_rate_rejected.saturating_add(1);
            });
            return None;
        }
        Some(accepted)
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
