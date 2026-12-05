use crate::private_file::{MAX_CHECKPOINT_BYTES, Target};
use crate::{
    bootstrap::credentials::BootstrapTrust,
    encoding::{encode_hex, parse_hex},
};
use ekdys_core::parse_json;
use serde::Deserialize;
use std::fs::File;

#[derive(Clone, Copy)]
pub(crate) enum ChangeKind {
    Restriction,
    Packages,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Checkpoint {
    Ready {
        root: [u8; 32],
        hash: [u8; 32],
    },
    Pending {
        root: [u8; 32],
        old_hash: [u8; 32],
        new_hash: [u8; 32],
    },
    PackagesPending {
        root: [u8; 32],
        old_hash: [u8; 32],
        new_hash: [u8; 32],
    },
}

#[derive(Deserialize)]
#[serde(tag = "phase", deny_unknown_fields)]
enum StoredCheckpoint {
    #[serde(rename = "ready")]
    Ready { root: String, hash: String },
    #[serde(rename = "pending")]
    Pending {
        root: String,
        #[serde(rename = "oldHash")]
        old_hash: String,
        #[serde(rename = "newHash")]
        new_hash: String,
    },
    #[serde(rename = "packages_pending")]
    PackagesPending {
        root: String,
        #[serde(rename = "oldHash")]
        old_hash: String,
        #[serde(rename = "newHash")]
        new_hash: String,
    },
}

impl Checkpoint {
    pub fn ready(trust: &BootstrapTrust) -> Self {
        Self::Ready {
            root: *trust.root(),
            hash: *trust.configuration_hash(),
        }
    }

    pub fn pending(previous: &BootstrapTrust, proposed: &BootstrapTrust) -> Self {
        Self::Pending {
            root: *previous.root(),
            old_hash: *previous.configuration_hash(),
            new_hash: *proposed.configuration_hash(),
        }
    }

    pub fn pending_change(
        kind: ChangeKind,
        previous: &BootstrapTrust,
        proposed: &BootstrapTrust,
    ) -> Self {
        match kind {
            ChangeKind::Restriction => Self::pending(previous, proposed),
            ChangeKind::Packages => Self::PackagesPending {
                root: *previous.root(),
                old_hash: *previous.configuration_hash(),
                new_hash: *proposed.configuration_hash(),
            },
        }
    }

    pub fn is_pending(&self) -> bool {
        !matches!(self, Self::Ready { .. })
    }

    pub fn read(target: &Target) -> Result<(File, Self), &'static str> {
        let (file, raw) = target.read()?;
        Ok((file, Self::parse(&raw)?))
    }

    fn parse(raw: &str) -> Result<Self, &'static str> {
        if raw.len() > MAX_CHECKPOINT_BYTES {
            return Err("invalid_credential_checkpoint");
        }
        let stored: StoredCheckpoint =
            serde_json::from_value(parse_json(raw).map_err(|_| "invalid_credential_checkpoint")?)
                .map_err(|_| "invalid_credential_checkpoint")?;
        fn decode(value: &str) -> Result<[u8; 32], &'static str> {
            parse_hex(value).ok_or("invalid_credential_checkpoint")
        }
        match stored {
            StoredCheckpoint::Ready { root, hash } => Ok(Self::Ready {
                root: decode(&root)?,
                hash: decode(&hash)?,
            }),
            StoredCheckpoint::Pending {
                root,
                old_hash,
                new_hash,
            } => Ok(Self::Pending {
                root: decode(&root)?,
                old_hash: decode(&old_hash)?,
                new_hash: decode(&new_hash)?,
            }),
            StoredCheckpoint::PackagesPending {
                root,
                old_hash,
                new_hash,
            } => Ok(Self::PackagesPending {
                root: decode(&root)?,
                old_hash: decode(&old_hash)?,
                new_hash: decode(&new_hash)?,
            }),
        }
    }

    pub fn require_ready(&self, trust: &BootstrapTrust) -> Result<(), &'static str> {
        match self {
            Self::Pending { .. } | Self::PackagesPending { .. } => {
                Err("credential_checkpoint_pending")
            }
            Self::Ready { .. } if *self == Self::ready(trust) => Ok(()),
            Self::Ready { .. } => Err("credential_checkpoint_mismatch"),
        }
    }

    pub fn require_pending(
        &self,
        kind: ChangeKind,
        previous: &BootstrapTrust,
        proposed: &BootstrapTrust,
    ) -> Result<(), &'static str> {
        if *self == Self::pending_change(kind, previous, proposed) {
            Ok(())
        } else {
            Err("credential_checkpoint_mismatch")
        }
    }

    pub fn bytes(&self) -> Vec<u8> {
        let value = match self {
            Self::Ready { root, hash } => serde_json::json!({
                "phase":"ready", "root":encode_hex(root), "hash":encode_hex(hash),
            }),
            Self::Pending {
                root,
                old_hash,
                new_hash,
            } => serde_json::json!({
                "phase":"pending", "root":encode_hex(root),
                "oldHash":encode_hex(old_hash), "newHash":encode_hex(new_hash),
            }),
            Self::PackagesPending {
                root,
                old_hash,
                new_hash,
            } => serde_json::json!({
                "phase":"packages_pending", "root":encode_hex(root),
                "oldHash":encode_hex(old_hash), "newHash":encode_hex(new_hash),
            }),
        };
        value.to_string().into_bytes()
    }
}
