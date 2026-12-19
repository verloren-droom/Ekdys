//! Deployment-scoped approvals shared by the mailbox and management listeners.
use super::mail::{
    MailPurpose, Recipient, SubmissionError,
    smtp::{SenderVerification, SmtpCredentials, SmtpMode, SmtpPlan},
    valid_recipient,
};
use crate::private_file::{Role, Target};
use ekdys_core::encoding::{decode_hex, encode_hex, parse_hex};
use ekdys_peer::account::email::LIFETIME;
use ekdys_peer::account::registration::{Change, MailSender, MailTemplate, Platform, Status};
use ekdys_private::envelope::ConfidentialKey;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::File,
    os::unix::fs::MetadataExt,
    path::Path,
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

const DOMAIN: &[u8] = b"Ekdys registration approvals\0\x01";
const OVERHEAD: usize = 48;
const MAX_BYTES: usize = 48 * 1024;
const PAGE: usize = 8;
const CAPACITY: usize = 64;
const WEEK: u64 = 7 * 24 * 60 * 60;
pub(crate) const CIPHERTEXT_CHARS: usize = (MAX_BYTES + OVERHEAD) * 2;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RegistrationAction {
    Apply,
    SendCode,
}

type Check<'a> = &'a dyn Fn() -> Result<(), &'static str>;

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Decision {
    Pending,
    Approved,
    Rejected,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Application {
    id: String,
    directory: [u8; 32],
    certificate: [u8; 32],
    #[serde(
        serialize_with = "serialize_mailbox",
        deserialize_with = "deserialize_mailbox"
    )]
    mailbox: Zeroizing<String>,
    platform: Option<Platform>,
    submitted: u64,
    decision: Decision,
    delivery_until: Option<u64>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u8,
    required: bool,
    applications: Vec<Application>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    mail_domains: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mail_template: Option<SavedTemplate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mail_sender: Option<SavedSender>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedSender {
    revision: u32,
    selection: [u8; 32],
    mode: SmtpMode,
    #[serde(default)]
    verification: Option<SenderVerification>,
    default_mailbox: String,
    default_configured: bool,
    sender: Option<MailSender>,
}

impl SavedSender {
    fn configured(&self) -> bool {
        self.default_configured || self.sender.is_some()
    }

    fn receipt(&self) -> Value {
        json!({
            "state": "mail-sender",
            "revision": self.revision,
            "mailbox": self.sender.as_ref().map_or(self.default_mailbox.as_str(), |sender| &sender.mailbox),
            "mode": self.mode,
            "configured": self.configured(),
        })
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedTemplate {
    revision: u32,
    template: Option<MailTemplate>,
}

impl Snapshot {
    fn accepts_mailbox(&self, mailbox: &str) -> bool {
        self.mail_domains.is_empty()
            || mailbox.split_once('@').is_some_and(|(_, domain)| {
                self.mail_domains
                    .iter()
                    .any(|entry| entry.eq_ignore_ascii_case(domain))
            })
    }

    fn require_mailbox(&self, mailbox: &str) -> Result<(), &'static str> {
        self.accepts_mailbox(mailbox)
            .then_some(())
            .ok_or("user_mail_domain_rejected")
    }

    fn mail_domains_receipt(&self) -> Value {
        json!({"state":"mail-domains", "domains":self.mail_domains})
    }

    fn pending(&self, time: u64) -> impl Iterator<Item = &Application> {
        self.applications
            .iter()
            .filter(move |request| request.decision == Decision::Pending && retained(request, time))
    }

    fn pending_page(&self, time: u64, after: Option<&str>) -> Value {
        let mut page = super::page::FirstPage::<_, _, PAGE>::new();
        for request in self.pending(time) {
            let id = request.id.as_str();
            if after.is_none_or(|cursor| id > cursor) {
                page.insert(id, request);
            }
        }
        let more = page.has_more();
        let applications: Vec<_> = page
            .rows()
            .map(|(id, request)| {
                json!({
                    "id":id,"mailbox":request.mailbox.as_str(),"platform":request.platform,
                    "submitted":request.submitted,
                })
            })
            .collect();
        let next = more.then(|| &applications[PAGE - 1]["id"]);
        json!({"state":"listed","required":self.required,"applications":applications,"next":next})
    }

    fn template(&self) -> Option<&MailTemplate> {
        self.mail_template.as_ref()?.template.as_ref()
    }

    fn template_revision(&self) -> u32 {
        self.mail_template
            .as_ref()
            .map_or(0, |saved| saved.revision)
    }

    fn template_receipt(&self) -> Value {
        let (subject, body) = MailPurpose::Registration.template();
        let default = json!({"subject":subject,"body":body});
        let template = self
            .template()
            .map_or_else(|| default.clone(), |value| json!(value));
        json!({
            "state":"mail-template","revision":self.template_revision(),
            "custom":self.template().is_some(),"template":template,"default":default,
        })
    }
}

fn serialize_mailbox<S: serde::Serializer>(
    mailbox: &str,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(mailbox)
}

fn deserialize_mailbox<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Zeroizing<String>, D::Error> {
    String::deserialize(deserializer).map(Zeroizing::new)
}

pub struct RegistrationApprovals {
    target: Mutex<Target>,
    key: ConfidentialKey,
    deployment: [u8; 32],
}

impl RegistrationApprovals {
    pub(super) fn public_policy(&self) -> Result<(bool, bool), &'static str> {
        let snapshot = self.read()?;
        let configured = snapshot
            .mail_sender
            .as_ref()
            .is_some_and(SavedSender::configured);
        Ok((snapshot.required, configured))
    }

