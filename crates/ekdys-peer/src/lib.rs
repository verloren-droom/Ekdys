#![cfg(unix)]
pub mod account;
pub mod current;
pub mod events;
pub mod https;
pub mod tcp;
// One explicitly selected peer, one approved byte exchange, no plugin authority.
// Trust and cancellation belong to the local caller; a peer cannot supply them.
mod conversation;
mod file_transfer;
pub use file_transfer::{
    COMPRESSIBLE_FILE_SCOPE, FILE_TRANSFER_SCOPE, FileContent, FilePrefix, FileProgress,
    FileTransfer, FileTransfers, file_candidate_error,
};
mod local_input;
mod password_transport;
pub use conversation::Conversation;
pub use password_transport::{PasswordClient, PasswordServer};
mod revocation;
mod service;
mod socket;
mod tls;
mod traffic;
pub use traffic::{Traffic, TrafficSample};

pub use revocation::{MAX_REVOCATION_BYTES, Revocations};
pub use service::{AdmissionStats, ClientAdmission, Service};

use ekdys_core::{encoding::parse_hex, valid_plugin_id};
use ring::digest::{SHA256, digest};
use rustls::{
    ClientConfig, ClientConnection, Connection, RootCertStore, ServerConfig, ServerConnection,
    client::{Resumption, WebPkiServerVerifier},
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject},
    server::{NoServerSessionStorage, WebPkiClientVerifier},
    sign::{CertifiedKey, SingleCertAndKey},
};
use std::{
    io::{IoSlice, Read, Write},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream},
    sync::Arc,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub const MAX_PAYLOAD_BYTES: usize = 65536;
pub const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(15);
pub const MAX_ROOTS_BYTES: usize = 65536;
pub const MAX_CHAIN_BYTES: usize = 32768;
pub const MAX_KEY_BYTES: usize = 16384;
const ALPN: &[u8] = b"ekdys-peer/1";
type Responder<'a> = dyn FnMut(&[u8]) -> Result<Zeroizing<Vec<u8>>, &'static str> + 'a;

/// Original command lifetime and borrowed local authorization observation.
/// This object does not grant any Host capability or permit a remote action.
pub struct Control<'a> {
    deadline: Instant,
    cancelled: &'a dyn Fn() -> bool,
    receive_limit: usize,
    before_release: Option<&'a dyn Fn() -> Result<(), &'static str>>,
    traffic: Option<&'a Traffic>,
    live: Option<&'a account::live::Lifetime>,
    idle_wakeup: Option<std::os::fd::BorrowedFd<'a>>,
}
impl<'a> Control<'a> {
    pub fn new(started: Instant, cancelled: &'a dyn Fn() -> bool) -> Self {
        Self {
            deadline: started + EXCHANGE_TIMEOUT,
            cancelled,
            receive_limit: MAX_PAYLOAD_BYTES,
            before_release: None,
            traffic: None,
            live: None,
            idle_wakeup: None,
        }
    }
    pub fn deadline(&self) -> Instant {
        self.live
            .map_or(self.deadline, |live| self.deadline.min(live.deadline()))
    }
    pub fn is_live(&self) -> bool {
        self.live.is_some()
    }
    /// The live listener's trusted supervisor is readable on cancel or EOF.
    pub fn with_idle_wakeup(mut self, descriptor: std::os::fd::BorrowedFd<'a>) -> Self {
        self.idle_wakeup = Some(descriptor);
        self
    }
    pub fn check(&self) -> Result<(), &'static str> {
        if Instant::now() >= self.deadline() {
            Err("peer_deadline_exceeded")
        } else if (self.cancelled)() {
            Err("peer_cancelled")
        } else {
            Ok(())
        }
    }
    pub fn with_traffic(mut self, traffic: Option<&'a Traffic>) -> Self {
        self.traffic = traffic;
        self
    }
    pub fn for_live(live: &'a account::live::Lifetime, cancelled: &'a dyn Fn() -> bool) -> Self {
        Self {
            deadline: live.end(),
            cancelled,
            receive_limit: account::plugins::MAX_ATTACHMENT_FRAME_BYTES,
            before_release: None,
            traffic: None,
            live: Some(live),
            idle_wakeup: None,
        }
    }
    pub fn with_deadline(mut self, deadline: Instant) -> Self {
        self.deadline = self.deadline.min(deadline);
        self
    }
    pub fn with_cancelled<'b>(&'b self, cancelled: &'b dyn Fn() -> bool) -> Control<'b> {
        Control {
            deadline: self.deadline,
            cancelled,
            receive_limit: self.receive_limit,
            before_release: self.before_release,
            traffic: self.traffic,
            live: self.live,
            idle_wakeup: self.idle_wakeup,
        }
    }
    pub fn restrict_receive(mut self, limit: usize) -> Self {
        self.receive_limit = self.receive_limit.min(limit);
        self
    }
    pub fn with_limit(&self, limit: usize) -> Control<'a> {
        Control {
            deadline: self.deadline,
            cancelled: self.cancelled,
            receive_limit: self.receive_limit.min(limit),
            before_release: self.before_release,
            traffic: self.traffic,
            live: self.live,
            idle_wakeup: self.idle_wakeup,
        }
    }
    pub fn with_release<'b>(
        &'b self,
        check: &'b dyn Fn() -> Result<(), &'static str>,
    ) -> Control<'b> {
        Control {
            deadline: self.deadline,
            cancelled: self.cancelled,
            receive_limit: self.receive_limit,
            before_release: Some(check),
            traffic: self.traffic,
            live: self.live,
            idle_wakeup: self.idle_wakeup,
        }
    }
    /// Recheck this control's release authority when composing a domain guard.
    /// An additional guard must retain the original selected authority.
    pub fn check_release(&self) -> Result<(), &'static str> {
        self.check()?;
        if let Some(check) = self.before_release {
            check()?;
        }
        self.check()
    }
}

