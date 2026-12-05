//! Administrator-only encrypted SMTP settings. No plaintext config or secrets in
//! argv/env. Reuses the private-file transaction, AEAD and current session gate.
use super::{
    MailControl, MailMessage, MailTransport, Recipient, SubmissionError, VerificationMailer,
    budget::{Budget, Clock, MailSnapshot, clock},
    smtp::{SmtpConfiguration, SmtpCredentials, SmtpMode, SmtpPlan, SmtpTransport},
};
use crate::{
    accounts::{
        AdministratorSession, hash_matches, record_hash, registration::RegistrationApprovals,
    },
    current::binding::Binding,
    encoding::{encode_hex, parse_hex},
    private_file::{Role, Target},
};
use ekdys_peer::current::{Client, Selection};
use ekdys_private::envelope::ConfidentialKey;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};
use zeroize::Zeroizing;

const DOMAIN: &[u8] = b"Ekdys SMTP configuration\0\x01";
const PLAIN_BYTES: usize = 4096;
const PAYLOAD_OFFSET: usize = 43;
pub const PAYLOAD_LIMIT: usize = PLAIN_BYTES - PAYLOAD_OFFSET;
const ENVELOPE_BYTES: usize = PLAIN_BYTES + 48;
pub(crate) const CIPHERTEXT_CHARS: usize = ENVELOPE_BYTES * 2;

pub struct MailConfigurationKey(pub(super) ConfidentialKey);
impl MailConfigurationKey {
    pub fn new(bytes: Zeroizing<[u8; 32]>) -> Result<Self, &'static str> {
        let key = ConfidentialKey::new(bytes);
        if key.matches_key(&[0; 32]) {
            return Err("mail_key_invalid");
        }
        Ok(Self(key))
    }
}

/// Administrator-selected ceilings within the fixed storage/work bounds.
/// Capacity, minimum windows and maximum lifetimes remain structural limits.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MailLimits {
    pub sends_per_window: u8,
    pub verifications_per_window: u8,
    pub verifications_per_mailbox: u8,
    pub send_window_seconds: u16,
    pub mailbox_cooldown_seconds: u16,
    pub verification_window_seconds: u16,
    pub challenge_lifetime_seconds: u16,
    pub challenge_attempts: u8,
}
impl Default for MailLimits {
    fn default() -> Self {
        Self {
            sends_per_window: 8,
            verifications_per_window: 64,
            verifications_per_mailbox: 5,
            send_window_seconds: 60,
            mailbox_cooldown_seconds: 300,
            verification_window_seconds: 60,
            challenge_lifetime_seconds: 300,
            challenge_attempts: ekdys_peer::account::email::MAX_CODE_ATTEMPTS,
        }
    }
}
impl MailLimits {
    pub fn validate(self) -> Result<Self, &'static str> {
        if !(1..=8).contains(&self.sends_per_window) {
            return Err("mail_limits_sends_invalid");
        }
        if !(1..=64).contains(&self.verifications_per_window) {
            return Err("mail_limits_verifications_invalid");
        }
        if !(1..=5).contains(&self.verifications_per_mailbox) {
            return Err("mail_limits_mailbox_invalid");
        }
        if !(60..=300).contains(&self.send_window_seconds) {
            return Err("mail_limits_send_window_invalid");
        }
        if !(60..=300).contains(&self.mailbox_cooldown_seconds) {
            return Err("mail_limits_cooldown_invalid");
        }
        if !(60..=300).contains(&self.verification_window_seconds) {
            return Err("mail_limits_verification_window_invalid");
        }
        if !(60..=300).contains(&self.challenge_lifetime_seconds) {
            return Err("mail_limits_lifetime_invalid");
        }
        if !(1..=ekdys_peer::account::email::MAX_CODE_ATTEMPTS).contains(&self.challenge_attempts) {
            return Err("mail_limits_attempts_invalid");
        }
        Ok(self)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    smtp: SmtpConfiguration,
    #[serde(deserialize_with = "secret", serialize_with = "write_secret")]
    mailbox: Zeroizing<String>,
    #[serde(deserialize_with = "secret", serialize_with = "write_secret")]
    authorization: Zeroizing<String>,
    #[serde(default)]
    limits: MailLimits,
}
impl Payload {
    fn encode(&self) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        let mut bytes = Zeroizing::new(vec![0; PAYLOAD_LIMIT]);
        let mut writer = std::io::Cursor::new(bytes.as_mut_slice());
        serde_json::to_writer(&mut writer, self).map_err(|_| "mail_configuration_invalid")?;
        let length = writer.position() as usize;
        bytes.truncate(length);
        Ok(bytes)
    }
}

