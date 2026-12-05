//! Purpose-bound verification mail with explicit TLS 1.3 and SMTP authentication modes.

mod protocol;
mod socket;
mod verification;
pub(in crate::accounts) use verification::SenderVerification;

use ekdys_peer::tcp::is_public_ipv4;

use super::{MailControl, MailMessage, MailTransport, Recipient, SubmissionError};
use rustls::pki_types::{CertificateDer, ServerName, pem::PemObject};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use serde::{Deserialize, Serialize};
use std::{
    net::{Ipv4Addr, SocketAddr, TcpStream},
    sync::Arc,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SmtpMode {
    #[default]
    ImplicitTlsLogin,
    StartTlsOAuth2,
}

impl SmtpMode {
    pub const fn authorization_limit(self) -> usize {
        match self {
            Self::ImplicitTlsLogin => 256,
            Self::StartTlsOAuth2 => 3072,
        }
    }
}

/// Public endpoint selection. The certificate identity and address are selected
/// by the server operator, never learned from mail content or provider replies.
#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SmtpConfiguration {
    version: u8,
    host: String,
    address: Ipv4Addr,
    port: u16,
    #[serde(default)]
    mode: SmtpMode,
}

impl SmtpConfiguration {
    pub fn from_json(input: &[u8]) -> Result<Self, &'static str> {
        if input.len() > 4096 {
            return Err("mail_configuration_invalid");
        }
        let result: Self =
            serde_json::from_slice(input).map_err(|_| "mail_configuration_invalid")?;
        result.validate()?;
        Ok(result)
    }
    pub(super) fn mode(&self) -> SmtpMode {
        self.mode
    }

    pub(super) fn validate(&self) -> Result<(), &'static str> {
        let host = &self.host;
        if self.version != 1
            || self.port == 0
            || host.len() > 253
            || !host.contains('.')
            || !host.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })
            || !is_public_ipv4(self.address)
        {
            return Err("mail_configuration_invalid");
        }
        Ok(())
    }
}

/// SMTP login mailbox is also the envelope/header sender. Aliases and arbitrary
/// From values are deliberately absent. This owner has no Debug/Clone/getters.
pub struct SmtpCredentials {
    mailbox: Recipient,
    authorization: Zeroizing<String>,
}
impl SmtpCredentials {
    pub fn new(
        mailbox: Zeroizing<String>,
        authorization: Zeroizing<String>,
        mode: SmtpMode,
    ) -> Result<Self, &'static str> {
        let mailbox = Recipient::new(mailbox).map_err(|_| "mail_credentials_invalid")?;
        if authorization.is_empty()
            || authorization.len() > mode.authorization_limit()
            || !authorization.bytes().all(|b| (0x21..=0x7e).contains(&b))
        {
            return Err("mail_credentials_invalid");
        }
        Ok(Self {
            mailbox,
            authorization,
        })
    }
}

/// Validated nonsecret settings, reusable across independently supplied secrets.
/// Roots are explicit; this API never installs a root or disables verification.
pub struct SmtpPlan {
    endpoint: SmtpConfiguration,
    tls: Arc<ClientConfig>,
    roots_hash: [u8; 32],
}
impl SmtpPlan {
    pub fn new(endpoint: SmtpConfiguration, roots_pem: &[u8]) -> Result<Self, &'static str> {
        endpoint.validate()?;
        if roots_pem.len() > 65536 {
            return Err("mail_roots_invalid");
        }
        let mut roots = RootCertStore::empty();
        for certificate in CertificateDer::pem_slice_iter(roots_pem) {
            roots
                .add(certificate.map_err(|_| "mail_roots_invalid")?)
                .map_err(|_| "mail_roots_invalid")?;
        }
        if roots.is_empty() {
            return Err("mail_roots_invalid");
        }
        let tls =
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_protocol_versions(&[&rustls::version::TLS13])
                .map_err(|_| "mail_tls_invalid")?
                .with_root_certificates(roots)
                .with_no_client_auth();
        Ok(Self {
            endpoint,
            tls: Arc::new(tls),
            roots_hash: ring::digest::digest(&ring::digest::SHA256, roots_pem)
                .as_ref()
                .try_into()
                .expect("SHA256"),
        })
    }

    pub fn with_credentials(self, credentials: SmtpCredentials) -> SmtpTransport {
        SmtpTransport {
            plan: self,
            sender: Sender::Configured(credentials),
        }
    }

    pub(super) fn awaiting_credentials(self, mailbox: Recipient) -> SmtpTransport {
        SmtpTransport {
            plan: self,
            sender: Sender::Unconfigured(mailbox),
        }
    }
}

