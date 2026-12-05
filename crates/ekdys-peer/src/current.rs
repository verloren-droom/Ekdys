//! Exact, fresh current-state checks. TLS authenticates the independently selected owner.
use crate::{Connector, Control, Pairing, Reference};
use ring::rand::{SecureRandom, SystemRandom};
use std::net::SocketAddrV4;
use zeroize::Zeroizing;

pub const SCOPE: &str = "dev.ekdys.current-state";
const DOMAIN: &[u8] = b"EkdysCurrent\x01";
pub const MAX_BYTES: usize = DOMAIN.len() + 32 + 1 + 104 + 40 + 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Selection {
    pub deployment: [u8; 32],
    pub instance: [u8; 32],
    pub revision: u64,
    pub hash: [u8; 32],
}
impl Selection {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.deployment == [0; 32] || self.instance == [0; 32] || self.hash == [0; 32] {
            return Err("current_selection_invalid");
        }
        Ok(())
    }
    pub fn candidate(&self, revision: u64, hash: [u8; 32]) -> Result<Self, &'static str> {
        self.validate()?;
        if self.revision.checked_add(1) != Some(revision) || hash == [0; 32] || hash == self.hash {
            return Err("current_candidate_invalid");
        }
        Ok(Self {
            revision,
            hash,
            ..*self
        })
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Check,
    Prepare,
    CheckPrepared,
    Complete,
}
pub struct Request {
    bytes: Vec<u8>,
    pub selection: Selection,
    pub candidate: Option<Selection>,
    pub operation: Operation,
}
impl Request {
    pub fn new(
        selection: Selection,
        operation: Operation,
        candidate: Option<Selection>,
    ) -> Result<Self, &'static str> {
        selection.validate()?;
        let mut bytes = DOMAIN.to_vec();
        let mut nonce = [0; 32];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| "current_random_failed")?;
        bytes.extend(nonce);
        bytes.push(match operation {
            Operation::Check => 0,
            Operation::Prepare => 1,
            Operation::CheckPrepared => 2,
            Operation::Complete => 3,
        });
        bytes.extend(selection.deployment);
        bytes.extend(selection.instance);
        bytes.extend(selection.revision.to_be_bytes());
        bytes.extend(selection.hash);
        if let Some(candidate) = candidate {
            if selection.candidate(candidate.revision, candidate.hash)? != candidate
                || operation == Operation::Check
            {
                return Err("current_candidate_invalid");
            }
            bytes.extend(candidate.revision.to_be_bytes());
            bytes.extend(candidate.hash);
        } else if operation != Operation::Check {
            return Err("current_candidate_invalid");
        }
        Ok(Self {
            bytes,
            selection,
            candidate,
            operation,
        })
    }
    pub fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        let base = DOMAIN.len() + 32;
        if !bytes.starts_with(DOMAIN) || ![base + 105, base + 145].contains(&bytes.len()) {
            return Err("current_protocol");
        }
        let operation = match bytes[base] {
            0 => Operation::Check,
            1 => Operation::Prepare,
            2 => Operation::CheckPrepared,
            3 => Operation::Complete,
            _ => return Err("current_protocol"),
        };
        let selection = Selection {
            deployment: bytes[base + 1..base + 33]
                .try_into()
                .expect("checked length"),
            instance: bytes[base + 33..base + 65]
                .try_into()
                .expect("checked length"),
            revision: u64::from_be_bytes(
                bytes[base + 65..base + 73]
                    .try_into()
                    .expect("checked length"),
            ),
            hash: bytes[base + 73..base + 105]
                .try_into()
                .expect("checked length"),
        };
        selection.validate().map_err(|_| "current_protocol")?;
        let candidate = if operation == Operation::Check {
            if bytes.len() != base + 105 {
                return Err("current_protocol");
            }
            None
        } else {
            if bytes.len() != base + 145 {
                return Err("current_protocol");
            }
            Some(
                selection
                    .candidate(
                        u64::from_be_bytes(
                            bytes[base + 105..base + 113]
                                .try_into()
                                .expect("checked length"),
                        ),
                        bytes[base + 113..].try_into().expect("checked length"),
                    )
                    .map_err(|_| "current_protocol")?,
            )
        };
        Ok(Self {
            bytes: bytes.into(),
            operation,
            selection,
            candidate,
        })
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn response(&self, accepted: bool) -> Zeroizing<Vec<u8>> {
        let mut bytes = Zeroizing::new(self.bytes.clone());
        bytes.push(u8::from(accepted));
        bytes
    }
    pub fn verify(self, response: &[u8]) -> Result<(), &'static str> {
        if response.len() != self.bytes.len() + 1 || response[..self.bytes.len()] != self.bytes {
            return Err("current_protocol");
        }
        match response[self.bytes.len()] {
            1 => Ok(()),
            0 => Err("current_rejected"),
            _ => Err("current_protocol"),
        }
    }
}

pub struct Client {
    connector: Connector,
}
impl Client {
    pub fn new(
        pairing: &Pairing,
        address: SocketAddrV4,
        name: &str,
        pin: &str,
    ) -> Result<Self, &'static str> {
        Ok(Self {
            connector: pairing.connector(Reference::new(pin, SCOPE)?, address, name)?,
        })
    }
    pub fn execute(
        &self,
        selection: Selection,
        operation: Operation,
        candidate: Option<Selection>,
        control: &Control<'_>,
    ) -> Result<(), &'static str> {
        control.check_release()?;
        let request = Request::new(selection, operation, candidate)?;
        let response = self
            .connector
            .query(request.bytes(), &control.with_limit(MAX_BYTES))
            .map_err(|_| {
                if matches!(operation, Operation::Prepare | Operation::Complete) {
                    "current_commit_unknown"
                } else {
                    "current_unavailable"
                }
            })?;
        control.check_release().map_err(|_| {
            if matches!(operation, Operation::Prepare | Operation::Complete) {
                "current_commit_unknown"
            } else {
                "current_unavailable"
            }
        })?;
        request.verify(&response).map_err(|code| {
            if code != "current_rejected"
                && matches!(operation, Operation::Prepare | Operation::Complete)
            {
                "current_commit_unknown"
            } else {
                code
            }
        })
    }
}