fn write_secret<S: serde::Serializer>(
    value: &Zeroizing<String>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(value)
}
fn secret<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Zeroizing<String>, D::Error> {
    String::deserialize(de).map(Zeroizing::new)
}
fn transport(payload: &[u8], roots: &[u8]) -> Result<(SmtpTransport, MailLimits), &'static str> {
    if payload.len() > PAYLOAD_LIMIT {
        return Err("mail_configuration_invalid");
    }
    let payload: Payload =
        serde_json::from_slice(payload).map_err(|_| "mail_configuration_invalid")?;
    let limits = payload.limits.validate()?;
    let mode = payload.smtp.mode();
    let plan = SmtpPlan::new(payload.smtp, roots)?;
    let transport = if payload.authorization.is_empty() {
        plan.awaiting_credentials(
            Recipient::new(payload.mailbox).map_err(|_| "mail_credentials_invalid")?,
        )
    } else {
        plan.with_credentials(SmtpCredentials::new(
            payload.mailbox,
            payload.authorization,
            mode,
        )?)
    };
    Ok((transport, limits))
}
// The authenticated domain carries the format version. This byte describes
// lifecycle state; a staged configuration can never be loaded as a sender.
#[derive(Clone, Copy)]
#[repr(u8)]
enum RecordState {
    Active = 1,
    Pending = 2,
}

fn open_record(
    key: &MailConfigurationKey,
    deployment: &[u8; 32],
    ciphertext: &str,
    state: RecordState,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let envelope = parse_hex::<ENVELOPE_BYTES>(ciphertext).ok_or("mail_configuration_invalid")?;
    let mut plain = Zeroizing::new(vec![0; PLAIN_BYTES + 16]);
    key.0
        .open_payload(DOMAIN, deployment, &envelope, &mut plain)
        .map_err(|_| "mail_configuration_integrity")?;
    if plain[0] != state as u8 || u64::from_be_bytes(plain[1..9].try_into().unwrap()) == 0 {
        return Err("mail_configuration_invalid");
    }
    if plain[9..41] == [0; 32] {
        return Err("mail_configuration_invalid");
    }
    let length = usize::from(u16::from_be_bytes(
        plain[41..PAYLOAD_OFFSET].try_into().unwrap(),
    ));
    if length > PAYLOAD_LIMIT
        || plain[PAYLOAD_OFFSET + length..PLAIN_BYTES]
            .iter()
            .any(|b| *b != 0)
    {
        return Err("mail_configuration_invalid");
    }
    Ok(plain)
}
fn open(
    key: &MailConfigurationKey,
    deployment: &[u8; 32],
    ciphertext: &str,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    open_record(key, deployment, ciphertext, RecordState::Active)
}
pub(super) fn stamp(file: &File) -> Result<(u64, u64), &'static str> {
    let m = file
        .metadata()
        .map_err(|_| "mail_configuration_unavailable")?;
    Ok((m.dev(), m.ino()))
}

struct Source {
    file: File,
    hash: [u8; 32],
}
fn current(target: &Target, source: &Source) -> Result<(), &'static str> {
    let (file, bytes) = target.read()?;
    if stamp(&file)? != stamp(&source.file)? || !hash_matches(&bytes, &source.hash) {
        return Err("mail_configuration_changed");
    }
    Ok(())
}

