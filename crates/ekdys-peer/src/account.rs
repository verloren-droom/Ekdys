//! Fresh status from one independently selected live account directory.
//! These public values are neither a login nor a Host capability.
use crate::{Connector, Control, Pairing, Reference};
use ekdys_core::encoding::parse_hex;
use ring::rand::{SecureRandom, SystemRandom};
use std::net::SocketAddrV4;
use zeroize::Zeroizing;
pub mod announcement;
pub mod avatar;
mod device;
pub mod devices;
pub mod email;
pub mod live;
pub mod management;
pub mod media;
pub mod password;
pub mod plugins;
pub mod presence;
pub mod profile;
pub mod registration;
pub mod rotation;
pub mod services;
pub mod session;
pub use device::DeviceChallenge;

/// Serialize directly into the protocol's fixed budget so secret fields never
/// pass through a growing allocation, including on a serialization error.
fn json_frame(
    prefix: &[u8],
    value: &impl serde::Serialize,
    limit: usize,
) -> Result<Zeroizing<Vec<u8>>, serde_json::Error> {
    use std::io::{Cursor, Write};

    let mut frame = Zeroizing::new(vec![0; limit]);
    let mut writer = Cursor::new(frame.as_mut_slice());
    writer.write_all(prefix).map_err(serde_json::Error::io)?;
    serde_json::to_writer(&mut writer, value)?;
    let length = writer.position() as usize;
    frame.truncate(length);
    Ok(frame)
}

/// Exact directory publication selected by a credential-changing workflow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub hash: [u8; 32],
    pub revision: u64,
}
impl Candidate {
    pub fn bytes(&self) -> Result<Vec<u8>, &'static str> {
        if self.hash == [0; 32] || self.revision == 0 {
            return Err("peer_account_candidate_invalid");
        }
        let mut bytes = self.hash.to_vec();
        bytes.extend_from_slice(&self.revision.to_be_bytes());
        Ok(bytes)
    }
    pub fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() != 40 {
            return Err("peer_account_protocol");
        }
        let value = Self {
            hash: bytes[..32].try_into().expect("checked hash"),
            revision: u64::from_be_bytes(bytes[32..].try_into().expect("checked revision")),
        };
        value.bytes()?;
        Ok(value)
    }
}

pub const SCOPE: &str = "dev.ekdys.account-status";
const DOMAIN: &[u8] = b"EkdysDeviceStatus\x01";
pub const SELECTION_BYTES: usize = 120;
const QUERY_BYTES: usize = DOMAIN.len() + 32 + SELECTION_BYTES;

