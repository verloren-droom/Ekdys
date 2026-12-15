//! Public deployment selection and verified transport diagnostics.
pub(crate) mod email;
#[cfg(any(unix, windows))]
pub(crate) mod management;
#[cfg(any(unix, windows))]
pub use management::ManagementClient;
#[cfg(any(unix, windows))]
mod session;

use crate::https;
use ekdys_core::JsonObject;
use ekdys_core::encoding::{encode_hex, parse_hex};
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
use std::{
    net::Ipv4Addr,
    time::{Duration, Instant},
};

/// A caller-owned absolute deadline and local cancellation observation.
pub struct Control<'a> {
    pub(crate) deadline: Instant,
    pub(crate) cancelled: &'a dyn Fn() -> bool,
    pub(crate) traffic: Option<&'a ekdys_peer::Traffic>,
    pub(crate) live: Option<&'a ekdys_peer::account::live::Lifetime>,
}
impl<'a> Control<'a> {
    pub fn new(deadline: Instant, cancelled: &'a dyn Fn() -> bool) -> Self {
        Self {
            deadline,
            cancelled,
            traffic: None,
            live: None,
        }
    }
    pub fn with_traffic(mut self, traffic: &'a ekdys_peer::Traffic) -> Self {
        self.traffic = Some(traffic);
        self
    }
    pub fn for_live(
        lifetime: &'a ekdys_peer::account::live::Lifetime,
        cancelled: &'a dyn Fn() -> bool,
    ) -> Self {
        Self {
            live: Some(lifetime),
            ..Self::new(lifetime.end(), cancelled)
        }
    }
    pub(crate) fn deadline(&self) -> Instant {
        self.live
            .map_or(self.deadline, |lifetime| lifetime.deadline())
    }
    pub fn check(&self) -> Result<(), &'static str> {
        if (self.cancelled)() {
            Err("server_cancelled")
        } else if Instant::now() >= self.deadline() {
            Err("server_deadline_exceeded")
        } else {
            Ok(())
        }
    }
}
impl https::Control for Control<'_> {
    fn deadline(&self) -> Instant {
        self.deadline()
    }
    fn check(&self) -> Result<(), &'static str> {
        self.check()
    }
    fn traffic(&self) -> Option<&ekdys_peer::Traffic> {
        self.traffic
    }
}
pub(crate) fn hash(bytes: &[u8]) -> [u8; 32] {
    digest(&SHA256, bytes).as_ref().try_into().expect("SHA256")
}
pub(crate) fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b))
}

pub const MAX_PROFILE_BYTES: usize = 128 * 1024;
pub const INSPECTION_TIMEOUT: Duration = Duration::from_secs(3);
pub const PROBE_TIMEOUT: Duration = ekdys_peer::EXCHANGE_TIMEOUT;