/// A bounded candidate borrows the sole authenticated administrator and original
/// operation check. Keep its public hash independently before confirmation.
pub struct PreparedMailConfiguration<'a> {
    administrator: &'a mut AdministratorSession,
    target: Target,
    path: PathBuf,
    source: Option<Source>,
    ciphertext: String,
    initialization: Option<String>,
    hash: String,
    revision: u64,
    configuration: [u8; 32],
    key: MailConfigurationKey,
    check: &'a dyn Fn() -> Result<(), &'static str>,
}
impl AdministratorSession {
    fn selected_mail_payload(
        &mut self,
        path: &Path,
        expected: &str,
        key: &MailConfigurationKey,
        trusted_roots: &[u8],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Payload, &'static str> {
        self.with_current(check, |admin, deployment, administrator_current| {
            let hash = parse_hex(expected).ok_or("mail_configuration_hash_invalid")?;
            let target = Target::open(path, Role::MailConfiguration)?;
            target.require_separate_directory(&admin.directory)?;
            target.lock()?;
            let (file, bytes) = target.read()?;
            if !hash_matches(&bytes, &hash) {
                return Err("mail_configuration_hash_mismatch");
            }
            let plain = open(key, deployment, &bytes)?;
            let length = usize::from(u16::from_be_bytes(
                plain[41..PAYLOAD_OFFSET].try_into().unwrap(),
            ));
            let encoded = &plain[PAYLOAD_OFFSET..PAYLOAD_OFFSET + length];
            transport(encoded, trusted_roots)?;
            let payload =
                serde_json::from_slice(encoded).map_err(|_| "mail_configuration_invalid")?;
            Budget::open(
                path,
                &target,
                key,
                deployment,
                &plain[9..41].try_into().unwrap(),
            )?;
            administrator_current()?;
            current(&target, &Source { file, hash })?;
            Ok(payload)
        })
    }

    pub fn mail_limits(
        &mut self,
        path: &Path,
        expected: &str,
        key: &MailConfigurationKey,
        trusted_roots: &[u8],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<MailLimits, &'static str> {
        Ok(self
            .selected_mail_payload(path, expected, key, trusted_roots, check)?
            .limits)
    }

    pub fn mail_sender(
        &mut self,
        path: &Path,
        expected: &str,
        key: &MailConfigurationKey,
        trusted_roots: &[u8],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(Zeroizing<String>, SmtpMode), &'static str> {
        let payload = self.selected_mail_payload(path, expected, key, trusted_roots, check)?;
        Ok((payload.mailbox, payload.smtp.mode()))
    }