/// An independently confirmed certificate selection and exchange-purpose label.
/// The label is not proof of a plugin identity, grant or server account.
pub struct Reference {
    sha256: [u8; 32],
    preface: Vec<u8>,
}
impl Reference {
    pub fn matches(&self, other: &Self) -> bool {
        self.sha256 == other.sha256 && self.preface == other.preface
    }
    pub fn new(expected: &str, scope: &str) -> Result<Self, &'static str> {
        let sha256 = parse_hex(expected).ok_or("peer_reference_invalid")?;
        Ok(Self {
            sha256,
            preface: scope_preface(scope)?,
        })
    }

    fn has_scope(&self, scope: &str) -> bool {
        self.preface.get(11..) == Some(scope.as_bytes())
    }
}

fn scope_preface(scope: &str) -> Result<Vec<u8>, &'static str> {
    if scope.len() > 128 || !valid_plugin_id(scope) {
        return Err("peer_scope_invalid");
    }
    let mut preface = Vec::with_capacity(11 + scope.len());
    preface.extend_from_slice(b"EkdysPeer\x01");
    preface.push(scope.len() as u8);
    preface.extend_from_slice(scope.as_bytes());
    Ok(preface)
}

fn roots_from_pem(roots: &[u8]) -> Result<RootCertStore, &'static str> {
    if roots.is_empty() || roots.len() > MAX_ROOTS_BYTES {
        return Err("peer_material_invalid");
    }
    let mut trust = RootCertStore::empty();
    for cert in CertificateDer::pem_slice_iter(roots) {
        trust
            .add(cert.map_err(|_| "peer_material_invalid")?)
            .map_err(|_| "peer_material_invalid")?;
    }
    if trust.is_empty() {
        return Err("peer_material_invalid");
    }
    Ok(trust)
}