    fn select(
        path: &Path,
        deployment: &str,
        key: Zeroizing<[u8; 32]>,
    ) -> Result<Self, &'static str> {
        let deployment = parse_hex(deployment)
            .filter(|id| *id != [0; 32])
            .ok_or("registration_approvals_invalid")?;
        let key = ConfidentialKey::new(key);
        if key.matches_key(&[0; 32]) {
            return Err("registration_approvals_invalid");
        }
        Ok(Self {
            target: Mutex::new(Target::open(path, Role::RegistrationApprovals)?),
            key,
            deployment,
        })
    }

    pub fn initialize(
        path: &Path,
        deployment: &str,
        key: Zeroizing<[u8; 32]>,
    ) -> Result<(), &'static str> {
        let store = Self::select(path, deployment, key)?;
        let sealed = store.seal(&Snapshot {
            version: 1,
            required: true,
            applications: Vec::new(),
            mail_domains: Vec::new(),
            mail_template: None,
            mail_sender: None,
        })?;
        let target = store.target()?;
        target.lock()?;
        let result = target.create(sealed.as_bytes());
        target.release().and(result)
    }

    pub fn open(
        path: &Path,
        deployment: &str,
        key: Zeroizing<[u8; 32]>,
    ) -> Result<Self, &'static str> {
        let store = Self::select(path, deployment, key)?;
        store.read()?;
        Ok(store)
    }

    pub(super) fn require_mailbox(&self, mailbox: &str) -> Result<(), &'static str> {
        self.read()?.require_mailbox(mailbox)
    }

    pub(super) fn with_allowed_mailbox<T>(
        &self,
        mailbox: &str,
        held_directory: &File,
        publish: impl FnOnce() -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        self.with_directory_lease(Some(held_directory), |target| {
            self.read_target(target)?.require_mailbox(mailbox)?;
            publish()
        })
    }

    pub(super) fn submit(
        &self,
        directory: [u8; 32],
        certificate: [u8; 32],
        mailbox: &str,
        (platform, action): (Option<Platform>, RegistrationAction),
        held_directory: Option<&File>,
        current: Check<'_>,
    ) -> Result<(Decision, Option<MailTemplate>), &'static str> {
        if directory == [0; 32] || certificate == [0; 32] {
            return Err("user_registration_rejected");
        }
        let mailbox = canonical_mailbox(mailbox)?;
        self.update_with_directory(current, held_directory, |snapshot, time| {
            if !snapshot.accepts_mailbox(&mailbox) {
                return Ok(((Decision::Rejected, None), false));
            }
            if let Some(request) = snapshot.applications.iter_mut().find(|request| {
                request.directory == directory && request.mailbox.as_str() == mailbox.as_str()
            }) {
                if request.certificate != certificate {
                    return Ok(((Decision::Rejected, None), false));
                }
                if request.decision != Decision::Approved || action == RegistrationAction::Apply {
                    return Ok(((request.decision, None), false));
                }
                if request.delivery_until.is_some_and(|until| time < until) {
                    return Err("user_registration_verification_active");
                }
                request.delivery_until = Some(delivery_deadline(time)?);
                return Ok(((Decision::Approved, snapshot.template().cloned()), true));
            }
            if !snapshot.required && action == RegistrationAction::Apply {
                return Ok(((Decision::Approved, None), false));
            }
            if snapshot.applications.len() >= CAPACITY {
                return Err("user_registration_rejected");
            }
            let mut id = [0; 16];
            SystemRandom::new()
                .fill(&mut id)
                .map_err(|_| "account_random")?;
            let id = encode_hex(&id);
            if !valid_id(&id) || snapshot.applications.iter().any(|request| request.id == id) {
                return Err("account_random");
            }
            let decision = if snapshot.required {
                Decision::Pending
            } else {
                Decision::Approved
            };
            let delivery_until = (!snapshot.required)
                .then(|| delivery_deadline(time))
                .transpose()?;
            snapshot.applications.push(Application {
                id,
                directory,
                certificate,
                mailbox,
                platform,
                submitted: time,
                decision,
                delivery_until,
            });
            let template = if decision == Decision::Approved {
                snapshot.template().cloned()
            } else {
                None
            };
            Ok(((decision, template), true))
        })
    }

    pub(super) fn status(
        &self,
        directory: [u8; 32],
        certificate: [u8; 32],
        mailbox: &str,
        held_directory: Option<&File>,
        current: Check<'_>,
    ) -> Result<Status, &'static str> {
        let mailbox = canonical_mailbox(mailbox)?;
        let time = now()?;
        let snapshot =
            self.with_directory_lease(held_directory, |target| self.read_target(target))?;
        if !snapshot.accepts_mailbox(&mailbox) {
            current()?;
            return Ok(Status::Rejected);
        }
        let decision = snapshot
            .applications
            .iter()
            .find(|request| {
                request.directory == directory
                    && request.certificate == certificate
                    && request.mailbox.as_str() == mailbox.as_str()
                    && retained(request, time)
            })
            .map(|request| request.decision);
        current()?;
        Ok(match decision {
            None => Status::NotSubmitted,
            Some(Decision::Pending) => Status::PendingApproval,
            Some(Decision::Approved) => Status::Approved,
            Some(Decision::Rejected) => Status::Rejected,
        })
    }

    pub fn change(&self, change: Change, current: Check<'_>) -> Result<Value, &'static str> {
        self.change_checked(change, current, SenderVerification::verify)
    }

    #[cfg(test)]
    pub(super) fn change_with_test_verification(
        &self,
        change: Change,
        current: Check<'_>,
    ) -> Result<Value, &'static str> {
        self.change_checked(change, current, |_, _, _| true)
    }

    fn change_checked(
        &self,
        change: Change,
        current: Check<'_>,
        verify: impl FnOnce(&SenderVerification, &SmtpCredentials, Check<'_>) -> bool,
    ) -> Result<Value, &'static str> {
        change.validate()?;
        let verified_selection = if let Change::SetMailSender {
            revision,
            ref sender,
        } = change
        {
            current()?;
            let Some(settings) = self.read()?.mail_sender else {
                return Ok(sender_unavailable());
            };
            if settings.revision != revision {
                return Ok(json!({"state":"rejected","code":"registration_mail_sender_changed"}));
            }
            let Some(route) = settings.verification else {
                return Ok(sender_unavailable());
            };
            let Ok(credentials) = SmtpCredentials::new(
                Zeroizing::new(sender.mailbox.clone()),
                sender.authorization.clone(),
                settings.mode,
            ) else {
                return Ok(json!({"state":"rejected","code":"registration_mail_sender_invalid"}));
            };
            current()?;
            if !verify(&route, &credentials, current) {
                current()?;
                return Ok(
                    json!({"state":"rejected","code":"registration_mail_sender_unverified"}),
                );
            }
            current()?;
            Some((settings.selection, route))
        } else {
            None
        };
        if matches!(change, Change::GetPendingCount) {
            current()?;
            let snapshot = self.with_directory_lease(None, |target| self.read_target(target))?;
            let count = snapshot.pending(now()?).count();
            current()?;
            return Ok(json!({"state":"pending-count","pending":count}));
        }
        if matches!(change, Change::GetPolicy) {
            current()?;
            let required = self.read()?.required;
            current()?;
            return Ok(json!({"state":"configured","required":required}));
        }
        if matches!(change, Change::GetMailDomains) {
            current()?;
            let receipt = self.read()?.mail_domains_receipt();
            current()?;
            return Ok(receipt);
        }
        if matches!(change, Change::GetMailTemplate) {
            current()?;
            let snapshot = self.read()?;
            current()?;
            return Ok(snapshot.template_receipt());
        }
        if matches!(change, Change::GetMailSender) {
            current()?;
            let snapshot = self.read()?;
            current()?;
            return Ok(snapshot
                .mail_sender
                .as_ref()
                .map_or_else(sender_unavailable, SavedSender::receipt));
        }
        if let Change::List { after } = change {
            current()?;
            let snapshot = self.with_directory_lease(None, |target| self.read_target(target))?;
            let page = snapshot.pending_page(now()?, after.as_deref());
            current()?;
            return Ok(page);
        }
        self.update(current, |snapshot, _| match change {
            Change::Require { required } => {
                let changed = snapshot.required != required;
                snapshot.required = required;
                Ok((json!({"state":"configured","required":required}), changed))
            }
            Change::SetMailDomains { mut domains } => {
                ekdys_peer::account::registration::normalize_mail_domains(&mut domains)?;
                let changed = snapshot.mail_domains != domains;
                snapshot.mail_domains = domains;
                Ok((snapshot.mail_domains_receipt(), changed))
            }
            Change::Decide { id, approved } => {
                let Some(request) = snapshot
                    .applications
                    .iter_mut()
                    .find(|request| request.id == id && request.decision == Decision::Pending)
                else {
                    return Ok((
                        json!({"state":"rejected","code":"registration_request_missing"}),
                        false,
                    ));
                };
                request.decision = if approved {
                    Decision::Approved
                } else {
                    Decision::Rejected
                };
                Ok((json!({"state":"decided","id":id,"approved":approved}), true))
            }
            Change::SetMailTemplate { revision, template } => {
                if snapshot.template_revision() != revision {
                    return Ok((
                        json!({"state":"rejected","code":"registration_mail_template_changed"}),
                        false,
                    ));
                }
                let changed = snapshot.template() != template.as_ref();
                if changed {
                    let revision = revision
                        .checked_add(1)
                        .ok_or("registration_mail_template_exhausted")?;
                    snapshot.mail_template = Some(SavedTemplate { revision, template });
                }
                Ok((snapshot.template_receipt(), changed))
            }
            Change::SetMailSender { revision, sender } => {
                let Some(settings) = &mut snapshot.mail_sender else {
                    return Ok((sender_unavailable(), false));
                };
                if settings.revision != revision
                    || verified_selection.as_ref().is_none_or(|(hash, route)| {
                        settings.selection != *hash || settings.verification.as_ref() != Some(route)
                    })
                {
                    return Ok((
                        json!({"state":"rejected","code":"registration_mail_sender_changed"}),
                        false,
                    ));
                }
                if settings.sender.as_ref() == Some(&sender) {
                    return Ok((settings.receipt(), false));
                }
                settings.revision = revision
                    .checked_add(1)
                    .ok_or("registration_mail_sender_exhausted")?;
                settings.sender = Some(sender);
                Ok((settings.receipt(), true))
            }
            Change::GetPolicy
            | Change::GetPendingCount
            | Change::GetMailDomains
            | Change::List { .. }
            | Change::GetMailTemplate
            | Change::GetMailSender => {
                unreachable!("reads handled above")
            }
        })
    }

    pub(super) fn bind_mail_sender(
        &self,
        selection: [u8; 32],
        (mailbox, plan, default_configured): (&str, &SmtpPlan, bool),
        roots_path: &Path,
        directory: &File,
        current: Check<'_>,
    ) -> Result<(), &'static str> {
        let (mode, verification) = plan.verification(roots_path);
        if !roots_path.is_absolute() || selection == [0; 32] || !valid_recipient(mailbox) {
            return Err("registration_mail_sender_invalid");
        }
        self.update_with_directory(current, Some(directory), |snapshot, _| {
            if let Some(settings) = snapshot.mail_sender.as_mut()
                && settings.selection == selection
            {
                if settings.verification.as_ref() == Some(&verification) {
                    return Ok(((), false));
                }
                settings.revision = settings
                    .revision
                    .checked_add(1)
                    .ok_or("registration_mail_sender_exhausted")?;
                if !settings
                    .verification
                    .as_ref()
                    .is_some_and(|old| old.same_relay(&verification))
                {
                    settings.sender = None;
                }
                settings.verification = Some(verification);
                return Ok(((), true));
            }
            let revision = snapshot
                .mail_sender
                .as_ref()
                .map_or(0, |settings| settings.revision)
                .checked_add(1)
                .ok_or("registration_mail_sender_exhausted")?;
            snapshot.mail_sender = Some(SavedSender {
                revision,
                selection,
                verification: Some(verification),
                default_mailbox: mailbox.to_owned(),
                default_configured,
                mode,
                sender: None,
            });
            Ok(((), true))
        })
    }

    pub(super) fn with_mail_sender(
        &self,
        selection: &[u8; 32],
        directory: &File,
        submit: impl FnOnce(Option<SmtpCredentials>) -> Result<(), SubmissionError>,
    ) -> Result<(), SubmissionError> {
        let target = self.target().map_err(|_| SubmissionError::NotSubmitted)?;
        let lock = Self::needs_lease(&target, Some(directory))
            .map_err(|_| SubmissionError::NotSubmitted)?;
        if lock {
            target.lock().map_err(|_| SubmissionError::NotSubmitted)?;
        }
        let credentials = (|| {
            let settings = self
                .read_target(&target)?
                .mail_sender
                .filter(|settings| &settings.selection == selection)
                .ok_or("registration_mail_sender_changed")?;
            settings
                .sender
                .map(|sender| {
                    SmtpCredentials::new(
                        Zeroizing::new(sender.mailbox),
                        sender.authorization,
                        settings.mode,
                    )
                })
                .transpose()
        })();
        let result = match credentials {
            Ok(credentials) => submit(credentials),
            Err(_) => Err(SubmissionError::NotSubmitted),
        };
        if lock && target.release().is_err() && result.is_ok() {
            return Err(SubmissionError::Unknown);
        }
        result
    }

    fn update<T>(
        &self,
        current: Check<'_>,
        edit: impl FnOnce(&mut Snapshot, u64) -> Result<(T, bool), &'static str>,
    ) -> Result<T, &'static str> {
        self.update_with_directory(current, None, edit)
    }

    fn update_with_directory<T>(
        &self,
        current: Check<'_>,
        directory: Option<&File>,
        edit: impl FnOnce(&mut Snapshot, u64) -> Result<(T, bool), &'static str>,
    ) -> Result<T, &'static str> {
        self.with_directory_lease(directory, |target| {
            current()?;
            let mut snapshot = self.read_target(target)?;
            let time = now()?;
            let before = snapshot.applications.len();
            snapshot
                .applications
                .retain(|request| retained(request, time));
            let (value, edited) = edit(&mut snapshot, time)?;
            let changed = edited || snapshot.applications.len() != before;
            if changed {
                target.replace_checked(self.seal(&snapshot)?.as_bytes(), current)?;
            }
            current().map_err(|_| {
                if changed {
                    "registration_approval_unknown"
                } else {
                    "registration_approval_cancelled"
                }
            })?;
            Ok(value)
        })
    }

    fn with_directory_lease<T>(
        &self,
        directory: Option<&File>,
        operation: impl FnOnce(&Target) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        let target = self.target()?;
        let lock = Self::needs_lease(&target, directory)?;
        if lock {
            target.lock()?;
        }
        let result = operation(&target);
        if lock {
            target
                .release()
                .map_err(|_| "registration_approval_unknown_cleanup_failed")?;
        }
        result
    }

    fn read(&self) -> Result<Snapshot, &'static str> {
        self.read_target(&*self.target()?)
    }

    fn target(&self) -> Result<MutexGuard<'_, Target>, &'static str> {
        self.target.try_lock().map_err(|_| "account_busy")
    }

    fn needs_lease(target: &Target, held_directory: Option<&File>) -> Result<bool, &'static str> {
        let Some(held) = held_directory else {
            return Ok(true);
        };
        let metadata = |file: &File| {
            file.metadata()
                .map(|m| (m.dev(), m.ino()))
                .map_err(|_| "registration_approvals_invalid")
        };
        Ok(metadata(&target.directory)? != metadata(held)?)
    }

    fn read_target(&self, target: &Target) -> Result<Snapshot, &'static str> {
        let invalid = "registration_approvals_invalid";
        let (_, body) = target.read()?;
        let length = body.len() / 2;
        if length <= OVERHEAD || body.len() != length * 2 || length > MAX_BYTES + OVERHEAD {
            return Err(invalid);
        }
        let mut ciphertext = vec![0; length];
        decode_hex(&body, &mut ciphertext).ok_or(invalid)?;
        let mut plaintext = Zeroizing::new(vec![0; length - 32]);
        let body = self
            .key
            .open_payload(DOMAIN, &self.deployment, &ciphertext, &mut plaintext)
            .map_err(|_| invalid)?;
        let ekdys_core::JsonObject(snapshot): ekdys_core::JsonObject<Snapshot> =
            serde_json::from_slice(body).map_err(|_| invalid)?;
        let mut ids = BTreeSet::new();
        let mut recipients = BTreeSet::new();
        let mut canonical_domains = snapshot.mail_domains.clone();
        if ekdys_peer::account::registration::normalize_mail_domains(&mut canonical_domains)
            .is_err()
            || canonical_domains != snapshot.mail_domains
            || snapshot.version != 1
            || snapshot.mail_template.as_ref().is_some_and(|saved| {
                saved.revision == 0
                    || saved
                        .template
                        .as_ref()
                        .is_some_and(|template| template.validate().is_err())
            })
            || snapshot.applications.len() > CAPACITY
            || snapshot.mail_sender.as_ref().is_some_and(|settings| {
                settings.revision == 0
                    || settings.selection == [0; 32]
                    || !valid_recipient(&settings.default_mailbox)
                    || settings.sender.as_ref().is_some_and(|sender| {
                        sender.validate().is_err()
                            || sender.authorization.len() > settings.mode.authorization_limit()
                    })
            })
            || snapshot.applications.iter().any(|request| {
                !valid_id(&request.id)
                    || !ids.insert(&request.id)
                    || !valid_recipient(&request.mailbox)
                    || !recipients.insert((request.directory, request.mailbox.as_str()))
                    || request.directory == [0; 32]
                    || request.certificate == [0; 32]
                    || request.submitted == 0
                    || request.delivery_until.is_some_and(|until| {
                        request.decision != Decision::Approved || until <= request.submitted
                    })
            })
        {
            return Err(invalid);
        }
        Ok(snapshot)
    }

    fn seal(&self, snapshot: &Snapshot) -> Result<String, &'static str> {
        let invalid = "registration_approvals_invalid";
        let mut body = Zeroizing::new(serde_json::to_vec(snapshot).map_err(|_| invalid)?);
        if body.len() > MAX_BYTES {
            return Err(invalid);
        }
        let mut ciphertext = vec![0; body.len() + OVERHEAD];
        self.key
            .seal_payload(DOMAIN, &self.deployment, &mut body, &mut ciphertext)
            .map_err(|_| invalid)?;
        Ok(encode_hex(&ciphertext))
    }
}