/// One public profile request, independent of the GUI's local transport.
pub fn public_profile_response(
    bytes: &[u8],
    expected_origin: Option<&str>,
    discover_services: bool,
    control: &Control<'_>,
) -> Result<serde_json::Value, &'static str> {
    if !(1..=MAX_PROFILE_BYTES).contains(&bytes.len())
        || (discover_services && expected_origin.is_none())
    {
        return Err("server_request_invalid");
    }
    control.check()?;
    let selection = ServerProfile::parse_public(bytes)?;
    if expected_origin.is_some_and(|origin| origin != selection.origin()) {
        return Err("server_origin_mismatch");
    }
    control.check()?;
    let mut response = selection.connection_reference();
    if selection.password_selection()?.is_some() {
        response["passwordOnly"] = true.into();
    }
    if selection.administrator_profile() {
        response["administrator"] = true.into();
    }
    if selection.registration_selection()?.is_some() {
        response["registration"] = true.into();
    }
    if discover_services {
        response["services"] = selection.public_services(control)?;
    } else if expected_origin.is_some() {
        selection.check_public_connection(control)?;
    }
    control.check()?;
    response["status"] = "server_profile".into();
    Ok(response)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerProfile {
    id: String,
    origin: String,
    #[serde(default, deserialize_with = "explicit_ipv4")]
    address: Option<Ipv4Addr>,
    certificate: String,
    crl_sha256: String,
    roots: String,
    crls: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account_authority: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account_deployment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account_role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    registration_authority: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    registration_port: Option<String>,
}
impl Drop for ServerProfile {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.id.zeroize();
        self.origin.zeroize();
        self.certificate.zeroize();
        self.crl_sha256.zeroize();
        self.roots.zeroize();
        self.crls.zeroize();
        self.address = None;
    }
}
impl ServerProfile {
    pub fn parse_public(bytes: &[u8]) -> Result<Self, &'static str> {
        let JsonObject(profile) = serde_json::from_slice::<JsonObject<Self>>(bytes)
            .map_err(|_| "server_request_invalid")?;
        profile.validate_public()
    }

    pub fn parse_export(bytes: &[u8]) -> Result<Self, &'static str> {
        if !(1..=MAX_PROFILE_BYTES).contains(&bytes.len()) {
            return Err("server_profile_size");
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields, rename_all = "camelCase")]
        struct SharedProfile {
            format_version: u32,
            account: JsonObject<ServerProfile>,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Export {
            Shared(JsonObject<SharedProfile>),
            Profile(JsonObject<ServerProfile>),
        }
        let profile = match serde_json::from_slice(bytes).map_err(|_| "server_request_invalid")? {
            Export::Shared(JsonObject(SharedProfile {
                format_version: 1,
                account: JsonObject(profile),
            })) => {
                // The typed decode above has already rejected duplicate and
                // unknown fields. Match the shared file's presence rules even
                // for a route explicitly set to null.
                let source: serde_json::Value =
                    serde_json::from_slice(bytes).map_err(|_| "server_request_invalid")?;
                let account = &source["account"];
                if [
                    "account_role",
                    "registration_authority",
                    "registration_port",
                ]
                .iter()
                .any(|key| account.get(key).is_some())
                    || profile.password_selection()?.is_none()
                {
                    return Err("server_profile_invalid");
                }
                profile
            }
            Export::Shared(_) => return Err("server_profile_invalid"),
            Export::Profile(JsonObject(profile)) => profile,
        };
        profile.validate_public()
    }

    fn validate_public(mut self) -> Result<Self, &'static str> {
        if !public_pem(
            &self.roots,
            "-----BEGIN CERTIFICATE-----",
            "-----END CERTIFICATE-----",
        ) {
            return Err("server_roots_invalid");
        }
        if !public_pem(
            &self.crls,
            "-----BEGIN X509 CRL-----",
            "-----END X509 CRL-----",
        ) {
            return Err("server_revocation_invalid");
        }
        if self.address.is_none() {
            let (host, _) = self.endpoint()?;
            self.address = Some(if host == "localhost" {
                Ipv4Addr::LOCALHOST
            } else {
                host.parse().map_err(|_| "server_address_invalid")?
            });
        }
        self.validate()?;
        Ok(self)
    }

    #[cfg(unix)]
    pub(crate) fn account_pairing(
        &self,
        chain: &[u8],
        key: zeroize::Zeroizing<Vec<u8>>,
        scope: &str,
    ) -> Result<(ekdys_peer::Pairing, std::net::SocketAddrV4, &str), &'static str> {
        use ekdys_peer::{Pairing, Reference, Revocations};
        let (name, port) = self.endpoint()?;
        let pairing = Pairing::new(
            Reference::new(&self.certificate, scope)?,
            self.roots.as_bytes(),
            chain,
            key,
            Revocations::new(&self.crl_sha256, self.crls.as_bytes())?,
        )?;
        Ok((
            pairing,
            std::net::SocketAddrV4::new(self.address()?, port),
            name,
        ))
    }

    pub(crate) fn password_client(
        &self,
        live: bool,
    ) -> Result<(ekdys_peer::PasswordClient, std::net::SocketAddrV4, &str), &'static str> {
        use ekdys_peer::{PasswordClient, Revocations};
        let (name, port) = self.endpoint()?;
        let client = PasswordClient::new(
            &self.certificate,
            self.roots.as_bytes(),
            Revocations::new(&self.crl_sha256, self.crls.as_bytes())?,
            live,
        )?;
        Ok((
            client,
            std::net::SocketAddrV4::new(self.address()?, port),
            name,
        ))
    }
    pub fn new(
        id: &str,
        origin: &str,
        address: Ipv4Addr,
        certificate: &str,
        crl_sha256: &str,
        roots: &str,
        crls: &str,
    ) -> Result<Self, &'static str> {
        let profile = Self {
            id: id.into(),
            origin: origin.into(),
            address: Some(address),
            certificate: certificate.into(),
            crl_sha256: crl_sha256.into(),
            roots: roots.into(),
            crls: crls.into(),
            account_authority: None,
            account_deployment: None,
            account_role: None,
            registration_authority: None,
            registration_port: None,
        };
        profile.validate()?;
        Ok(profile)
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn connection_reference(&self) -> serde_json::Value {
        let mut transport = serde_json::json!({
            "origin": self.origin,
            "address": self.address,
            "certificate": self.certificate,
            "crlSha256": self.crl_sha256,
            "rootsSha256": encode_hex(&hash(self.roots.as_bytes())),
        });
        if self.administrator_profile() {
            transport["accountRole"] = "administrator".into();
        }
        if let (Some(authority), Some(deployment)) =
            (&self.account_authority, &self.account_deployment)
        {
            transport["accountAuthority"] = authority.as_str().into();
            transport["accountDeployment"] = deployment.as_str().into();
        }
        if let (Some(authority), Some(port)) =
            (&self.registration_authority, &self.registration_port)
        {
            transport["registrationAuthority"] = authority.as_str().into();
            transport["registrationPort"] = port.as_str().into();
        }
        serde_json::json!({
            "origin": self.origin,
            "connectionSha256": encode_hex(&hash(transport.to_string().as_bytes())),
        })
    }

    // Consume the already validated profile. Only route fields can change, so
    // both digests use the original trust material without reparsing the PKI.
    fn public_services(mut self, control: &Control<'_>) -> Result<serde_json::Value, &'static str> {
        use serde_json::json;
        let services = self.discover_account_services(control)?;
        let mut result = json!({});
        if let Some(route) = services.registration {
            self.registration_authority = Some(route.authority);
            self.registration_port = Some(route.port.to_string());
            let reference = self.connection_reference();
            let mut entry = json!({
                "connectionSha256": reference["connectionSha256"],
                "fields": {
                    "registration_authority": self.registration_authority.take(),
                    "registration_port": self.registration_port.take(),
                },
                "mailConfigured": route.mail_configured,
            });
            if let Some(required) = route.approval_required {
                entry["approvalRequired"] = required.into();
            }
            result["registration"] = entry;
        }
        if let Some(route) = services.administrator {
            self.origin = format!("https://{}:{}", self.endpoint()?.0, route.port);
            self.account_authority = Some(route.authority);
            self.account_role = Some("administrator".into());
            self.validate_address()?;
            result["administrator"] = json!({
                "fields": {
                    "origin": self.origin,
                    "account_authority": self.account_authority,
                    "account_role": self.account_role,
                },
                "connectionSha256": self.connection_reference()["connectionSha256"],
                "selectors": route.selectors,
            });
        }
        Ok(result)
    }

    pub fn password_selection(&self) -> Result<Option<(&str, &str)>, &'static str> {
        if self
            .account_role
            .as_deref()
            .is_some_and(|role| role != "administrator")
        {
            return Err("server_profile_invalid");
        }
        match (
            self.account_authority.as_deref(),
            self.account_deployment.as_deref(),
        ) {
            (None, None) if self.account_role.is_none() => Ok(None),
            (Some(authority), Some(deployment))
                if [authority, deployment]
                    .iter()
                    .all(|value| parse_hex::<32>(value).is_some_and(|bytes| bytes != [0; 32])) =>
            {
                Ok(Some((authority, deployment)))
            }
            _ => Err("server_profile_invalid"),
        }
    }

    pub fn administrator_for(&self, account: &Self) -> bool {
        self.administrator_profile()
            && !account.administrator_profile()
            && self.account_deployment == account.account_deployment
            && self.address == account.address
            && self.certificate == account.certificate
            && self.crl_sha256 == account.crl_sha256
            && self.roots == account.roots
            && self.crls == account.crls
            && matches!((self.endpoint(), account.endpoint()), (Ok((a, _)), Ok((b, _))) if a == b)
    }

    pub fn administrator_profile(&self) -> bool {
        self.account_role.as_deref() == Some("administrator")
    }

    pub fn registration_selection(&self) -> Result<Option<(&str, &str, u16)>, &'static str> {
        match (
            self.registration_authority.as_deref(),
            self.registration_port.as_deref(),
        ) {
            (None, None) => Ok(None),
            (Some(authority), Some(port)) if !self.administrator_profile() => {
                let (_, deployment) = self.password_selection()?.ok_or("server_profile_invalid")?;
                let number = port
                    .parse::<u16>()
                    .ok()
                    .filter(|n| *n != 0 && n.to_string() == port)
                    .ok_or("server_profile_invalid")?;
                if parse_hex::<32>(authority).is_none_or(|value| value == [0; 32]) {
                    return Err("server_profile_invalid");
                }
                Ok(Some((authority, deployment, number)))
            }
            _ => Err("server_profile_invalid"),
        }
    }

    pub(crate) fn management_password_client(
        &self,
    ) -> Result<ekdys_peer::PasswordClient, &'static str> {
        ekdys_peer::PasswordClient::management(
            &self.certificate,
            self.roots.as_bytes(),
            ekdys_peer::Revocations::new(&self.crl_sha256, self.crls.as_bytes())?,
        )
    }

    pub(crate) fn registration_client(&self) -> Result<ekdys_peer::PasswordClient, &'static str> {
        ekdys_peer::PasswordClient::registration(
            &self.certificate,
            self.roots.as_bytes(),
            ekdys_peer::Revocations::new(&self.crl_sha256, self.crls.as_bytes())?,
        )
    }

    pub(crate) fn endpoint(&self) -> Result<(&str, u16), &'static str> {
        let authority = self
            .origin
            .strip_prefix("https://")
            .ok_or("server_origin_invalid")?;
        let (host, port) = match authority.split_once(':') {
            Some((host, port)) => {
                let number = port
                    .parse::<u16>()
                    .ok()
                    .filter(|n| *n != 0 && n.to_string() == port)
                    .ok_or("server_origin_invalid")?;
                (host, number)
            }
            None => (authority, 443),
        };
        if host.is_empty()
            || host.len() > 253
            || host.split('.').any(|label| {
                label.is_empty()
                    || label.len() > 63
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })
        {
            return Err("server_origin_invalid");
        }
        rustls::pki_types::ServerName::try_from(host).map_err(|_| "server_origin_invalid")?;
        Ok((host, port))
    }
    pub(crate) fn address(&self) -> Result<Ipv4Addr, &'static str> {
        self.address.ok_or("server_address_invalid")
    }

    fn validate_address(&self) -> Result<(), &'static str> {
        let address = self.address()?;
        if address.is_unspecified() || address.is_multicast() || address.is_broadcast() {
            return Err("server_address_invalid");
        }
        if self.administrator_profile() && !address.is_loopback() && !address.is_private() {
            return Err("server_address_invalid");
        }
        Ok(())
    }

    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        self.password_selection()?;
        self.registration_selection()?;
        if !identifier(&self.id) || matches!(self.id.as_str(), "default" | "local") {
            return Err("server_id_invalid");
        }
        self.endpoint()?;
        self.validate_address()?;
        if parse_hex::<32>(&self.certificate).is_none_or(|p| p == [0; 32])
            || parse_hex::<32>(&self.crl_sha256).is_none()
        {
            return Err("server_reference_invalid");
        }
        if self.roots.len() > 32768
            || self.crls.len() > 32768
            || encode_hex(&hash(self.crls.as_bytes())) != self.crl_sha256
        {
            return Err("server_revocation_invalid");
        }
        https::configuration(self.roots.as_bytes(), Some(self.crls.as_bytes())).map_err(error)?;
        Ok(())
    }
    #[cfg(unix)]
    pub(crate) fn details(&self) -> serde_json::Value {
        serde_json::json!({"id":self.id,"origin":self.origin,"address":self.address,"certificateSha256":self.certificate,"crlSha256":self.crl_sha256,"rootsSha256":encode_hex(&hash(self.roots.as_bytes()))})
    }
    pub fn check_connection(&self, control: &dyn https::Control) -> Result<(), &'static str> {
        let (host, port) = self.endpoint()?;
        let config = https::configuration(self.roots.as_bytes(), Some(self.crls.as_bytes()))
            .map_err(error)?;
        let expected = parse_hex(&self.certificate).ok_or("server_reference_invalid")?;
        let authority = self
            .origin
            .strip_prefix("https://")
            .expect("validated origin");
        let body = https::get(
            https::Request {
                host,
                authority,
                address: self.address()?,
                port,
                path: "/health",
                max: 256,
                expected: Some(&expected),
            },
            &config,
            control,
        )
        .map_err(error)?;
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Health {
            transport: String,
        }
        if body.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{')
            || !serde_json::from_slice::<Health>(&body).is_ok_and(|h| h.transport == "ready")
        {
            return Err("server_health_invalid");
        }
        Ok(())
    }

    pub fn check_public_connection(&self, control: &Control<'_>) -> Result<(), &'static str> {
        use ekdys_peer::account::{live, password};
        let Some((instance, deployment)) = self.password_selection()? else {
            return self.check_connection(control);
        };
        let instance = parse_hex(instance).ok_or("server_profile_invalid")?;
        let deployment = parse_hex(deployment).ok_or("server_profile_invalid")?;
        let started = std::time::Instant::now();
        let operation = |conversation: &mut ekdys_peer::Conversation<'_, '_>| {
            password::probe(conversation, &instance, &deployment)
        };
        if self.administrator_profile() {
            let (name, port) = self.endpoint()?;
            let address = std::net::SocketAddrV4::new(self.address()?, port);
            let network = ekdys_peer::Control::new(started, control.cancelled)
                .with_deadline(control.deadline);
            self.management_password_client()?
                .converse(address, name, &network, operation)
        } else {
            let lifetime = live::Lifetime::new(started);
            lifetime.cap(control.deadline);
            let network = ekdys_peer::Control::for_live(&lifetime, control.cancelled);
            let (client, address, name) = self.password_client(true)?;
            client.converse(address, name, &network, operation)
        }
    }

    pub fn discover_account_services(
        &self,
        control: &Control<'_>,
    ) -> Result<ekdys_peer::account::services::Services, &'static str> {
        use ekdys_peer::account::{live, services};
        if self.administrator_profile() || self.registration_selection()?.is_some() {
            return Err("server_profile_invalid");
        }
        let (instance, deployment) = self.password_selection()?.ok_or("server_profile_invalid")?;
        let instance = parse_hex(instance).ok_or("server_profile_invalid")?;
        let deployment = parse_hex(deployment).ok_or("server_profile_invalid")?;
        let (client, address, name) = self.password_client(true)?;
        let discover = |include_policy| {
            let lifetime = live::Lifetime::new(std::time::Instant::now());
            lifetime.cap(control.deadline);
            let network = ekdys_peer::Control::for_live(&lifetime, control.cancelled);
            client.converse(address, name, &network, |conversation| {
                services::discover(
                    conversation,
                    &instance,
                    &deployment,
                    address.port(),
                    include_policy,
                )
            })
        };
        // Older listeners close an unrecognized discovery request. A fresh TLS
        // connection can read the original coordinates under the same deadline.
        let services = match discover(true) {
            Err("peer_transport_failed") => discover(false)?,
            result => result?,
        };
        if services
            .registration
            .as_ref()
            .is_some_and(|route| parse_hex::<32>(&route.authority) != Some(instance))
        {
            return Err("account_services_invalid");
        }
        Ok(services)
    }
}

