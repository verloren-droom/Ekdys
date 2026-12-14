//! Plugin-owned requests, Host-owned one-use approval, CLI-owned peer transport.
//! Wire data cannot select identity, endpoint, credentials, grant or another app.
#[cfg(unix)]
pub mod record;
mod selection;
pub use selection::Selection;

use crate::peers::{Control, EXCHANGE_TIMEOUT, Reference};
use ekdys_core::{
    CallTicket, Capability, Consent, ConsentRequest, Host, JsonObject, JsonText, MAX_JSON_BYTES,
};
use serde::{Deserialize, Serialize};
use std::{net::SocketAddrV4, time::Instant};
use zeroize::Zeroizing;

/// A stored pairing keeps its original owner's checks through final delivery.
/// Explicit single-use TLS material has no record to watch.
pub(super) trait PairingLease: Send + Sync {
    fn check(&self) -> Result<(), &'static str>;
    fn current(&self) -> Result<(), &'static str>;
}

pub const MAX_PLUGIN_PEER_BYTES: usize = 16384;
#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Connect,
    Listen,
}
impl<'de> Deserialize<'de> for Mode {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match String::deserialize(d)?.as_str() {
            "connect" => Ok(Self::Connect),
            "listen" => Ok(Self::Listen),
            _ => Err(serde::de::Error::custom("mode")),
        }
    }
}
impl Mode {
    pub(super) fn capability(self) -> Capability {
        match self {
            Self::Connect => Capability::PeerConnect,
            Self::Listen => Capability::PeerListen,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    #[serde(deserialize_with = "version")]
    peer_version: u8,
    mode: Mode,
    peer_sha256: String,
    scope: String,
    #[serde(deserialize_with = "payload")]
    payload_hex: Zeroizing<Vec<u8>>,
}
fn version<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    if f64::deserialize(d)? == 1.0 {
        Ok(1)
    } else {
        Err(serde::de::Error::custom("version"))
    }
}
fn payload<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Zeroizing<Vec<u8>>, D::Error> {
    let text = Zeroizing::new(String::deserialize(d)?);
    if text.len() > 2 * MAX_PLUGIN_PEER_BYTES || text.len() % 2 != 0 {
        return Err(serde::de::Error::custom("payload"));
    }
    let mut bytes = Zeroizing::new(vec![0; text.len() / 2]);
    ekdys_core::encoding::decode_hex(&text, &mut bytes)
        .ok_or_else(|| serde::de::Error::custom("payload"))?;
    Ok(bytes)
}
impl Request {
    fn parse(input: &str, selection: &Selection) -> Result<Self, &'static str> {
        if input.len() > MAX_JSON_BYTES {
            return Err("peer_request_invalid");
        }
        let JsonObject(request): JsonObject<Self> =
            serde_json::from_str(input).map_err(|_| "peer_request_invalid")?;
        if request.peer_version != 1 {
            return Err("peer_request_invalid");
        }
        let reference = Reference::new(&request.peer_sha256, &request.scope)?;
        if !selection.matches(request.mode, &reference) {
            return Err("peer_selection_mismatch");
        }
        Ok(request)
    }
}