enum Sender {
    Configured(SmtpCredentials),
    Unconfigured(Recipient),
}

/// One synchronous, owned connection per message. Account challenge quotas stay
/// with EmailChallenges; provider acceptance is never account activation.
pub struct SmtpTransport {
    plan: SmtpPlan,
    sender: Sender,
}
impl MailTransport for SmtpTransport {
    fn smtp_sender(&self) -> Option<(&str, &SmtpPlan, bool)> {
        let (mailbox, configured) = match &self.sender {
            Sender::Configured(credentials) => (&credentials.mailbox, true),
            Sender::Unconfigured(mailbox) => (mailbox, false),
        };
        Some((mailbox.as_str(), &self.plan, configured))
    }
    fn submit_as(
        &self,
        message: MailMessage<'_>,
        control: &MailControl<'_>,
        credentials: &SmtpCredentials,
    ) -> Result<(), SubmissionError> {
        self.deliver(message, control, credentials)
    }
    fn submit(
        &self,
        message: MailMessage<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), SubmissionError> {
        let Sender::Configured(credentials) = &self.sender else {
            return Err(SubmissionError::Unavailable);
        };
        self.deliver(message, control, credentials)
    }
}
impl SmtpTransport {
    fn deliver(
        &self,
        message: MailMessage<'_>,
        control: &MailControl<'_>,
        credentials: &SmtpCredentials,
    ) -> Result<(), SubmissionError> {
        let bounded = control.until(Instant::now() + Duration::from_secs(15));
        let control = &bounded;
        control.check().map_err(|_| SubmissionError::NotSubmitted)?;
        self.plan
            .exchange(Some(message), control, credentials, &|| Ok(()))
    }
}

impl SmtpPlan {
    fn exchange(
        &self,
        message: Option<MailMessage<'_>>,
        control: &MailControl<'_>,
        credentials: &SmtpCredentials,
        current: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), SubmissionError> {
        control.check().map_err(|_| SubmissionError::NotSubmitted)?;
        let socket = TcpStream::connect_timeout(
            &SocketAddr::from((self.endpoint.address, self.endpoint.port)),
            control
                .deadline()
                .checked_duration_since(std::time::Instant::now())
                .filter(|d| !d.is_zero())
                .ok_or(SubmissionError::NotSubmitted)?,
        )
        .map_err(|_| SubmissionError::Unavailable)?;
        let name = ServerName::try_from(self.endpoint.host.clone())
            .map_err(|_| SubmissionError::NotSubmitted)?;
        let mut socket = socket::Socket::new(socket, control);
        if matches!(self.endpoint.mode, SmtpMode::StartTlsOAuth2) {
            protocol::start_tls(&mut socket).map_err(|_| SubmissionError::NotSubmitted)?;
        }
        let client = ClientConnection::new(self.tls.clone(), name)
            .map_err(|_| SubmissionError::NotSubmitted)?;
        let stream = StreamOwned::new(client, socket);
        protocol::deliver(
            stream,
            self.endpoint.mode,
            credentials,
            message,
            control,
            current,
        )
    }
}

#[cfg(test)]
pub(in crate::accounts) mod tests;
