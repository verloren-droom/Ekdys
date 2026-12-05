//! Device credentials share the selected account directory and its sole writer.
use super::*;
use ring::signature::{ED25519, UnparsedPublicKey};
use std::time::Duration;

const PROOF_TTL: Duration = Duration::from_secs(15);

fn public_key(value: &str) -> Result<[u8; 32], &'static str> {
    parse_hex(value)
        .filter(|k| *k != [0; 32])
        .ok_or("user_device_key_invalid")
}
fn message(
    active: &Active,
    user: [u8; 16],
    device: Device,
    purpose: u8,
) -> Result<Vec<u8>, &'static str> {
    let mut nonce = [0; 32];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| "user_directory_random")?;
    let selection = ekdys_peer::account::DeviceSelection {
        instance: active.authority_instance,
        deployment: active.deployment,
        user,
        generation: device.generation,
        key: device.key,
    };
    Ok(
        ekdys_peer::account::DeviceChallenge::new(&selection, purpose, nonce)?
            .message()
            .to_vec(),
    )
}
fn verify(device: Device, message: &[u8], signature: &[u8; 64]) -> Result<(), &'static str> {
    UnparsedPublicKey::new(&ED25519, device.key)
        .verify(message, signature)
        .map_err(|_| "account_unauthorized")
}
fn before(expires: Instant) -> Result<(), &'static str> {
    if Instant::now() < expires {
        Ok(())
    } else {
        Err("account_session_expired")
    }
}
pub(super) fn password_session(
    active: &Active,
    session: &UserSession,
    control: &MailControl<'_>,
) -> Result<usize, &'static str> {
    check(control)?;
    let user = session.password_user(active)?;
    active
        .users
        .iter()
        .position(|u| u.id == user)
        .ok_or("account_session_revoked")
}

/// Single-use challenge; the private signing key never enters the account owner.
pub struct DeviceLogin<'c> {
    control: &'c MailControl<'c>,
    instance: Arc<()>,
    user: [u8; 16],
    device: Device,
    message: Vec<u8>,
    proof_expires: Instant,
    expires: Instant,
}
impl DeviceLogin<'_> {
    pub fn message(&self) -> &[u8] {
        &self.message
    }
    pub fn authenticate(
        self,
        owner: &mut UserDirectory,
        signature: &[u8; 64],
    ) -> Result<UserSession, &'static str> {
        self.complete(owner, signature, None)
    }
    pub(super) fn remote_message(
        &self,
        selection: &ekdys_peer::account::DeviceSelection,
        binding: &[u8; 32],
    ) -> Result<Vec<u8>, &'static str> {
        if self.user != selection.user
            || self.device.generation != selection.generation
            || self.device.key != selection.key
        {
            return Err("account_unauthorized");
        }
        ekdys_peer::account::session::challenge(selection, &self.message, binding)
    }
    pub(super) fn authenticate_remote(
        self,
        owner: &mut UserDirectory,
        selection: &ekdys_peer::account::DeviceSelection,
        binding: &[u8; 32],
        signature: &[u8; 64],
    ) -> Result<UserSession, &'static str> {
        owner.require_current(self.control)?;
        if owner.active()?.authority_instance != selection.instance
            || owner.active()?.deployment != selection.deployment
        {
            return Err("account_unauthorized");
        }
        let message = self.remote_message(selection, binding)?;
        self.complete(owner, signature, Some(message))
    }
    fn complete(
        self,
        owner: &mut UserDirectory,
        signature: &[u8; 64],
        remote: Option<Vec<u8>>,
    ) -> Result<UserSession, &'static str> {
        let control = self.control;
        owner.require_current(control)?;
        before(self.proof_expires)?;
        let session = UserSession::new(
            self.instance,
            self.user,
            self.expires,
            session::Authentication::Device(self.device),
        );
        session.validate(owner.active()?)?;
        verify(
            self.device,
            remote.as_deref().unwrap_or(&self.message),
            signature,
        )?;
        owner.require_current(control)?;
        before(self.proof_expires)?;
        session.validate(owner.active()?)?;
        Ok(session)
    }
}

