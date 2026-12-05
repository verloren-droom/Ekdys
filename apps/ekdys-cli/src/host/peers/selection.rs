//! Immutable trusted transport selection, consumed by the original operation.
//! A selection is neither a plugin grant nor a persistent device identity.
use super::Mode;
use crate::peers::{Control, Listener, Pairing, Reference, validate_address};
use std::net::SocketAddrV4;
use zeroize::Zeroizing;

/// Trusted CLI assembly chooses this before worker execution and consent.
/// Pending/Prepared own the same configuration; plugins cannot construct it.
pub struct Selection {
    pairing: Pairing,
    pub(crate) device: Option<crate::peers::device::DeviceBinding>,
    pub(crate) record: Option<super::record::RecordLease>,
    pub(crate) authority: Option<crate::peers::account::AuthorityClient>,
    pub(super) address: SocketAddrV4,
    name: Option<String>,
}
pub(super) struct Exchanged {
    pub body: Zeroizing<Vec<u8>>,
    pub record: Option<super::record::RecordLease>,
    pub authority: Option<crate::peers::account::AuthorityClient>,
}
impl Selection {
    pub fn connect(
        pairing: Pairing,
        address: SocketAddrV4,
        name: &str,
    ) -> Result<Self, &'static str> {
        validate_address(address, false)?;
        rustls::pki_types::ServerName::try_from(name).map_err(|_| "peer_name_invalid")?;
        Ok(Self {
            pairing,
            device: None,
            record: None,
            authority: None,
            address,
            name: Some(name.to_owned()),
        })
    }
    pub fn listen(pairing: Pairing, address: SocketAddrV4) -> Result<Self, &'static str> {
        validate_address(address, true)?;
        Ok(Self {
            pairing,
            device: None,
            record: None,
            authority: None,
            address,
            name: None,
        })
    }
    pub(crate) fn current(&self) -> Result<(), &'static str> {
        self.record.as_ref().map_or(Ok(()), |r| r.current())
    }
    pub(crate) fn check(&self) -> Result<(), &'static str> {
        self.record.as_ref().map_or(Ok(()), |r| r.check())
    }
    pub fn mode(&self) -> Mode {
        if self.name.is_some() {
            Mode::Connect
        } else {
            Mode::Listen
        }
    }
    /// A selected live account authority is mandatory for this account mode.
    /// A device certificate signature alone cannot bypass directory revocation.
    pub fn account_device(
        mut self,
        device: crate::peers::device::DeviceBinding,
        authority: crate::peers::account::AuthorityClient,
    ) -> Result<Self, &'static str> {
        device.matches(&ekdys_core::encoding::encode_hex(
            self.pairing.peer_sha256(),
        ))?;
        if &device.key != authority.device_key() {
            return Err("peer_account_device_mismatch");
        }
        self.device = Some(device);
        self.authority = Some(authority);
        Ok(self)
    }
    pub(super) fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
    pub(super) fn revocation_sha256(&self) -> &[u8; 32] {
        self.pairing.revocation_sha256()
    }
    pub(super) fn matches(&self, mode: Mode, reference: &Reference) -> bool {
        mode == self.mode() && self.pairing.matches(reference)
    }
    pub(super) fn exchange(
        self,
        body: &[u8],
        control: &Control<'_>,
        ready: impl FnOnce(SocketAddrV4) -> Result<(), &'static str>,
    ) -> Result<Exchanged, &'static str> {
        self.current()?;
        let record = &self.record;
        let stop =
            || control.check().is_err() || record.as_ref().is_some_and(|r| r.check().is_err());
        let stopping = control.with_cancelled(&stop);
        let release = || {
            self.authority
                .as_ref()
                .map_or(Ok(()), |authority| authority.check(control))
        };
        let bounded = stopping.with_release(&release);
        let result = match self.name.as_deref() {
            Some(name) => {
                ready(self.address)?;
                bounded.check()?;
                self.pairing.connect(self.address, name, body, &bounded)
            }
            None => {
                let listener = Listener::bind(self.address, &bounded)?;
                ready(listener.local_addr()?)?;
                bounded.check()?;
                listener.exchange(self.pairing, body, &bounded)
            }
        };
        let current = self.record.as_ref().map_or(Ok(()), |r| r.current());
        let body = result?;
        current.map_err(|_| "peer_exchange_unknown")?;
        if let Some(authority) = &self.authority {
            authority
                .check(control)
                .map_err(|_| "peer_exchange_unknown")?;
        }
        Ok(Exchanged {
            body,
            record: self.record,
            authority: self.authority,
        })
    }
}
