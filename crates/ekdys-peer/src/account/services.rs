//! Public service coordinates delegated by the pinned account listener.
use crate::Conversation;
use ekdys_core::{
    JsonObject,
    encoding::{encode_hex, parse_hex},
};
use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};

const DISCOVER: &[u8] = b"Ekdys account services\0\x01";
const DISCOVER_WITH_POLICY: &[u8] = b"Ekdys account services\0\x02";
pub const MAX_BYTES: usize = 1024;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    pub authority: String,
    pub port: u16,
    #[serde(rename = "mailConfigured")]
    pub mail_configured: bool,
    #[serde(
        default,
        rename = "approvalRequired",
        skip_serializing_if = "Option::is_none",
        deserialize_with = "approval_required"
    )]
    pub approval_required: Option<bool>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AdministratorService {
    pub authority: String,
    pub port: u16,
    pub selectors: Vec<String>,
}

/// A same-host routing hint. Password verification belongs to the selected listener.
pub fn administrator_selector(authority: &str, login: &str) -> String {
    let mut hash = Context::new(&SHA256);
    hash.update(b"Ekdys administrator login route\0");
    hash.update(authority.as_bytes());
    hash.update(b"\0");
    if let Some((local, domain)) = login.rsplit_once('@') {
        hash.update(local.as_bytes());
        hash.update(b"@");
        hash.update(domain.to_ascii_lowercase().as_bytes());
    } else {
        hash.update(login.as_bytes());
    }
    encode_hex(hash.finish().as_ref())
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Services {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "service"
    )]
    pub registration: Option<Service>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "service"
    )]
    pub administrator: Option<AdministratorService>,
}

fn approval_required<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<bool>, D::Error> {
    bool::deserialize(input).map(Some)
}

fn service<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    JsonObject::<T>::deserialize(input).map(|JsonObject(service)| Some(service))
}

impl Services {
    pub fn parse(bytes: &[u8], account_port: u16) -> Result<Self, &'static str> {
        if bytes.len() > MAX_BYTES {
            return Err("account_services_invalid");
        }
        let JsonObject(services) = serde_json::from_slice::<JsonObject<Self>>(bytes)
            .map_err(|_| "account_services_invalid")?;
        let endpoints = services
            .registration
            .iter()
            .map(|route| (route.port, &route.authority))
            .chain(
                services
                    .administrator
                    .iter()
                    .map(|route| (route.port, &route.authority)),
            );
        let mut ports = vec![account_port];
        for (port, authority) in endpoints {
            if port == 0
                || ports.contains(&port)
                || parse_hex::<32>(authority).is_none_or(|authority| authority == [0; 32])
            {
                return Err("account_services_invalid");
            }
            ports.push(port);
        }
        if let Some(route) = &services.administrator
            && (!(1..=2).contains(&route.selectors.len())
                || route.selectors.iter().enumerate().any(|(index, selector)| {
                    parse_hex::<32>(selector).is_none()
                        || route.selectors[..index].contains(selector)
                }))
        {
            return Err("account_services_invalid");
        }
        Ok(services)
    }
}

pub fn discover(
    conversation: &mut Conversation<'_, '_>,
    instance: &[u8; 32],
    deployment: &[u8; 32],
    port: u16,
    include_policy: bool,
) -> Result<Services, &'static str> {
    let mut frame = if include_policy {
        DISCOVER_WITH_POLICY
    } else {
        DISCOVER
    }
    .to_vec();
    frame.extend_from_slice(instance);
    frame.extend_from_slice(deployment);
    conversation.send(&frame)?;
    Services::parse(&conversation.receive()?, port)
}

pub fn selection(frame: &[u8]) -> Result<Option<(&[u8; 64], bool)>, &'static str> {
    let selection = if let Some(selection) = frame.strip_prefix(DISCOVER_WITH_POLICY) {
        (selection, true)
    } else if let Some(selection) = frame.strip_prefix(DISCOVER) {
        (selection, false)
    } else {
        return Ok(None);
    };
    let identity = selection.0.try_into().map_err(|_| "account_unauthorized")?;
    Ok(Some((identity, selection.1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn administrator_selector_preserves_local_part_and_binds_the_listener() {
        let authority = "a".repeat(64);
        let expected = "225c4d59c0e3c6bf737c818a0a2ee8d0518eeeb0e381bc27d697c15b8791124e";
        assert_eq!(
            administrator_selector(&authority, "Admin@example.test"),
            expected
        );
        assert_eq!(
            administrator_selector(&authority, "Admin@EXAMPLE.TEST"),
            expected
        );
        assert_ne!(
            administrator_selector(&authority, "admin@example.test"),
            expected
        );
        assert_ne!(
            administrator_selector(&"b".repeat(64), "Admin@example.test"),
            expected
        );
    }
}