    /// Change public ceilings, retaining private SMTP settings, logical identity
    /// and used ledger. Publish through the original confirmed candidate.
    pub fn prepare_mail_limits<'a>(
        &'a mut self,
        path: &Path,
        expected: &str,
        key: MailConfigurationKey,
        limits: MailLimits,
        trusted_roots: &[u8],
        check: &'a dyn Fn() -> Result<(), &'static str>,
    ) -> Result<PreparedMailConfiguration<'a>, &'static str> {
        let limits = limits.validate()?;
        let mut payload = self.selected_mail_payload(path, expected, &key, trusted_roots, check)?;
        payload.limits = limits;
        self.prepare_mail_configuration(
            path,
            Some(expected),
            key,
            payload.encode()?,
            trusted_roots,
            check,
        )
    }

    /// Change the SMTP authentication and sender together while keeping the
    /// selected provider, transport policy, and the existing send ledger.
    pub fn prepare_mail_sender<'a>(
        &'a mut self,
        path: &Path,
        expected: &str,
        key: MailConfigurationKey,
        sender: (Zeroizing<String>, Zeroizing<String>),
        trusted_roots: &[u8],
        check: &'a dyn Fn() -> Result<(), &'static str>,
    ) -> Result<PreparedMailConfiguration<'a>, &'static str> {
        let mut payload = self.selected_mail_payload(path, expected, &key, trusted_roots, check)?;
        (payload.mailbox, payload.authorization) = sender;
        self.prepare_mail_configuration(
            path,
            Some(expected),
            key,
            payload.encode()?,
            trusted_roots,
            check,
        )
    }

    /// Resume only the independently selected, never-sendable initialization
    /// record. An active record with a missing budget cannot reset its quota.
    pub fn finish_mail_initialization(
        &mut self,
        path: &Path,
        expected: &str,
        key: MailConfigurationKey,
        trusted_roots: &[u8],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<String, &'static str> {
        let published = std::cell::Cell::new(false);
        let result = self.with_current(check, |admin, deployment, administrator_current| {
            let hash = parse_hex(expected).ok_or("mail_configuration_hash_invalid")?;
            let target = Target::open(path, Role::MailConfiguration)?;
            target.require_separate_directory(&admin.directory)?;
            target.lock()?;
            let (file, bytes) = target.read()?;
            if !hash_matches(&bytes, &hash) {
                return Err("mail_configuration_hash_mismatch");
            }
            let mut plain = open_record(&key, deployment, &bytes, RecordState::Pending)?;
            if u64::from_be_bytes(plain[1..9].try_into().unwrap()) != 1 {
                return Err("mail_budget_initialization_rejected");
            }
            let length = usize::from(u16::from_be_bytes(
                plain[41..PAYLOAD_OFFSET].try_into().unwrap(),
            ));
            drop(transport(
                &plain[PAYLOAD_OFFSET..PAYLOAD_OFFSET + length],
                trusted_roots,
            )?);
            let configuration = plain[9..41].try_into().unwrap();
            let source = Source { file, hash };
            let verify = || {
                administrator_current()?;
                current(&target, &source)
            };
            verify()?;
            if Target::open(&super::budget::path(path)?, Role::MailBudget)?.exists()? {
                let budget = Budget::open(path, &target, &key, deployment, &configuration)?;
                budget.confirm_empty()?;
                budget.current(&verify)?;
            } else {
                // Observation can be lost while creating the first reservation
                // file. Preserve it and the staging record, never clean/retry.
                published.set(true);
                Budget::create(path, &target, &key, deployment, &configuration, &verify)?;
            }
            plain[0] = RecordState::Active as u8;
            let mut envelope = vec![0; ENVELOPE_BYTES];
            key.0
                .seal_payload(DOMAIN, deployment, &mut plain[..PLAIN_BYTES], &mut envelope)
                .map_err(|_| "mail_configuration_protection")?;
            let ciphertext = encode_hex(&envelope);
            published.set(true);
            target.replace_checked(ciphertext.as_bytes(), &verify)?;
            check()?;
            Ok(record_hash(&ciphertext))
        });
        if result.is_err() && published.get() {
            Err(match result.err().unwrap() {
                "account_cleanup_failed"
                | "account_unknown_cleanup_failed"
                | "mail_budget_unknown_cleanup_failed" => {
                    "mail_configuration_unknown_cleanup_failed"
                }
                _ => "mail_configuration_unknown",
            })
        } else {
            result
        }
    }

    /// Only this authenticated type can prepare settings; ordinary registration,
    /// roles, plugin grants and delegated business permissions have no such API.
    pub fn prepare_mail_configuration<'a>(
        &'a mut self,
        path: &Path,
        expected: Option<&str>,
        key: MailConfigurationKey,
        payload: Zeroizing<Vec<u8>>,
        trusted_roots: &[u8],
        check: &'a dyn Fn() -> Result<(), &'static str>,
    ) -> Result<PreparedMailConfiguration<'a>, &'static str> {
        let (target, source, ciphertext, initialization, revision, configuration) = self
            .with_current(check, |admin, deployment, _| {
                check()?;
                // Validate once before any file mutation. Roots remain an independent
                // trusted input; a mail record cannot choose or replace its own CA.
                drop(transport(&payload, trusted_roots)?);
                let target = Target::open(path, Role::MailConfiguration)?;
                target.require_separate_directory(&admin.directory)?;
                target.lock()?;
                let (source, revision, configuration) = if let Some(expected) = expected {
                    let hash = parse_hex(expected).ok_or("mail_configuration_hash_invalid")?;
                    let (file, bytes) = target.read()?;
                    if !hash_matches(&bytes, &hash) {
                        return Err("mail_configuration_hash_mismatch");
                    }
                    let plain = open(&key, deployment, &bytes)?;
                    let length = usize::from(u16::from_be_bytes(
                        plain[41..PAYLOAD_OFFSET].try_into().unwrap(),
                    ));
                    drop(transport(
                        &plain[PAYLOAD_OFFSET..PAYLOAD_OFFSET + length],
                        trusted_roots,
                    )?);
                    let configuration = plain[9..41].try_into().unwrap();
                    Budget::open(path, &target, &key, deployment, &configuration)?;
                    let previous = u64::from_be_bytes(plain[1..9].try_into().unwrap());
                    (
                        Some(Source { file, hash }),
                        previous
                            .checked_add(1)
                            .ok_or("mail_configuration_exhausted")?,
                        configuration,
                    )
                } else {
                    if target.exists()? {
                        return Err("account_exists");
                    }
                    Budget::ensure_missing(path, &target)?;
                    let mut configuration = [0; 32];
                    SystemRandom::new()
                        .fill(&mut configuration)
                        .map_err(|_| "mail_configuration_random")?;
                    if configuration == [0; 32] {
                        return Err("mail_configuration_random");
                    }
                    (None, 1, configuration)
                };
                let mut plain = Zeroizing::new(vec![0; PLAIN_BYTES]);
                plain[0] = RecordState::Active as u8;
                plain[1..9].copy_from_slice(&revision.to_be_bytes());
                plain[9..41].copy_from_slice(&configuration);
                plain[41..PAYLOAD_OFFSET].copy_from_slice(&(payload.len() as u16).to_be_bytes());
                plain[PAYLOAD_OFFSET..PAYLOAD_OFFSET + payload.len()].copy_from_slice(&payload);
                let initialization = if source.is_none() {
                    let mut pending = Zeroizing::new(plain.to_vec());
                    pending[0] = RecordState::Pending as u8; // Never loadable as a sender; explicit completion only.
                    let mut envelope = vec![0; ENVELOPE_BYTES];
                    key.0
                        .seal_payload(DOMAIN, deployment, &mut pending, &mut envelope)
                        .map_err(|_| "mail_configuration_protection")?;
                    Some(encode_hex(&envelope))
                } else {
                    None
                };
                let mut envelope = vec![0; ENVELOPE_BYTES];
                key.0
                    .seal_payload(DOMAIN, deployment, &mut plain, &mut envelope)
                    .map_err(|_| "mail_configuration_protection")?;
                check()?;
                Ok((
                    target,
                    source,
                    encode_hex(&envelope),
                    initialization,
                    revision,
                    configuration,
                ))
            })?;
        let hash = record_hash(&ciphertext);
        Ok(PreparedMailConfiguration {
            administrator: self,
            target,
            path: path.into(),
            source,
            ciphertext,
            initialization,
            hash,
            revision,
            configuration,
            key,
            check,
        })
    }
}
impl PreparedMailConfiguration<'_> {
    pub fn record_hash(&self) -> &str {
        &self.hash
    }
    /// Save independently with the active candidate hash before confirmation.
    /// Only this staging selection can explicitly finish an interrupted create.
    pub fn initialization_hash(&self) -> Option<String> {
        self.initialization.as_deref().map(record_hash)
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn commit(self, confirmation: &str) -> Result<String, &'static str> {
        if confirmation != self.hash {
            return Err("mail_configuration_confirmation");
        }
        let initialization_hash = self.initialization_hash();
        let check = self.check;
        let published = std::cell::Cell::new(false);
        let result =
            self.administrator
                .with_current(check, |_, deployment, administrator_current| {
                    let verify = || {
                        administrator_current()?;
                        if let Some(source) = &self.source {
                            current(&self.target, source)?;
                        }
                        Ok(())
                    };
                    verify()?;
                    if self.source.is_some() {
                        Budget::open(
                            &self.path,
                            &self.target,
                            &self.key,
                            deployment,
                            &self.configuration,
                        )?;
                        self.target
                            .replace_checked(self.ciphertext.as_bytes(), &verify)?;
                    } else {
                        self.target.create_checked(
                            self.initialization
                                .as_ref()
                                .expect("initial candidate")
                                .as_bytes(),
                            &verify,
                        )?;
                    }
                    published.set(true);
                    if self.source.is_none() {
                        let (file, bytes) = self.target.read()?;
                        let staging = Source {
                            file,
                            hash: parse_hex(&record_hash(&bytes)).expect("own hash"),
                        };
                        if record_hash(&bytes)
                            != initialization_hash.as_deref().expect("initial hash")
                        {
                            return Err("mail_configuration_changed");
                        }
                        let verify_published = || {
                            administrator_current()?;
                            current(&self.target, &staging)
                        };
                        Budget::create(
                            &self.path,
                            &self.target,
                            &self.key,
                            deployment,
                            &self.configuration,
                            &verify_published,
                        )?;
                        self.target
                            .replace_checked(self.ciphertext.as_bytes(), &verify_published)?;
                    }
                    check()?;
                    Ok(self.hash.clone())
                });
        if result.is_err() && published.get() {
            Err(match result.err().unwrap() {
                "account_cleanup_failed"
                | "account_unknown_cleanup_failed"
                | "mail_budget_unknown_cleanup_failed" => {
                    "mail_configuration_unknown_cleanup_failed"
                }
                _ => "mail_configuration_unknown",
            })
        } else {
            result
        }
    }
}