fn tls_signer(
    chain: &[u8],
    key: Zeroizing<Vec<u8>>,
    provider: &rustls::crypto::CryptoProvider,
) -> Result<Arc<SingleCertAndKey>, &'static str> {
    if chain.is_empty()
        || chain.len() > MAX_CHAIN_BYTES
        || key.is_empty()
        || key.len() > MAX_KEY_BYTES
    {
        return Err("peer_material_invalid");
    }
    let certificates = CertificateDer::pem_slice_iter(chain)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "peer_material_invalid")?;
    if certificates.is_empty() || certificates.len() > 4 {
        return Err("peer_material_invalid");
    }
    let private = PrivateKeyDer::from_pem_slice(&key).map_err(|_| "peer_material_invalid")?;
    Ok(Arc::new(SingleCertAndKey::from(
        CertifiedKey::from_der(certificates, private, provider)
            .map_err(|_| "peer_material_invalid")?,
    )))
}

fn exchange_preface(
    stream: &mut tls::Stream<'_, '_>,
    control: &Control<'_>,
    preface: &[u8],
) -> Result<(), &'static str> {
    stream
        .write_all(preface)
        .and_then(|()| stream.flush())
        .map_err(|_| "peer_transport_failed")?;
    // Read the bounded remote header first so mismatching label lengths
    // fail immediately instead of waiting for our own expected length.
    let mut header = [0; 11];
    stream
        .read_exact(&mut header)
        .map_err(|_| "peer_transport_failed")?;
    if header[..10] != *b"EkdysPeer\x01" || header[10] as usize > 128 {
        return Err("peer_protocol_rejected");
    }
    let mut scope = [0; 128];
    let length = header[10] as usize;
    stream
        .read_exact(&mut scope[..length])
        .map_err(|_| "peer_transport_failed")?;
    if scope[..length] != preface[11..] {
        return Err("peer_scope_mismatch");
    }
    control.check()?;
    Ok(())
}

