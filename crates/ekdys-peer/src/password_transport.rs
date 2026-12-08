//! Server-authenticated TLS for explicitly selected password endpoints.
use super::*;

// Negotiate the optional live device directory in the authenticated TLS handshake.
// Earlier endpoints select the original ALPN and continue the same login normally.
pub(super) const LIVE_DIRECTORY_ALPN: &[u8] = b"ekdys-account-devices/1";
pub(super) const LIVE_ATTACHMENTS_ALPN: &[u8] = b"ekdys-account-attachments/1";
pub(super) const LIVE_CONNECTIONS_ALPN: &[u8] = b"ekdys-account-devices/2";

fn live_protocols() -> Vec<Vec<u8>> {
    [
        LIVE_ATTACHMENTS_ALPN,
        LIVE_CONNECTIONS_ALPN,
        LIVE_DIRECTORY_ALPN,
        ALPN,
    ]
    .map(<[u8]>::to_vec)
    .into()
}

pub struct PasswordClient {
    reference: Reference,
    config: Arc<ClientConfig>,
    live: bool,
}

impl PasswordClient {
    pub fn new(
        expected: &str,
        roots: &[u8],
        revocations: Revocations,
        live: bool,
    ) -> Result<Self, &'static str> {
        Self::scoped(expected, roots, revocations, scope(live), live)
    }

    pub fn management(
        expected: &str,
        roots: &[u8],
        revocations: Revocations,
    ) -> Result<Self, &'static str> {
        Self::scoped(
            expected,
            roots,
            revocations,
            crate::account::management::PASSWORD_SCOPE,
            false,
        )
    }

    pub fn registration(
        expected: &str,
        roots: &[u8],
        revocations: Revocations,
    ) -> Result<Self, &'static str> {
        Self::scoped(
            expected,
            roots,
            revocations,
            account::email::REGISTRATION_SCOPE,
            false,
        )
    }

    fn scoped(
        expected: &str,
        roots: &[u8],
        revocations: Revocations,
        scope: &str,
        live: bool,
    ) -> Result<Self, &'static str> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = WebPkiServerVerifier::builder_with_provider(
            Arc::new(roots_from_pem(roots)?),
            provider.clone(),
        )
        .with_crls(revocations.lists)
        .enforce_revocation_expiration()
        .build()
        .map_err(|_| "peer_revocation_invalid")?;
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| "peer_tls_unavailable")?
            .with_webpki_verifier(verifier)
            .with_no_client_auth();
        config.alpn_protocols = if live {
            live_protocols()
        } else {
            vec![ALPN.to_vec()]
        };
        config.resumption = Resumption::disabled();
        config.enable_early_data = false;
        Ok(Self {
            reference: Reference::new(expected, scope)?,
            config: Arc::new(config),
            live,
        })
    }

    pub fn converse<T>(
        &self,
        address: SocketAddrV4,
        name: &str,
        control: &Control<'_>,
        operation: impl FnOnce(&mut Conversation<'_, '_>) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        validate_private(address)?;
        if self.live != control.is_live() {
            return Err("peer_scope_mismatch");
        }
        let name = ServerName::try_from(name.to_owned()).map_err(|_| "peer_name_invalid")?;
        let connection =
            ClientConnection::new(self.config.clone(), name).map_err(|_| "peer_tls_unavailable")?;
        let socket = tcp::connect(
            address,
            control.deadline(),
            &|| control.check(),
            "peer_connect_failed",
        )?;
        if self
            .reference
            .has_scope(crate::account::management::PASSWORD_SCOPE)
            && !address.ip().is_loopback()
            && socket
                .local_addr()
                .map_err(|_| "peer_address_invalid")?
                .ip()
                != std::net::IpAddr::V4(*address.ip())
        {
            return Err("peer_scope_mismatch");
        }
        conversation::run(
            socket,
            Connection::Client(connection),
            control,
            |stream| {
                stream.authenticate(&self.reference.sha256)?;
                exchange_preface(stream, control, &self.reference.preface)
            },
            operation,
        )
    }
}

#[derive(Clone)]
#[cfg(unix)]
pub struct PasswordServer {
    pub(super) config: Arc<ServerConfig>,
    pub(super) source: Ipv4Addr,
    additional_source: Option<Ipv4Addr>,
}

#[cfg(unix)]
impl PasswordServer {
    pub(super) fn new(
        chain: &[u8],
        key: Zeroizing<Vec<u8>>,
        source: Ipv4Addr,
    ) -> Result<Self, &'static str> {
        validate_private(SocketAddrV4::new(source, 1))?;
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let signer = tls_signer(chain, key, &provider)?;
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| "peer_tls_unavailable")?
            .with_no_client_auth()
            .with_cert_resolver(signer);
        config.alpn_protocols = live_protocols();
        config.send_tls13_tickets = 0;
        config.session_storage = Arc::new(NoServerSessionStorage {});
        config.max_early_data_size = 0;
        Ok(Self {
            config: Arc::new(config),
            source,
            additional_source: None,
        })
    }

    /// Admit one additional exact private IPv4 on password and registration transport.
    pub fn with_additional_source(mut self, source: Ipv4Addr) -> Result<Self, &'static str> {
        validate_private(SocketAddrV4::new(source, 1))?;
        if source == self.source
            || self.additional_source.is_some()
            || source.is_loopback() != self.source.is_loopback()
        {
            return Err("peer_source_invalid");
        }
        self.additional_source = Some(source);
        Ok(self)
    }

    pub(super) fn admits_source(&self, remote: std::net::IpAddr) -> bool {
        remote == self.source
            || self
                .additional_source
                .is_some_and(|source| remote == source)
    }

    pub fn converse<T>(
        self,
        listener: &Listener,
        control: &Control<'_>,
        operation: impl FnOnce(&mut Conversation<'_, '_>) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        validate_private(listener.local_addr()?)?;
        let connection =
            ServerConnection::new(self.config.clone()).map_err(|_| "peer_tls_unavailable")?;
        let preface = scope_preface(scope(control.is_live()))?;
        let (socket, _permit) =
            listener.accept_conversation(control, |remote| self.admits_source(remote))?;
        conversation::run(
            socket,
            Connection::Server(connection),
            control,
            |stream| {
                stream.authenticate_server_only()?;
                exchange_preface(stream, control, &preface)
            },
            operation,
        )
    }
}

pub(super) fn validate_private(address: SocketAddrV4) -> Result<(), &'static str> {
    validate_address(address, false)?;
    if !address.ip().is_loopback() && !address.ip().is_private() {
        return Err("peer_address_invalid");
    }
    Ok(())
}

fn scope(live: bool) -> &'static str {
    if live {
        "dev.ekdys.account-live-password-only"
    } else {
        "dev.ekdys.account-password-only"
    }
}