fn sender_unavailable() -> Value {
    json!({"state": "rejected", "code": "registration_mail_sender_unavailable"})
}

fn valid_id(id: &str) -> bool {
    parse_hex::<16>(id).is_some_and(|bytes| bytes != [0; 16])
}

fn canonical_mailbox(mailbox: &str) -> Result<Zeroizing<String>, &'static str> {
    let mut recipient = Recipient::new(Zeroizing::new(mailbox.to_owned()))
        .map_err(|_| "user_registration_rejected")?;
    recipient.canonicalize_domain();
    Ok(recipient.into_secret())
}

fn now() -> Result<u64, &'static str> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_secs())
        .map_err(|_| "registration_clock_invalid")
}

fn retained(request: &Application, time: u64) -> bool {
    time.saturating_sub(request.submitted) < WEEK
        || request.delivery_until.is_some_and(|until| time < until)
}

fn delivery_deadline(time: u64) -> Result<u64, &'static str> {
    time.checked_add(LIFETIME.as_secs())
        .ok_or("registration_clock_invalid")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::tests::Directory;

    #[test]
    fn pending_pages_only_include_current_unresolved_applications_in_id_order() {
        let time = WEEK + 1;
        let applications = (1..=2 * PAGE + 3)
            .rev()
            .map(|n| Application {
                id: format!("{n:032x}"),
                directory: [1; 32],
                certificate: [2; 32],
                mailbox: Zeroizing::new(format!("user{n}@example.test")),
                platform: None,
                submitted: if n == 3 { 1 } else { time },
                decision: match n {
                    1 => Decision::Approved,
                    2 => Decision::Rejected,
                    _ => Decision::Pending,
                },
                delivery_until: None,
            })
            .collect();
        let snapshot = Snapshot {
            version: 1,
            required: true,
            applications,
            mail_domains: vec![],
            mail_template: None,
            mail_sender: None,
        };
        let first = snapshot.pending_page(time, None);
        let cursor = format!("{:032x}", PAGE + 3);
        assert_eq!(first["next"], cursor);
        let last = snapshot.pending_page(time, Some(&cursor));
        assert_eq!(last["next"], Value::Null);
        for (page, start) in [(first, 4), (last, PAGE + 4)] {
            let rows = page["applications"].as_array().unwrap();
            assert_eq!(rows.len(), PAGE);
            for (offset, row) in rows.iter().enumerate() {
                assert_eq!(row["id"], format!("{:032x}", start + offset));
            }
        }
    }

    #[test]
    fn ordinary_registration_domains_default_open_and_apply_to_pending_requests() {
        let directory = Directory::new();
        let path = directory.path().with_file_name("approvals.enc");
        let deployment = "6".repeat(64);
        let key = || Zeroizing::new([12; 32]);
        let open = || RegistrationApprovals::open(&path, &deployment, key()).unwrap();
        RegistrationApprovals::initialize(&path, &deployment, key()).unwrap();
        let store = open();
        let current = || Ok(());
        assert_eq!(
            store.change(Change::List { after: None }, &|| Err("cancelled")),
            Err("cancelled")
        );
        let submit = |store: &RegistrationApprovals, mailbox| {
            store
                .submit(
                    [1; 32],
                    [2; 32],
                    mailbox,
                    (None, RegistrationAction::Apply),
                    None,
                    &current,
                )
                .map(|(decision, _)| decision)
        };
        let status = |store: &RegistrationApprovals, mailbox| {
            store.status([1; 32], [2; 32], mailbox, None, &current)
        };
        assert_eq!(
            store.change(Change::GetMailDomains, &current).unwrap(),
            json!({"state":"mail-domains","domains":[]})
        );
        assert!(submit(&store, "previous@outside.test") == Ok(Decision::Pending));
        let expected = json!({"state":"mail-domains","domains":["163.com","qq.com","yeah.net"]});
        let domains = vec!["QQ.COM".into(), "yeah.net".into(), "163.com".into()];
        assert_eq!(
            store
                .change(Change::SetMailDomains { domains }, &current)
                .unwrap(),
            expected
        );
        for domains in [
            vec!["qq.com".into(), "QQ.COM".into()],
            vec!["*.qq.com".into()],
            vec!["user@qq.com".into()],
        ] {
            assert_eq!(
                store.change(Change::SetMailDomains { domains }, &current),
                Err("registration_mail_domains_invalid")
            );
        }
        drop(store);
        let store = open();
        assert_eq!(
            store.change(Change::GetMailDomains, &current).unwrap(),
            expected
        );
        assert_eq!(
            status(&store, "previous@outside.test"),
            Ok(Status::Rejected)
        );
        assert!(submit(&store, "example@qq.com.evil.test") == Ok(Decision::Rejected));
        assert!(submit(&store, "example@sub.qq.com") == Ok(Decision::Rejected));
        assert!(submit(&store, "example@QQ.COM") == Ok(Decision::Pending));
        assert_eq!(store.require_mailbox("example@163.com"), Ok(()));
        assert_eq!(
            store.require_mailbox("previous@outside.test"),
            Err("user_mail_domain_rejected")
        );
        store
            .change(
                Change::SetMailDomains {
                    domains: Vec::new(),
                },
                &current,
            )
            .unwrap();
        assert_eq!(
            status(&store, "previous@outside.test"),
            Ok(Status::PendingApproval)
        );
    }

    #[test]
    fn template_is_encrypted_revision_checked_and_reset_without_clearing_requests() {
        let directory = Directory::new();
        let path = directory.path().with_file_name("approvals.enc");
        let deployment = "6".repeat(64);
        let key = || Zeroizing::new([11; 32]);
        let open = || RegistrationApprovals::open(&path, &deployment, key()).unwrap();
        RegistrationApprovals::initialize(&path, &deployment, key()).unwrap();
        let current = || Ok(());
        let read = || open().change(Change::GetMailTemplate, &current).unwrap();
        let default = read();
        assert_eq!(default["revision"], 0);
        assert_eq!(default["custom"], false);
        let template = MailTemplate {
            subject: "欢迎注册".into(),
            body: "请输入：{{code}}\n请保密。".into(),
        };
        let update = Change::SetMailTemplate {
            revision: 0,
            template: Some(template.clone()),
        };
        let owner = open();
        let mailbox = "pending@example.test";
        owner
            .submit(
                [1; 32],
                [2; 32],
                mailbox,
                (None, RegistrationAction::SendCode),
                None,
                &current,
            )
            .unwrap();
        assert!(owner.change(update.clone(), &|| Err("revoked")).is_err());
        assert_eq!(read(), default);
        let saved = owner.change(update.clone(), &current).unwrap();
        assert_eq!(saved["revision"], 1);
        assert_eq!(saved["custom"], true);
        assert_eq!(saved["template"], json!(template));
        assert_eq!(read(), saved);
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains(&template.body)
        );
        assert_eq!(
            open().change(update, &current).unwrap()["code"],
            "registration_mail_template_changed"
        );
        let restored = owner
            .change(
                Change::SetMailTemplate {
                    revision: 1,
                    template: None,
                },
                &current,
            )
            .unwrap();
        assert_eq!(restored["revision"], 2);
        assert_eq!(restored["template"], default["template"]);
        assert_eq!(restored["custom"], false);
        assert_eq!(read(), restored);
        assert_eq!(
            open().status([1; 32], [2; 32], mailbox, None, &current),
            Ok(Status::PendingApproval)
        );
        assert_eq!(
            owner
                .change(
                    Change::SetMailTemplate {
                        revision: 2,
                        template: None
                    },
                    &current
                )
                .unwrap(),
            restored
        );
    }

    #[test]
    fn persisted_decisions_and_delivery_reservations_are_bound_to_the_applicant() {
        let owner = Directory::new();
        let path = owner.path().with_file_name("approvals.enc");
        let deployment = "3".repeat(64);
        let key = || Zeroizing::new([7; 32]);
        let current = || Ok(());
        let directory = [1; 32];
        let certificate = [2; 32];
        RegistrationApprovals::initialize(&path, &deployment, key()).unwrap();
        let open = || RegistrationApprovals::open(&path, &deployment, key()).unwrap();
        let mail = "first@example.test";
        assert!(matches!(
            open().submit(
                directory,
                certificate,
                mail,
                (None, RegistrationAction::SendCode),
                None,
                &current
            ),
            Ok((Decision::Pending, None))
        ));
        assert!(!std::fs::read_to_string(&path).unwrap().contains(mail));
        assert_eq!(
            open().status(directory, [3; 32], mail, None, &current),
            Ok(Status::NotSubmitted)
        );
        assert_eq!(
            open().status(directory, certificate, mail, None, &current),
            Ok(Status::PendingApproval)
        );
        let count = || open().change(Change::GetPendingCount, &current).unwrap();
        assert_eq!(count(), json!({"state":"pending-count","pending":1}));
        let list = open()
            .change(Change::List { after: None }, &current)
            .unwrap();
        let id = list["applications"][0]["id"].as_str().unwrap().to_owned();
        let refuse = Change::Decide {
            id,
            approved: false,
        };
        assert!(
            open()
                .change(refuse.clone(), &|| Err("test_revoked"))
                .is_err()
        );
        assert_eq!(
            open().status(directory, certificate, mail, None, &current),
            Ok(Status::PendingApproval)
        );
        assert_eq!(open().change(refuse, &current).unwrap()["approved"], false);
        assert_eq!(count(), json!({"state":"pending-count","pending":0}));
        open()
            .change(Change::Require { required: false }, &current)
            .unwrap();
        assert_eq!(
            open().status(directory, certificate, mail, None, &current),
            Ok(Status::Rejected)
        );
        assert!(matches!(
            open().submit(
                directory,
                certificate,
                mail,
                (None, RegistrationAction::SendCode),
                None,
                &current
            ),
            Ok((Decision::Rejected, None))
        ));
        let new_mail = "second@example.test";
        assert_eq!(open().public_policy(), Ok((false, false)));
        assert!(matches!(
            open().submit(
                directory,
                certificate,
                new_mail,
                (None, RegistrationAction::Apply),
                None,
                &current
            ),
            Ok((Decision::Approved, None))
        ));
        assert_eq!(
            open().status(directory, certificate, new_mail, None, &current),
            Ok(Status::NotSubmitted)
        );
        assert!(matches!(
            open().submit(
                directory,
                certificate,
                new_mail,
                (None, RegistrationAction::SendCode),
                None,
                &current
            ),
            Ok((Decision::Approved, None))
        ));
        assert!(matches!(
            open().submit(
                directory,
                certificate,
                new_mail,
                (None, RegistrationAction::SendCode),
                None,
                &current
            ),
            Err("user_registration_verification_active")
        ));
    }
}
