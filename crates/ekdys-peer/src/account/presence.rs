//! Metadata for signed-in devices. A display reference confers no connection rights.
use serde::{Deserialize, Serialize};

pub const COMMAND: u8 = 15;
pub const CONNECTION: u8 = 16;
pub const MAX_DEVICES: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Macos,
    Android,
    Ios,
    Linux,
    Windows,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub id: String,
    pub platform: Platform,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum ConnectionRequest {
    Status,
    Invite { device: String },
    Accept { id: String },
    Close { id: String },
}

impl ConnectionRequest {
    pub fn validate(&self) -> Result<(), &'static str> {
        let id = match self {
            Self::Status => return Ok(()),
            Self::Invite { device } => device,
            Self::Accept { id } | Self::Close { id } => id,
        };
        validate_id(id)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConnectionDirection {
    Incoming,
    Outgoing,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConnectionState {
    Pending,
    Confirmed,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Connection {
    pub id: String,
    pub device: Device,
    pub direction: ConnectionDirection,
    pub state: ConnectionState,
}

impl Connection {
    pub fn validate(&self) -> Result<(), &'static str> {
        validate_id(&self.id)?;
        validate_id(&self.device.id)
    }
}

fn validate_id(id: &str) -> Result<(), &'static str> {
    ekdys_core::encoding::parse_hex::<16>(id)
        .map(|_| ())
        .ok_or("account_connection_invalid")
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Listing {
    pub visible: bool,
    pub devices: Vec<Device>,
    #[serde(
        rename = "connectionStatus",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub connection_status: Option<ConnectionStatus>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionStatus {
    #[serde(deserialize_with = "Option::deserialize")]
    pub connection: Option<Connection>,
}

impl Listing {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.devices.len() > MAX_DEVICES
            || self.devices.iter().enumerate().any(|(i, d)| {
                ekdys_core::encoding::parse_hex::<16>(&d.id).is_none()
                    || self.devices[..i].iter().any(|other| other.id == d.id)
            })
        {
            return Err("account_presence_invalid");
        }
        if let Some(connection) = self
            .connection_status
            .as_ref()
            .and_then(|status| status.connection.as_ref())
        {
            if !self.visible || !self.devices.contains(&connection.device) {
                return Err("account_presence_invalid");
            }
            connection.validate()?;
        }
        Ok(())
    }
}
