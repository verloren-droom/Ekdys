//! Device decisions retain both original authorities until commit.
use super::*;
use crate::accounts::AdministratorSession;

pub struct PreparedUserDeviceChange<'a, 'c> {
    administrator: &'a mut AdministratorSession,
    owner: &'a mut UserDirectory,
    control: &'c MailControl<'c>,
    index: usize,
    devices: Vec<Device>,
    ciphertext: String,
    candidate: DirectorySelection,
    unknown: &'static str,
}
impl AdministratorSession {
    /// None revokes all registered devices; Some selects one exact generation.
    /// Password material, user identity and the monotonic device counter stay.
    pub fn prepare_user_device_revocation<'a, 'c>(
        &'a mut self,
        owner: &'a mut UserDirectory,
        id: &str,
        generation: Option<u64>,
        control: &'c MailControl<'c>,
    ) -> Result<PreparedUserDeviceChange<'a, 'c>, &'static str> {
        self.prepare_user_devices(
            owner,
            id,
            control,
            "user_device_revocation_unknown",
            |_, selected| {
                if selected.devices.is_empty() {
                    return Err("user_device_none_registered");
                }
                if generation.is_some_and(|g| !selected.devices.iter().any(|d| d.generation == g)) {
                    return Err("user_device_unknown");
                }
                Ok(selected
                    .devices
                    .iter()
                    .filter(|d| generation.is_some_and(|g| d.generation != g))
                    .copied()
                    .collect())
            },
        )
    }

    pub fn prepare_client_certificate_decision<'a, 'c>(
        &'a mut self,
        owner: &'a mut UserDirectory,
        id: &str,
        request: (u64, [u8; 32]),
        approve: bool,
        control: &'c MailControl<'c>,
    ) -> Result<PreparedUserDeviceChange<'a, 'c>, &'static str> {
        self.prepare_user_devices(
            owner,
            id,
            control,
            "user_client_approval_unknown",
            |active, selected| {
                let (generation, fingerprint) = request;
                let mut devices = selected.devices.clone();
                let index = devices
                    .iter()
                    .position(|device| {
                        device.generation == generation
                            && device.key == fingerprint
                            && device.kind == DeviceKind::PendingCertificate
                    })
                    .ok_or("user_client_request_not_pending")?;
                if approve {
                    if active
                        .users
                        .iter()
                        .flat_map(|user| &user.devices)
                        .any(|device| {
                            device.key == fingerprint
                                && device.kind == DeviceKind::ApprovedCertificate
                        })
                    {
                        return Err("user_client_certificate_in_use");
                    }
                    devices[index].kind = DeviceKind::ApprovedCertificate;
                } else {
                    devices.remove(index);
                }
                Ok(devices)
            },
        )
    }

    fn prepare_user_devices<'a, 'c>(
        &'a mut self,
        owner: &'a mut UserDirectory,
        id: &str,
        control: &'c MailControl<'c>,
        unknown: &'static str,
        update: impl FnOnce(&Active, &User) -> Result<Vec<Device>, &'static str>,
    ) -> Result<PreparedUserDeviceChange<'a, 'c>, &'static str> {
        owner.require_current(control)?;
        let user: [u8; 16] = id
            .strip_prefix("user:")
            .and_then(parse_hex)
            .ok_or("user_directory_user_invalid")?;
        let (index, devices, ciphertext, revision) =
            self.with_current(&|| check(control), |target, deployment, current| {
                let active = owner.active()?;
                active.require_administrator_target(target, deployment)?;
                active.current(current)?;
                let index = active
                    .users
                    .iter()
                    .position(|u| u.id == user && u.enabled)
                    .ok_or("user_directory_user_invalid")?;
                let selected = &active.users[index];
                let devices = update(active, selected)?;
                let revision = active
                    .revision
                    .checked_add(1)
                    .ok_or("user_directory_exhausted")?;
                let ciphertext = active.seal(
                    Edit::Devices {
                        index,
                        generation: selected.device_generation,
                        devices: &devices,
                    },
                    revision,
                )?;
                active.current(current)?;
                Ok((index, devices, ciphertext, revision))
            })?;
        let candidate = DirectorySelection {
            record_hash: record_hash(&ciphertext),
            revision,
        };
        Ok(PreparedUserDeviceChange {
            administrator: self,
            owner,
            control,
            index,
            devices,
            ciphertext,
            candidate,
            unknown,
        })
    }
}
impl PreparedUserDeviceChange<'_, '_> {
    pub fn candidate(&self) -> &DirectorySelection {
        &self.candidate
    }
    pub fn commit(self, confirmed_hash: &str) -> Result<DirectorySelection, &'static str> {
        let mut published = false;
        let result = (|| {
            if confirmed_hash != self.candidate.record_hash() {
                return Err("user_directory_confirmation");
            }
            self.administrator.with_current(
                &|| check(self.control),
                |_, deployment, current| {
                    if deployment != &self.owner.active()?.deployment {
                        return Err("user_directory_deployment_invalid");
                    }
                    self.owner
                        .publish(&self.ciphertext, &self.candidate, &|_| {
                            check(self.control)?;
                            current()
                        })?;
                    published = true;
                    Ok(())
                },
            )?;
            self.owner.0.as_mut().expect("retained directory").users[self.index].devices =
                self.devices;
            Ok(self.candidate)
        })();
        let result = if published && result.is_err() {
            Err(self.unknown)
        } else {
            result
        };
        self.owner.retire_on_failure(result)
    }
}