fn explicit_ipv4<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<Ipv4Addr>, D::Error> {
    Ipv4Addr::deserialize(input).map(Some)
}

// Reject extra PEM objects or free text before a public profile can be saved.
fn public_pem(pem: &str, begin: &str, end: &str) -> bool {
    let mut inside = false;
    let mut found = false;
    for line in pem.lines().map(str::trim).filter(|line| !line.is_empty()) {
        match (inside, line) {
            (false, line) if line == begin => inside = true,
            (true, line) if line == end => {
                inside = false;
                found = true;
            }
            (true, line)
                if line.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=')
                }) => {}
            _ => return false,
        }
    }
    found && !inside
}

fn error(error: &'static str) -> &'static str {
    match error {
        "https_roots_invalid" => "server_roots_invalid",
        "https_revocation_invalid" => "server_revocation_invalid",
        "https_certificate_mismatch" => "server_certificate_mismatch",
        "https_connect_failed" => "server_connect_failed",
        "https_tls_failed" => "server_tls_failed",
        "https_download_failed" => "server_response_failed",
        "https_deadline_exceeded" => "server_deadline_exceeded",
        "https_http_invalid"
        | "https_http_rejected"
        | "https_encoding_rejected"
        | "https_download_too_large"
        | "https_request_invalid" => "server_http_rejected",
        other => other,
    }
}