/// Runtime uses one independently selected encrypted record. Changes invalidate
/// the old transport on its next send; neither load nor delivery configures it.
pub fn load_mailer(
    path: &Path,
    deployment: &str,
    expected: &str,
    key: MailConfigurationKey,
    trusted_roots: &[u8],
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<VerificationMailer, &'static str> {
    Ok(VerificationMailer::with_transport(load_selected(
        path,
        deployment,
        expected,
        key,
        trusted_roots,
        check,
    )?))
}
/// Trusted deployment assembles and activates this runtime before exposing email workflows.
pub struct ConfiguredMailer(Selected);
impl ConfiguredMailer {
    pub fn open(
        path: &Path,
        deployment: &str,
        expected: &str,
        key: MailConfigurationKey,
        trusted_roots: &[u8],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        load_selected(path, deployment, expected, key, trusted_roots, check).map(Self)
    }
    pub fn current_selection(&self, control: &MailControl<'_>) -> Result<Selection, &'static str> {
        self.0
            .with_budget(control, |budget, _, _, _| budget.selection(self.0.snapshot))
    }
    pub fn bind_current_authority(
        &mut self,
        client: Client,
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        self.current_selection(control)?;
        let runtime = self
            .0
            .runtime
            .get_mut()
            .map_err(|_| "mail_verification_budget_unavailable")?
            .as_mut()
            .ok_or("mail_verification_budget_unavailable")?;
        if runtime.current_authority.is_some() {
            return Err("current_already_bound");
        }
        runtime.current_authority = Some(Binding::new(client));
        self.current_selection(control).map(|_| ())
    }
    pub fn into_managed_mailer(
        mut self,
        approvals: Arc<RegistrationApprovals>,
        roots_path: &Path,
        control: &MailControl<'_>,
    ) -> Result<VerificationMailer, &'static str> {
        self.0
            .with_budget(control, |budget, runtime, directory, check| {
                if runtime.current_authority.is_none() {
                    return Err("current_binding_required");
                }
                let sender = runtime
                    .transport
                    .smtp_sender()
                    .ok_or("registration_mail_sender_unavailable")?;
                approvals.bind_mail_sender(
                    self.0.source.hash,
                    sender,
                    roots_path,
                    directory,
                    &|| budget.current(check),
                )
            })?;
        self.0.approvals = Some(approvals);
        self.into_mailer()
    }