/// Opaque original request; dropping it neither grants permission nor connects.
pub struct Pending<'a> {
    request: Request,
    selection: Selection,
    consent: ConsentRequest,
    started: Instant,
    cancelled: &'a dyn Fn() -> bool,
}
pub struct Details<'a> {
    pub plugin: &'a str,
    pub purpose: &'a str,
    pub peer_sha256: &'a str,
    pub scope: &'a str,
    pub address: SocketAddrV4,
    pub server_name: Option<&'a str>,
    pub crl_sha256: &'a [u8; 32],
    pub device: Option<crate::peers::device::DeviceDetails>,
    pub account: Option<&'a crate::peers::account::AuthorityClient>,
    pub mode: Mode,
    pub bytes: usize,
    /// Hash of the exact immutable proposed body, for trusted local approval.
    /// This is not a permission token or proof of remote business commitment.
    pub payload_sha256: [u8; 32],
}
impl<'a> Pending<'a> {
    /// The plugin and original start MUST come from trusted execution context.
    /// Even a general grant does not skip approval of this peer/data release.
    pub fn new(
        host: &Host,
        plugin: &str,
        input: &str,
        selection: Selection,
        started: Instant,
        cancelled: &'a dyn Fn() -> bool,
    ) -> Result<Self, &'static str> {
        let control = Control::new(started, cancelled);
        control.check()?;
        selection.current()?;
        let request = Request::parse(input, &selection)?;
        let consent = host
            .request_once(
                plugin,
                request.mode.capability(),
                started + EXCHANGE_TIMEOUT,
            )
            .map_err(|e| e.code())?;
        Ok(Self {
            request,
            selection,
            consent,
            started,
            cancelled,
        })
    }
    pub(super) fn evaluated(
        host: &Host,
        selection: Selection,
        consent: ConsentRequest,
        input: &str,
        started: Instant,
        cancelled: &'a dyn Fn() -> bool,
    ) -> Result<Self, &'static str> {
        Control::new(started, cancelled).check()?;
        selection.current()?;
        let request = Request::parse(input, &selection)?;
        host.inspect_consent(&consent).map_err(|e| e.code())?;
        Ok(Self {
            request,
            selection,
            consent,
            started,
            cancelled,
        })
    }
    pub fn details<'b>(&'b self, host: &'b Host) -> Result<Details<'b>, &'static str> {
        Control::new(self.started, self.cancelled).check()?;
        self.selection.current()?;
        let (plugin, permission) = host.inspect_consent(&self.consent).map_err(|e| e.code())?;
        Ok(Details {
            plugin,
            purpose: &permission.purpose,
            peer_sha256: &self.request.peer_sha256,
            scope: &self.request.scope,
            address: self.selection.address,
            server_name: self.selection.name(),
            crl_sha256: self.selection.revocation_sha256(),
            device: self
                .selection
                .device
                .as_ref()
                .map(crate::peers::device::DeviceBinding::details),
            account: self.selection.authority.as_ref(),
            mode: self.request.mode,
            bytes: self.request.payload_hex.len(),
            payload_sha256: ring::digest::digest(&ring::digest::SHA256, &self.request.payload_hex)
                .as_ref()
                .try_into()
                .expect("SHA256 length"),
        })
    }
    /// Trusted user choice only; the SDK and network cannot call this method.
    pub fn decide(self, host: &mut Host, consent: Consent) -> Result<Prepared<'a>, &'static str> {
        Control::new(self.started, self.cancelled).check()?;
        self.selection.current()?;
        let plugin = host
            .inspect_consent(&self.consent)
            .map_err(|e| e.code())?
            .0
            .to_owned();
        let ticket = host
            .resolve_once(self.consent, consent, self.started + EXCHANGE_TIMEOUT)
            .map_err(|e| e.code())?;
        Ok(Prepared {
            plugin,
            ticket,
            request: self.request,
            selection: self.selection,
            started: self.started,
            cancelled: self.cancelled,
        })
    }
}
/// One approved operation, bound to its exact Host/plugin/revision and payload.
pub struct Prepared<'a> {
    plugin: String,
    ticket: CallTicket,
    request: Request,
    selection: Selection,
    started: Instant,
    cancelled: &'a dyn Fn() -> bool,
}
impl<'a> Prepared<'a> {
    /// Execute only the immutable original selection. No post-consent transport
    /// parameters or pairing replacement are accepted at this boundary.
    pub fn exchange(
        self,
        host: &Host,
        ready: impl FnOnce(SocketAddrV4) -> Result<(), &'static str>,
    ) -> Result<JsonText, &'static str> {
        let (result, completed) = self.exchange_retained(host, ready)?;
        completed.check(host)?;
        Ok(result)
    }
    pub(crate) fn exchange_retained(
        self,
        host: &Host,
        ready: impl FnOnce(SocketAddrV4) -> Result<(), &'static str>,
    ) -> Result<(JsonText, Completed<'a>), &'static str> {
        let check = || {
            Control::new(self.started, self.cancelled).check()?;
            host.validate_call(&self.plugin, &self.ticket, self.request.mode.capability())
                .map_err(|e| e.code())
        };
        check()?;
        let cancelled = || check().is_err();
        let control = Control::new(self.started, &cancelled).with_limit(MAX_PLUGIN_PEER_BYTES);
        let result = self
            .selection
            .exchange(&self.request.payload_hex, &control, ready);
        // Always recheck, preserving an original unknown/error after release.
        let current = check();
        let selection::Exchanged {
            body,
            record,
            authority,
        } = result?;
        current.map_err(|_| "peer_exchange_unknown")?;
        let encoded = Zeroizing::new(ekdys_core::encoding::encode_hex(&body));
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Reply<'a> {
            peer_version: u8,
            mode: Mode,
            peer_sha256: &'a str,
            scope: &'a str,
            payload_hex: &'a str,
        }
        let text = serde_json::to_string(&Reply {
            peer_version: 1,
            mode: self.request.mode,
            peer_sha256: &self.request.peer_sha256,
            scope: &self.request.scope,
            payload_hex: &encoded,
        })
        .map_err(|_| "peer_exchange_unknown")?;
        let reply = JsonText::new(text).map_err(|_| "peer_exchange_unknown")?;
        check().map_err(|_| "peer_exchange_unknown")?;
        if let Some(record) = &record {
            record.current().map_err(|_| "peer_exchange_unknown")?;
        }
        Ok((
            reply,
            Completed {
                plugin: self.plugin,
                ticket: self.ticket,
                capability: self.request.mode.capability(),
                record,
                authority,
                started: self.started,
                cancelled: self.cancelled,
            },
        ))
    }
}

/// Retain original authority through the VM continuation; a valid old reply is
/// insufficient if the package, pairing or local control has since changed.
pub(crate) struct Completed<'a> {
    plugin: String,
    ticket: CallTicket,
    capability: Capability,
    record: Option<Box<dyn PairingLease>>,
    started: Instant,
    cancelled: &'a dyn Fn() -> bool,
    authority: Option<crate::peers::account::AuthorityClient>,
}
impl Completed<'_> {
    pub(crate) fn check(&self, host: &Host) -> Result<(), &'static str> {
        Control::new(self.started, self.cancelled)
            .check()
            .map_err(|_| "peer_exchange_unknown")?;
        host.validate_call(&self.plugin, &self.ticket, self.capability)
            .map_err(|_| "peer_exchange_unknown")?;
        self.record
            .as_ref()
            .map_or(Ok(()), |r| r.current())
            .map_err(|_| "peer_exchange_unknown")?;
        self.authority
            .as_ref()
            .map_or(Ok(()), |authority| {
                authority.check(&Control::new(self.started, self.cancelled))
            })
            .map_err(|_| "peer_exchange_unknown")
    }
}