/// Single-use authenticated transport configuration, with no key getter/clone.
pub struct Pairing {
    reference: Reference,
    revocation_sha256: [u8; 32],
    client: Arc<ClientConfig>,
    server: Arc<ServerConfig>,
}
impl Pairing {
    pub fn has_scope(&self, scope: &str) -> bool {
        self.reference.has_scope(scope)
    }
    /// Trusted transport owner reuses verified immutable configuration only.
    /// Every call opens a fresh connection; no status, session or grant is cloned.
    pub fn fresh(&self) -> Self {
        Self {
            reference: Reference {
                sha256: self.reference.sha256,
                preface: self.reference.preface.clone(),
            },
            revocation_sha256: self.revocation_sha256,
            client: Arc::clone(&self.client),
            server: Arc::clone(&self.server),
        }
    }
    pub fn peer_sha256(&self) -> &[u8; 32] {
        &self.reference.sha256
    }
    pub fn revocation_sha256(&self) -> &[u8; 32] {
        &self.revocation_sha256
    }
    pub fn matches(&self, reference: &Reference) -> bool {
        self.reference.matches(reference)
    }
    /// Consume a bounded PEM key; ring parses it once and both roles share its
    /// signer. Roots, peer reference and CRLs come from independent trusted input.
    pub fn new(
        reference: Reference,
        roots: &[u8],
        chain: &[u8],
        key: Zeroizing<Vec<u8>>,
        revocations: Revocations,
    ) -> Result<Self, &'static str> {
        let trust = roots_from_pem(roots)?;
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let signer = tls_signer(chain, key, &provider)?;
        let trust = Arc::new(trust);
        let server_verifier =
            WebPkiServerVerifier::builder_with_provider(trust.clone(), provider.clone())
                .with_crls(revocations.lists.clone())
                .enforce_revocation_expiration()
                .build()
                .map_err(|_| "peer_revocation_invalid")?;
        let mut client = ClientConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| "peer_tls_unavailable")?
            .with_webpki_verifier(server_verifier)
            .with_client_cert_resolver(signer.clone());
        client.alpn_protocols = vec![ALPN.to_vec()];
        client.resumption = Resumption::disabled();
        client.enable_early_data = false;
        let verifier = WebPkiClientVerifier::builder_with_provider(trust, provider.clone())
            .with_crls(revocations.lists)
            .enforce_revocation_expiration()
            .build()
            .map_err(|_| "peer_revocation_invalid")?;
        let mut server = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| "peer_tls_unavailable")?
            .with_client_cert_verifier(verifier)
            .with_cert_resolver(signer);
        server.alpn_protocols = vec![ALPN.to_vec()];
        server.send_tls13_tickets = 0;
        server.session_storage = Arc::new(NoServerSessionStorage {});
        server.max_early_data_size = 0;
        Ok(Self {
            reference,
            revocation_sha256: revocations.sha256,
            client: Arc::new(client),
            server: Arc::new(server),
        })
    }

    /// Release only this payload to the independently selected authenticated
    /// peer. This does not dispatch RPC, execute code or access local resources.
    pub fn connect(
        self,
        address: SocketAddrV4,
        server_name: &str,
        payload: &[u8],
        control: &Control<'_>,
    ) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        validate_address(address, false)?;
        validate_payload(payload, control)?;
        let name = ServerName::try_from(server_name.to_owned()).map_err(|_| "peer_name_invalid")?;
        let connection =
            ClientConnection::new(self.client.clone(), name).map_err(|_| "peer_tls_unavailable")?;
        let stream = crate::tcp::connect(
            address,
            control.deadline(),
            &|| control.check(),
            "peer_connect_failed",
        )?;
        self.exchange(
            stream,
            Connection::Client(connection),
            true,
            payload,
            control,
            None,
        )
    }

    fn authenticate_stream(
        &self,
        stream: &mut tls::Stream<'_, '_>,
        control: &Control<'_>,
    ) -> Result<(), &'static str> {
        stream.authenticate(&self.reference.sha256)?;
        exchange_preface(stream, control, &self.reference.preface)
    }

    fn exchange(
        self,
        stream: TcpStream,
        connection: Connection,
        initiator: bool,
        payload: &[u8],
        control: &Control<'_>,
        response: Option<&mut Responder<'_>>,
    ) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        let mut stream = tls::Stream::new(connection, stream, control)?;
        let mut released = false;
        let result = (|| {
            self.authenticate_stream(&mut stream, control)?;
            let received;
            if initiator {
                control.check_release()?;
                released = true;
                send(&mut stream, payload)?;
                received = receive(&mut stream, control.receive_limit)?;
            } else {
                received = receive(&mut stream, control.receive_limit)?;
                control.check_release()?;
                let reply;
                let outgoing = if let Some(response) = response {
                    // Delivery to a domain owner may have effects even when
                    // later serialization or TLS completion fails.
                    released = true;
                    reply = response(&received)?;
                    validate_payload(&reply, control)?;
                    // Recheck after domain work, at actual reply release.
                    // Dispatch may already have effects, so failure is unknown.
                    control.check_release()?;
                    &reply[..]
                } else {
                    payload
                };
                control.check()?;
                released = true;
                send(&mut stream, outgoing)?;
            }
            stream.finish()?;
            Ok(received)
        })();
        // Always attempt explicit socket shutdown, including TLS/protocol errors.
        // Keep the original failure; cancellation cannot wash unknown into denial.
        let closed = stream.close();
        let current = control.check();
        if closed.is_err() {
            return Err(if released {
                "peer_exchange_unknown_cleanup_failed"
            } else {
                "peer_cleanup_failed"
            });
        }
        match result.and_then(|body| closed.and(current).map(|()| body)) {
            Ok(body) => Ok(body),
            Err(_) if released => Err("peer_exchange_unknown"),
            Err(error) => Err(current.err().unwrap_or(error)),
        }
    }
}