/// Exclusive borrows preserve the selected password authority until publication.
pub struct DeviceRegistration<'a, 'c> {
    owner: &'a mut UserDirectory,
    session: &'a mut UserSession,
    control: &'c MailControl<'c>,
    device: Device,
    message: Vec<u8>,
    expires: Instant,
}
impl<'a, 'c> DeviceRegistration<'a, 'c> {
    pub fn message(&self) -> &[u8] {
        &self.message
    }
    pub fn prove(self, signature: &[u8; 64]) -> Result<PreparedDeviceChange<'a, 'c>, &'static str> {
        self.complete(signature, None)
    }
    pub fn remote_message(&self, binding: &[u8; 32]) -> Result<Vec<u8>, &'static str> {
        let active = self.owner.active()?;
        let index = password_session(active, self.session, self.control)?;
        let selected = ekdys_peer::account::DeviceSelection {
            instance: active.authority_instance,
            deployment: active.deployment,
            user: active.users[index].id,
            generation: self.device.generation,
            key: self.device.key,
        };
        ekdys_peer::account::devices::enrollment_message(&selected, &self.message, binding)
    }
    pub fn prove_remote(
        self,
        binding: &[u8; 32],
        signature: &[u8; 64],
    ) -> Result<PreparedDeviceChange<'a, 'c>, &'static str> {
        let message = self.remote_message(binding)?;
        self.complete(signature, Some(message))
    }
    fn complete(
        self,
        signature: &[u8; 64],
        remote: Option<Vec<u8>>,
    ) -> Result<PreparedDeviceChange<'a, 'c>, &'static str> {
        self.owner.require_current(self.control)?;
        before(self.expires)?;
        let index = password_session(self.owner.active()?, self.session, self.control)?;
        verify(
            self.device,
            remote.as_deref().unwrap_or(&self.message),
            signature,
        )?;
        before(self.expires)?;
        let mut devices = self.owner.active()?.users[index].devices.clone();
        devices.push(self.device);
        prepare(
            self.owner,
            self.session,
            self.control,
            index,
            self.device.generation,
            devices,
        )
    }
}

