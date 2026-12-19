//! Explicit listener ownership, admission and platform readiness.
use crate::{Control, Pairing, admission, tcp, validate_address, validate_payload};
use rustls::{Connection, ServerConnection};
use std::net::{SocketAddr, SocketAddrV4};
use zeroize::Zeroizing;

/// Field order keeps the admission slot occupied until the socket is closed.
pub(super) struct Accepted {
    pub socket: tcp::Stream,
    pub _permit: Option<admission::Permit>,
    pub started: std::time::Instant,
}
#[cfg(unix)]
#[path = "listener/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "listener/windows.rs"]
mod platform;
#[cfg(windows)]
use platform::Readiness;

/// One explicitly enabled listener for an exchange or a bounded service.
pub struct Listener {
    pub(super) socket: tcp::Listener,
    admission: Option<admission::Admission>,
    #[cfg(windows)]
    pub(super) readiness: std::sync::Mutex<Readiness>,
}
#[cfg(unix)]
impl std::os::fd::AsFd for Listener {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        std::os::fd::AsFd::as_fd(&self.socket)
    }
}
impl Listener {
    pub fn bind(address: SocketAddrV4, control: &Control<'_>) -> Result<Self, &'static str> {
        validate_address(address, true)?;
        control.check()?;
        let socket = tcp::bind(address).map_err(|_| "peer_listen_failed")?;
        let listener = Self::new(socket)?;
        control.check()?;
        Ok(listener)
    }
    fn new(socket: tcp::Listener) -> Result<Self, &'static str> {
        #[cfg(windows)]
        let (socket, readiness) = {
            let mut socket = socket;
            let readiness = Readiness::new(&mut socket).map_err(|_| "peer_listen_failed")?;
            (socket, std::sync::Mutex::new(readiness))
        };
        Ok(Self {
            socket,
            admission: None,
            #[cfg(windows)]
            readiness,
        })
    }
    pub(super) fn accept(
        &self,
        control: &Control<'_>,
    ) -> std::io::Result<(tcp::IoStream, SocketAddr)> {
        control.check().map_err(std::io::Error::other)?;
        self.socket.accept()
    }
    pub(super) fn wait(&self, control: &Control<'_>) -> Result<(), &'static str> {
        platform::wait(self, control)
    }
    pub fn with_admission(mut self, admission: admission::Admission) -> Self {
        self.admission = Some(admission);
        self
    }

    pub(super) fn permit(
        &self,
        ip: std::net::IpAddr,
    ) -> Result<Option<admission::Permit>, admission::Rejection> {
        let std::net::IpAddr::V4(ip) = ip else {
            return Err(admission::Rejection::Address);
        };
        self.admission
            .as_ref()
            .map(|owner| owner.acquire(ip))
            .transpose()
    }
    pub fn local_addr(&self) -> Result<SocketAddrV4, &'static str> {
        match self.socket.local_addr().map_err(|_| "peer_listen_failed")? {
            SocketAddr::V4(address) => Ok(address),
            _ => Err("peer_address_invalid"),
        }
    }
    pub fn exchange(
        self,
        pairing: Pairing,
        payload: &[u8],
        control: &Control<'_>,
    ) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        validate_payload(payload, control)?;
        let connection =
            ServerConnection::new(pairing.server.clone()).map_err(|_| "peer_tls_unavailable")?;
        let accepted = self.accept_filtered(control, |_| true)?;
        drop(self);
        pairing.exchange(
            accepted.socket,
            Connection::Server(connection),
            false,
            payload,
            control,
            None,
        )
    }

    /// One authenticated request, dispatched only to the caller-selected owner.
    /// Authentication and the fixed scope precede callback delivery.
    pub fn respond(
        &self,
        pairing: Pairing,
        control: &Control<'_>,
        response: impl FnOnce(&[u8]) -> Result<Zeroizing<Vec<u8>>, &'static str>,
    ) -> Result<(), &'static str> {
        let connection =
            ServerConnection::new(pairing.server.clone()).map_err(|_| "peer_tls_unavailable")?;
        let accepted = self.accept_filtered(control, |_| true)?;
        let mut response = Some(response);
        let mut once = |request: &[u8]| response.take().ok_or("peer_protocol_rejected")?(request);
        pairing
            .exchange(
                accepted.socket,
                Connection::Server(connection),
                false,
                &[],
                control,
                Some(&mut once),
            )
            .map(|_| ())
    }
}
