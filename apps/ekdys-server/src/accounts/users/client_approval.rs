//! Certificate admission requests share the current account directory.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ClientCertificateStatus {
    Unregistered,
    Pending(u64),
    Approved(u64),
}

impl UserDirectory {
    pub fn client_certificate_status(
        &mut self,
        session: &mut UserSession,
        fingerprint: &[u8; 32],
        control: &MailControl<'_>,
    ) -> Result<ClientCertificateStatus, &'static str> {
        self.require_current(control)?;
        let active = self.active()?;
        let index = devices::password_session(active, session, control)?;
        let status = active.users[index]
            .devices
            .iter()
            .filter(|device| &device.key == fingerprint)
            .find_map(|device| match device.kind {
                DeviceKind::SigningKey => None,
                DeviceKind::PendingCertificate => {
                    Some(ClientCertificateStatus::Pending(device.generation))
                }
                DeviceKind::ApprovedCertificate => {
                    Some(ClientCertificateStatus::Approved(device.generation))
                }
            });
        self.require_current(control)?;
        Ok(status.unwrap_or(ClientCertificateStatus::Unregistered))
    }

    pub fn prepare_client_certificate_request<'a, 'c>(
        &'a mut self,
        session: &'a mut UserSession,
        fingerprint: [u8; 32],
        control: &'c MailControl<'c>,
    ) -> Result<PreparedDeviceChange<'a, 'c>, &'static str> {
        if fingerprint == [0; 32] {
            return Err("user_device_key_invalid");
        }
        self.require_current(control)?;
        let active = self.active()?;
        let index = devices::password_session(active, session, control)?;
        let user = &active.users[index];
        if user.devices.iter().any(|device| device.key == fingerprint) {
            return Err("user_device_duplicate");
        }
        if user.devices.len() >= DEVICES {
            return Err("user_devices_full");
        }
        if user
            .devices
            .iter()
            .any(|device| device.kind == DeviceKind::PendingCertificate)
        {
            return Err("user_client_approval_already_pending");
        }
        let generation = user
            .device_generation
            .checked_add(1)
            .ok_or("user_device_exhausted")?;
        let mut devices = user.devices.clone();
        devices.push(Device {
            generation,
            key: fingerprint,
            kind: DeviceKind::PendingCertificate,
        });
        devices::prepare(self, session, control, index, generation, devices)
    }

    pub fn require_approved_client(
        &mut self,
        user: &[u8; 16],
        fingerprint: &[u8; 32],
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        self.approved_client(user, fingerprint, control).map(|_| ())
    }

    pub(super) fn approved_client(
        &mut self,
        user: &[u8; 16],
        fingerprint: &[u8; 32],
        control: &MailControl<'_>,
    ) -> Result<Device, &'static str> {
        self.require_current(control)?;
        self.active()?
            .users
            .iter()
            .find(|account| account.id == *user && account.enabled)
            .and_then(|account| {
                account.devices.iter().find(|device| {
                    device.key == *fingerprint && device.kind == DeviceKind::ApprovedCertificate
                })
            })
            .copied()
            .ok_or("user_client_approval_required")
    }
}