/// Candidate metadata is public selection, never a bearer or current authority.
pub struct PreparedDeviceChange<'a, 'c> {
    owner: &'a mut UserDirectory,
    session: &'a mut UserSession,
    control: &'c MailControl<'c>,
    index: usize,
    counter: u64,
    generation: u64,
    devices: Vec<Device>,
    ciphertext: String,
    candidate: DirectorySelection,
}
impl PreparedDeviceChange<'_, '_> {
    pub fn candidate(&self) -> &DirectorySelection {
        &self.candidate
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn commit(self, confirmed_hash: &str) -> Result<DirectorySelection, &'static str> {
        self.commit_guarded(confirmed_hash, &|| Ok(()))
    }
    pub(super) fn commit_guarded(
        self,
        confirmed_hash: &str,
        current: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<DirectorySelection, &'static str> {
        let result = (|| {
            let expected = parse_hex(confirmed_hash).ok_or("user_directory_confirmation")?;
            if !hash_matches(&self.ciphertext, &expected) {
                return Err("user_directory_confirmation");
            }
            self.owner
                .publish(&self.ciphertext, &self.candidate, &|active| {
                    password_session(active, self.session, self.control)?;
                    current()
                })?;
            let user = &mut self.owner.0.as_mut().expect("retained owner").users[self.index];
            user.device_generation = self.counter;
            user.devices = self.devices;
            Ok(self.candidate)
        })();
        if result.is_err() {
            self.session.close();
        }
        self.owner.retire_on_failure(result)
    }
}
pub(super) fn prepare<'a, 'c>(
    owner: &'a mut UserDirectory,
    session: &'a mut UserSession,
    control: &'c MailControl<'c>,
    index: usize,
    generation: u64,
    devices: Vec<Device>,
) -> Result<PreparedDeviceChange<'a, 'c>, &'static str> {
    let active = owner.active()?;
    password_session(active, session, control)?;
    let revision = active
        .revision
        .checked_add(1)
        .ok_or("user_directory_exhausted")?;
    let ciphertext = active.seal(
        Edit::Devices {
            index,
            generation,
            devices: &devices,
        },
        revision,
    )?;
    if let Err(error) = active.current(&|| password_session(active, session, control).map(|_| ())) {
        session.close();
        return owner.retire_on_failure(Err(error));
    }
    let candidate = DirectorySelection {
        record_hash: record_hash(&ciphertext),
        revision,
    };
    Ok(PreparedDeviceChange {
        owner,
        session,
        control,
        index,
        counter: generation,
        generation,
        devices,
        ciphertext,
        candidate,
    })
}
impl UserDirectory {
    pub fn prepare_device_login<'c>(
        &mut self,
        id: &str,
        generation: u64,
        key: &str,
        started: Instant,
        control: &'c MailControl<'c>,
    ) -> Result<DeviceLogin<'c>, &'static str> {
        self.require_current(control)?;
        let expires = started
            .checked_add(Duration::from_secs(u64::from(
                self.active()?.budget.state.limits.session_lifetime_seconds,
            )))
            .ok_or("account_deadline")?;
        let proof_expires = started.checked_add(PROOF_TTL).ok_or("account_deadline")?;
        if started > Instant::now() {
            return Err("account_session_expired");
        }
        before(proof_expires)?;
        self.login_attempt(control)?;
        let active = self.active()?;
        let id: [u8; 16] = id
            .strip_prefix("user:")
            .and_then(parse_hex)
            .ok_or("account_unauthorized")?;
        let device = Device::signing_key(generation, public_key(key)?);
        if !active
            .users
            .iter()
            .any(|u| u.id == id && u.enabled && u.devices.contains(&device))
        {
            return Err("account_unauthorized");
        }
        let message = message(active, id, device, 2)?;
        let challenge = DeviceLogin {
            control,
            instance: active.instance.clone(),
            user: id,
            device,
            message,
            proof_expires,
            expires,
        };
        self.require_current(control)?;
        before(proof_expires)?;
        Ok(challenge)
    }
    pub fn prepare_device_registration<'a, 'c>(
        &'a mut self,
        session: &'a mut UserSession,
        key: &str,
        control: &'c MailControl<'c>,
    ) -> Result<DeviceRegistration<'a, 'c>, &'static str> {
        let started = Instant::now();
        self.require_current(control)?;
        let active = self.active()?;
        let index = password_session(active, session, control)?;
        let user = &active.users[index];
        let key = public_key(key)?;
        if user.devices.iter().any(|d| d.key == key) {
            return Err("user_device_duplicate");
        }
        if user.devices.len() >= DEVICES {
            return Err("user_devices_full");
        }
        let generation = user
            .device_generation
            .checked_add(1)
            .ok_or("user_device_exhausted")?;
        let device = Device::signing_key(generation, key);
        let message = message(active, user.id, device, 1)?;
        let expires = (started + PROOF_TTL).min(session.expires);
        Ok(DeviceRegistration {
            owner: self,
            session,
            control,
            device,
            message,
            expires,
        })
    }
    pub fn prepare_device_revocation<'a, 'c>(
        &'a mut self,
        session: &'a mut UserSession,
        generation: u64,
        control: &'c MailControl<'c>,
    ) -> Result<PreparedDeviceChange<'a, 'c>, &'static str> {
        self.require_current(control)?;
        let index = password_session(self.active()?, session, control)?;
        let user = &self.active()?.users[index];
        if !user.devices.iter().any(|d| d.generation == generation) {
            return Err("user_device_unknown");
        }
        let devices = user
            .devices
            .iter()
            .copied()
            .filter(|d| d.generation != generation)
            .collect();
        let counter = user.device_generation;
        let mut prepared = prepare(self, session, control, index, counter, devices)?;
        prepared.generation = generation;
        Ok(prepared)
    }
}