    pub fn into_mailer(mut self) -> Result<VerificationMailer, &'static str> {
        let runtime = self
            .0
            .runtime
            .get_mut()
            .map_err(|_| "mail_verification_budget_unavailable")?
            .as_ref()
            .ok_or("mail_verification_budget_unavailable")?;
        if runtime.current_authority.is_none() {
            return Err("current_binding_required");
        }
        Ok(VerificationMailer::with_transport(self.0))
    }
}

fn load_selected(
    path: &Path,
    deployment: &str,
    expected: &str,
    key: MailConfigurationKey,
    trusted_roots: &[u8],
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<Selected, &'static str> {
    let deployment = parse_hex(deployment).ok_or("account_deployment_invalid")?;
    let hash = parse_hex(expected).ok_or("mail_configuration_hash_invalid")?;
    check()?;
    let target = Target::open(path, Role::MailConfiguration)?;
    target.lock()?;
    let (file, bytes) = target.read()?;
    if !hash_matches(&bytes, &hash) {
        return Err("mail_configuration_hash_mismatch");
    }
    let plain = open(&key, &deployment, &bytes)?;
    let length = usize::from(u16::from_be_bytes(
        plain[41..PAYLOAD_OFFSET].try_into().unwrap(),
    ));
    let (transport, limits) = transport(
        &plain[PAYLOAD_OFFSET..PAYLOAD_OFFSET + length],
        trusted_roots,
    )?;
    let configuration = plain[9..41].try_into().unwrap();
    Budget::open(path, &target, &key, &deployment, &configuration)?;
    let mut instance = [0; 32];
    SystemRandom::new()
        .fill(&mut instance)
        .map_err(|_| "mail_current_random")?;
    if instance == [0; 32] {
        return Err("mail_current_random");
    }
    let selected = Selected {
        snapshot: MailSnapshot {
            deployment,
            instance,
            revision: u64::from_be_bytes(plain[1..9].try_into().expect("fixed revision")),
            hash,
        },
        runtime: std::sync::Mutex::new(Some(Runtime {
            transport: Box::new(transport),
            key,
            current_authority: None,
        })),
        approvals: None,
        deployment,
        configuration,
        limits,
        clock: Clock {
            wall: clock()?,
            started: Instant::now(),
        },
        path: path.into(),
        source: Source { file, hash },
        directory: stamp(&target.directory)?,
    };
    check()?;
    Ok(selected)
}
struct Runtime {
    transport: Box<dyn MailTransport>,
    key: MailConfigurationKey,
    current_authority: Option<Binding>,
}
struct Selected {
    snapshot: MailSnapshot,
    runtime: std::sync::Mutex<Option<Runtime>>,
    approvals: Option<Arc<RegistrationApprovals>>,
    deployment: [u8; 32],
    configuration: [u8; 32],
    limits: MailLimits,
    clock: Clock,
    path: PathBuf,
    source: Source,
    directory: (u64, u64),
}
impl Selected {
    fn open_budget<'a>(
        &self,
        target: &Target,
        runtime: &'a Runtime,
    ) -> Result<Budget<'a>, &'static str> {
        let mut budget = Budget::open(
            &self.path,
            target,
            &runtime.key,
            &self.deployment,
            &self.configuration,
        )?;
        if let Some(binding) = &runtime.current_authority {
            budget.bind(binding, self.snapshot);
        }
        Ok(budget)
    }
    // Both operations borrow the original runtime under its original short
    // directory lease. A challenge never owns or duplicates SMTP credentials.
    fn with_budget<T>(
        &self,
        control: &MailControl<'_>,
        operation: impl FnOnce(
            &mut Budget,
            &Runtime,
            &File,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        let mut owner = self
            .runtime
            .try_lock()
            .map_err(|_| "mail_verification_budget_busy")?;
        let result = (|| {
            let runtime = owner
                .as_ref()
                .ok_or("mail_verification_budget_unavailable")?;
            let target = self.lock_current()?;
            let check = || {
                control.check().map_err(|_| "mail_budget_control")?;
                current(&target, &self.source)
            };
            check()?;
            let mut budget = self.open_budget(&target, runtime)?;
            budget.current(&check)?;
            let result = operation(&mut budget, runtime, &target.directory, &check)?;
            budget.current(&check)?;
            Ok(result)
        })();
        if result
            .as_ref()
            .is_err_and(|e| *e != "mail_verification_limited")
        {
            owner.take();
        }
        result
    }
    fn lock_current(&self) -> Result<Target, &'static str> {
        (|| {
            let target = Target::open(&self.path, Role::MailConfiguration)?;
            target.lock()?;
            if stamp(&target.directory)? != self.directory {
                return Err("mail_configuration_changed");
            }
            current(&target, &self.source)?;
            Ok(target)
        })()
    }
}
impl MailTransport for Selected {
    fn challenge_limits(&self) -> Result<MailLimits, &'static str> {
        Ok(self.limits)
    }

    fn verification_mailbox(
        &self,
        deployment: &[u8; 32],
        recipient: &str,
        control: &MailControl<'_>,
    ) -> Result<Zeroizing<[u8; 32]>, &'static str> {
        if deployment != &self.deployment {
            return Err("account_deployment_mismatch");
        }
        if !super::valid_recipient(recipient) {
            return Err("mail_invalid_recipient");
        }
        self.with_budget(control, |budget, _, _, _| {
            Ok(budget.verification_mailbox(&self.deployment, recipient))
        })
    }
    fn reserve_verification(
        &self,
        mailbox: &[u8; 32],
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        self.with_budget(control, |budget, runtime, _, check| {
            budget.reserve_verification(
                &runtime.key,
                &self.deployment,
                mailbox,
                &self.clock,
                self.limits,
                check,
            )
        })
    }
    fn submit(
        &self,
        message: MailMessage<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), SubmissionError> {
        let mut transport = self
            .runtime
            .try_lock()
            .map_err(|_| SubmissionError::NotSubmitted)?;
        let target = match self.lock_current() {
            Ok(t) => t,
            Err(_) => {
                transport.take();
                return Err(SubmissionError::NotSubmitted);
            }
        };
        control.check().map_err(|_| SubmissionError::NotSubmitted)?;
        let runtime = transport.as_ref().ok_or(SubmissionError::Unavailable)?;
        let check = || {
            control.check().map_err(|_| "mail_budget_control")?;
            current(&target, &self.source)
        };
        let reserved = (|| {
            let mut budget = self.open_budget(&target, runtime)?;
            budget.reserve(
                &runtime.key,
                &self.deployment,
                message.recipient(),
                &self.clock,
                self.limits,
                &check,
            )?;
            Ok::<_, &'static str>(budget)
        })();
        let budget = match reserved {
            Ok(budget) => budget,
            Err(error) => {
                if error != "mail_budget_limited" {
                    transport.take();
                }
                return Err(SubmissionError::NotSubmitted);
            }
        };
        let result = if let Some(approvals) = &self.approvals {
            approvals.with_mail_sender(&self.source.hash, &target.directory, |credentials| {
                if budget.current(&check).is_err() {
                    return Err(SubmissionError::NotSubmitted);
                }
                match credentials {
                    Some(credentials) => {
                        runtime.transport.submit_as(message, control, &credentials)
                    }
                    None => runtime.transport.submit(message, control),
                }
            })
        } else {
            runtime.transport.submit(message, control)
        };
        if budget.current(&check).is_err() {
            transport.take();
            return if result == Err(SubmissionError::NotSubmitted)
                || result == Err(SubmissionError::Unavailable)
            {
                result
            } else {
                Err(SubmissionError::Unknown)
            };
        }
        result
    }
}

#[cfg(test)]
mod tests;