/// A single explicitly enabled listener, consumed on its first accepted socket.
pub struct Listener(TcpListener);
impl std::os::fd::AsFd for Listener {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        std::os::fd::AsFd::as_fd(&self.0)
    }
}
impl Listener {
    pub fn bind(address: SocketAddrV4, control: &Control<'_>) -> Result<Self, &'static str> {
        validate_address(address, true)?;
        control.check()?;
        let listener = TcpListener::bind(address).map_err(|_| "peer_listen_failed")?;
        listener
            .set_nonblocking(true)
            .map_err(|_| "peer_listen_failed")?;
        control.check()?;
        Ok(Self(listener))
    }
    pub fn local_addr(&self) -> Result<SocketAddrV4, &'static str> {
        match self.0.local_addr().map_err(|_| "peer_listen_failed")? {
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
        let stream = loop {
            control.check()?;
            match self.0.accept() {
                Ok((stream, _)) => break stream,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    socket::wait_listener(&self.0, control)?;
                }
                Err(_) => return Err("peer_accept_failed"),
            }
        };
        drop(self);
        pairing.exchange(
            stream,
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
        let stream = loop {
            control.check()?;
            match self.0.accept() {
                Ok((stream, _)) => break stream,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    socket::wait_listener(&self.0, control)?
                }
                Err(_) => return Err("peer_accept_failed"),
            }
        };
        let mut response = Some(response);
        let mut once = |request: &[u8]| response.take().ok_or("peer_protocol_rejected")?(request);
        pairing
            .exchange(
                stream,
                Connection::Server(connection),
                false,
                &[],
                control,
                Some(&mut once),
            )
            .map(|_| ())
    }
}

/// Reusable trusted configuration for fresh, independently authenticated
/// queries. It carries no socket, resumption state or cached status.
pub struct Connector {
    pairing: Pairing,
    address: SocketAddrV4,
    name: String,
}
impl Pairing {
    pub fn connector(
        &self,
        reference: Reference,
        address: SocketAddrV4,
        name: &str,
    ) -> Result<Connector, &'static str> {
        validate_address(address, false)?;
        ServerName::try_from(name.to_owned()).map_err(|_| "peer_name_invalid")?;
        Ok(Connector {
            pairing: Pairing {
                reference,
                revocation_sha256: self.revocation_sha256,
                client: Arc::clone(&self.client),
                server: Arc::clone(&self.server),
            },
            address,
            name: name.into(),
        })
    }
}
impl Connector {
    pub fn query(
        &self,
        body: &[u8],
        control: &Control<'_>,
    ) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        let pairing = Pairing {
            reference: Reference {
                sha256: self.pairing.reference.sha256,
                preface: self.pairing.reference.preface.clone(),
            },
            revocation_sha256: self.pairing.revocation_sha256,
            client: Arc::clone(&self.pairing.client),
            server: Arc::clone(&self.pairing.server),
        };
        pairing.connect(self.address, &self.name, body, control)
    }
}

fn validate_payload(payload: &[u8], control: &Control<'_>) -> Result<(), &'static str> {
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err("peer_payload_too_large");
    }
    control.check()
}
/// Validate an explicit endpoint before consuming local secret inputs.
pub fn validate_address(address: SocketAddrV4, listening: bool) -> Result<(), &'static str> {
    let ip: Ipv4Addr = *address.ip();
    if ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_broadcast()
        || !listening && address.port() == 0
    {
        return Err("peer_address_invalid");
    }
    Ok(())
}
fn send(stream: &mut tls::Stream<'_, '_>, payload: &[u8]) -> Result<(), &'static str> {
    let length = (payload.len() as u32).to_be_bytes();
    let mut slices = [IoSlice::new(&length), IoSlice::new(payload)];
    let mut remaining = &mut slices[..];
    while !remaining.is_empty() {
        let count = stream
            .write_vectored(remaining)
            .map_err(|_| "peer_transport_failed")?;
        if count == 0 {
            return Err("peer_transport_failed");
        }
        IoSlice::advance_slices(&mut remaining, count);
    }
    stream.flush().map_err(|_| "peer_transport_failed")
}
fn receive(
    stream: &mut tls::Stream<'_, '_>,
    maximum: usize,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let mut length = [0; 4];
    stream
        .read_exact(&mut length)
        .map_err(|_| "peer_transport_failed")?;
    receive_body(stream, maximum, length)
}

fn receive_body(
    stream: &mut tls::Stream<'_, '_>,
    maximum: usize,
    length: [u8; 4],
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let length = u32::from_be_bytes(length) as usize;
    if length > maximum {
        return Err("peer_payload_too_large");
    }
    let mut body = Zeroizing::new(vec![0; length]);
    stream
        .read_exact(&mut body)
        .map_err(|_| "peer_transport_failed")?;
    Ok(body)
}