#[derive(Clone, PartialEq, Eq)]
pub struct DeviceSelection {
    pub instance: [u8; 32],
    pub deployment: [u8; 32],
    pub user: [u8; 16],
    pub generation: u64,
    pub key: [u8; 32],
}
impl DeviceSelection {
    pub fn new(
        instance: &str,
        deployment: &str,
        user: &str,
        generation: &str,
        key: &str,
    ) -> Result<Self, &'static str> {
        let invalid = "peer_account_selection_invalid";
        let generation = generation
            .parse::<u64>()
            .ok()
            .filter(|v| *v != 0 && v.to_string() == generation)
            .ok_or(invalid)?;
        Ok(Self {
            instance: parse_hex(instance)
                .filter(|v| *v != [0; 32])
                .ok_or(invalid)?,
            deployment: parse_hex(deployment)
                .filter(|v| *v != [0; 32])
                .ok_or(invalid)?,
            user: user
                .strip_prefix("user:")
                .and_then(parse_hex)
                .filter(|v| *v != [0; 16])
                .ok_or(invalid)?,
            generation,
            key: parse_hex(key).filter(|v| *v != [0; 32]).ok_or(invalid)?,
        })
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.generation == 0
            || self.key == [0; 32]
            || self.user == [0; 16]
            || self.instance == [0; 32]
            || self.deployment == [0; 32]
        {
            return Err("peer_account_selection_invalid");
        }
        Ok(())
    }
    pub fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() != SELECTION_BYTES {
            return Err("peer_account_protocol");
        }
        let selection = Self {
            instance: bytes[..32]
                .try_into()
                .map_err(|_| "peer_account_protocol")?,
            deployment: bytes[32..64]
                .try_into()
                .map_err(|_| "peer_account_protocol")?,
            user: bytes[64..80]
                .try_into()
                .map_err(|_| "peer_account_protocol")?,
            generation: u64::from_be_bytes(
                bytes[80..88]
                    .try_into()
                    .map_err(|_| "peer_account_protocol")?,
            ),
            key: bytes[88..]
                .try_into()
                .map_err(|_| "peer_account_protocol")?,
        };
        selection.validate().map_err(|_| "peer_account_protocol")?;
        Ok(selection)
    }
    pub fn to_bytes(&self) -> Result<Vec<u8>, &'static str> {
        self.validate()?;
        let mut bytes = Vec::with_capacity(SELECTION_BYTES);
        self.encode(&mut bytes);
        Ok(bytes)
    }
    fn encode(&self, bytes: &mut Vec<u8>) {
        bytes.extend_from_slice(&self.instance);
        bytes.extend_from_slice(&self.deployment);
        bytes.extend_from_slice(&self.user);
        bytes.extend_from_slice(&self.generation.to_be_bytes());
        bytes.extend_from_slice(&self.key);
    }
}
pub struct StatusQuery {
    bytes: Vec<u8>,
    selection: DeviceSelection,
}
impl StatusQuery {
    pub fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() != QUERY_BYTES || !bytes.starts_with(DOMAIN) {
            return Err("peer_account_protocol");
        }
        let offset = DOMAIN.len() + 32;
        let selection = DeviceSelection::parse(&bytes[offset..])?;
        Ok(Self {
            bytes: bytes.into(),
            selection,
        })
    }
    pub fn selection(&self) -> &DeviceSelection {
        &self.selection
    }
    pub fn response(&self, active: bool, revision: u64) -> Zeroizing<Vec<u8>> {
        let mut bytes = Zeroizing::new(Vec::with_capacity(QUERY_BYTES + 9));
        bytes.extend_from_slice(&self.bytes);
        bytes.push(u8::from(active));
        bytes.extend_from_slice(&revision.to_be_bytes());
        bytes
    }
}

pub struct AuthorityClient {
    connector: Connector,
    selection: DeviceSelection,
}
impl AuthorityClient {
    /// Shares only already verified TLS material. Authority endpoint, exact pin,
    /// instance and account selection all come from independent trusted input.
    pub fn new(
        pairing: &Pairing,
        address: SocketAddrV4,
        name: &str,
        pin: &str,
        selection: DeviceSelection,
    ) -> Result<Self, &'static str> {
        let connector = pairing.connector(Reference::new(pin, SCOPE)?, address, name)?;
        Ok(Self {
            connector,
            selection,
        })
    }
    pub fn device_key(&self) -> &[u8; 32] {
        &self.selection.key
    }
    pub fn endpoint(&self) -> (SocketAddrV4, &str, &[u8; 32]) {
        (
            self.connector.address,
            &self.connector.name,
            &self.connector.pairing.reference.sha256,
        )
    }
    pub fn selection(&self) -> &DeviceSelection {
        &self.selection
    }
    pub fn check(&self, control: &Control<'_>) -> Result<(), &'static str> {
        control.check()?;
        let mut nonce = [0; 32];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| "peer_random_failed")?;
        let mut query = Vec::with_capacity(QUERY_BYTES);
        query.extend_from_slice(DOMAIN);
        query.extend_from_slice(&nonce);
        self.selection.encode(&mut query);
        let response = self
            .connector
            .query(&query, &control.with_limit(QUERY_BYTES + 9))
            .map_err(|_| "peer_account_unavailable")?;
        control.check()?;
        if response.len() != QUERY_BYTES + 9 || response[..QUERY_BYTES] != query {
            return Err("peer_account_protocol");
        }
        match response[QUERY_BYTES] {
            1 => Ok(()),
            0 => Err("peer_account_revoked"),
            _ => Err("peer_account_protocol"),
        }
    }
}
