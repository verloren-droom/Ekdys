//! The retained directory owns authenticated, private display fields per subject.
use super::*;
mod moderation;
mod network;
mod policy;
mod runtime;
use ekdys_peer::{
    Conversation,
    account::{
        avatar,
        plugins::{DELETED_ACCOUNT_IDS, MAX_ACCOUNT_PROJECTION_REFS},
        profile,
        session::CommandHeader,
    },
};
pub(super) use moderation::Profiles;
pub(super) use moderation::write_policy;
use ring::digest::{Context, SHA256};
use std::cell::Cell;

const ENVELOPE_OVERHEAD: usize = 48;
const NICKNAME_RECORD_BYTES: usize = profile::MAX_NICKNAME_BYTES + 1;
pub(crate) const AVATAR_CIPHERTEXT_CHARS: usize =
    (2 * avatar::MAX_BYTES + 28 + ENVELOPE_OVERHEAD) * 2;
pub(crate) const NICKNAME_CIPHERTEXT_CHARS: usize =
    (NICKNAME_RECORD_BYTES + 9 + ENVELOPE_OVERHEAD) * 2;

#[derive(Clone, Copy)]
enum Field {
    Avatar,
    Nickname,
    Policy,
    FileTransfer,
    Runtime,
    Network,
}

impl Field {
    fn domain(self) -> &'static [u8] {
        match self {
            Self::Runtime => b"Ekdys server runtime policy\0\x01",
            Self::Network => b"Ekdys server network policy\0\x01",
            Self::FileTransfer => b"Ekdys server file transfer policy\0\x01",
            Self::Avatar => b"Ekdys account avatar\0\x01",
            Self::Policy => b"Ekdys account profile moderation\0\x01",
            Self::Nickname => b"Ekdys account nickname\0\x01",
        }
    }

    fn validate(self, data: &[u8]) -> Result<(), &'static str> {
        match self {
            Self::Avatar => moderation::Portrait::parse(data).map(|_| ()),
            Self::Runtime => runtime::decode(data).map(|_| ()),
            Self::Network => network::decode(data).map(|_| ()),
            Self::FileTransfer => moderation::TransferSettings::decode(data).map(|_| ()),
            Self::Policy => moderation::Policy::decode(data).map(|_| ()),
            Self::Nickname if stored_nickname(data).is_some() => Ok(()),
            Self::Nickname => Err("account_profile_invalid"),
        }
    }
}

struct Record {
    target: Target,
    binding: [u8; 32],
    key: Arc<ConfidentialKey>,
    field: Field,
}

impl Record {
    fn open(active: &Active, subject: &str, field: Field) -> Result<Self, &'static str> {
        Profiles::from(active).record(subject, field)
    }

    fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>, &'static str> {
        self.target
            .read_optional()?
            .map(|(_, ciphertext)| self.authenticate(&ciphertext))
            .transpose()
    }

    fn authenticate(&self, ciphertext: &str) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        let plaintext = self.decrypt(ciphertext)?;
        self.field.validate(&plaintext)?;
        Ok(plaintext)
    }

    fn decrypt(&self, ciphertext: &str) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        let invalid = "account_profile_invalid";
        let encrypted_len = ciphertext.len() / 2;
        if encrypted_len < ENVELOPE_OVERHEAD {
            return Err(invalid);
        }
        let mut encrypted = vec![0; encrypted_len];
        ekdys_core::encoding::decode_hex(ciphertext, &mut encrypted).ok_or(invalid)?;
        let mut plaintext = Zeroizing::new(vec![0; encrypted_len - 32]);
        let length = self
            .key
            .open_payload(
                self.field.domain(),
                &self.binding,
                &encrypted,
                &mut plaintext,
            )
            .map_err(|_| invalid)?
            .len();
        plaintext.truncate(length);
        Ok(plaintext)
    }

    fn write(
        &self,
        incoming: &mut [u8],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.field.validate(incoming)?;
        // Authenticate the previous record before permitting replacement.
        let existing = self.read()?.is_some();
        let mut ciphertext = vec![0; incoming.len() + ENVELOPE_OVERHEAD];
        self.key
            .seal_payload(
                self.field.domain(),
                &self.binding,
                incoming,
                &mut ciphertext,
            )
            .map_err(|_| "account_profile_invalid")?;
        let ciphertext = encode_hex(&ciphertext);
        if existing {
            self.target.replace_checked(ciphertext.as_bytes(), check)
        } else {
            self.target.create_checked(ciphertext.as_bytes(), check)
        }
    }
}

fn stored_nickname(data: &[u8]) -> Option<&[u8]> {
    moderation::nickname_state(data).ok()?;
    let (len, data) = data.get(..NICKNAME_RECORD_BYTES)?.split_first()?;
    let (text, padding) = data.split_at_checked(usize::from(*len))?;
    (data.len() == profile::MAX_NICKNAME_BYTES
        && padding.iter().all(|byte| *byte == 0)
        && std::str::from_utf8(text)
            .is_ok_and(|name| profile::valid_nickname(name) || profile::reserved_nickname(name)))
    .then_some(text)
}

fn nickname(active: &Active, id: &str) -> Result<Zeroizing<String>, &'static str> {
    display_name(&Profiles::from(active), id)
}

fn display_name(profiles: &Profiles<'_>, id: &str) -> Result<Zeroizing<String>, &'static str> {
    let stored = profiles.record(id, Field::Nickname)?.read()?;
    resolved_name(id, stored.as_deref().map(Vec::as_slice))
}
fn resolved_name(id: &str, stored: Option<&[u8]>) -> Result<Zeroizing<String>, &'static str> {
    if let Some(stored) = stored {
        let name = stored_nickname(stored)
            .and_then(|text| std::str::from_utf8(text).ok())
            .ok_or("account_profile_invalid")?;
        if !name.is_empty() && !profile::reserved_nickname(name) {
            return Ok(Zeroizing::new(name.to_owned()));
        }
    }
    let suffix = id
        .strip_prefix("user:")
        .and_then(|id| id.get(..8))
        .ok_or("account_profile_invalid")?;
    Ok(Zeroizing::new(format!("User-{suffix}")))
}

const ACCOUNT_NAME_REFS: &str = "accountNameRefs";
const ACCOUNT_HISTORY_REFS: &str = "accountHistoryRefs";
const ACCOUNT_NAMES: &str = "accountNames";

pub(super) fn has_projection(value: &str) -> bool {
    value.trim_start().starts_with('{')
        && (value.contains(r"\u")
            || [
                ACCOUNT_NAME_REFS,
                ACCOUNT_HISTORY_REFS,
                ACCOUNT_NAMES,
                DELETED_ACCOUNT_IDS,
                avatar::PREVIEWS_FIELD,
            ]
            .iter()
            .any(|field| value.contains(field)))
}

#[derive(Default)]
pub(super) struct AvatarPreviews {
    entries: std::collections::VecDeque<(String, std::time::Instant, Option<Zeroizing<String>>)>,
}

pub(super) fn clear_preview(active: &Active, id: &str) {
    active
        .avatar_previews
        .borrow_mut()
        .entries
        .retain(|(owner, _, _)| owner != id);
}

pub(super) fn validate_deletion_locked(
    active: &Active,
    id: &str,
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let profiles = Profiles::from(active);
    for field in [Field::Nickname, Field::Avatar] {
        check()?;
        profiles.record(id, field)?.read()?;
    }
    check()
}

pub(super) fn remove_for_deletion(
    active: &Active,
    id: &str,
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let profiles = Profiles::from(active);
    profiles.locked(|| {
        for field in [Field::Nickname, Field::Avatar] {
            check()?;
            let record = profiles.record(id, field)?;
            if let Some((file, ciphertext)) = record.target.read_optional()? {
                record.authenticate(&ciphertext)?;
                record.target.remove_verified_checked(&file, check)?;
            } else {
                record
                    .target
                    .directory
                    .sync_all()
                    .map_err(|_| "account_profile_deletion_unknown")?;
            }
        }
        check()
    })?;
    clear_preview(active, id);
    Ok(())
}

fn avatar_preview(active: &Active, id: &str) -> Result<Option<Zeroizing<String>>, &'static str> {
    let mut cache = active.avatar_previews.borrow_mut();
    let now = std::time::Instant::now();
    while cache
        .entries
        .front()
        .is_some_and(|(_, expires, _)| *expires <= now)
    {
        cache.entries.pop_front();
    }
    if let Some((_, _, encoded)) = cache.entries.iter().find(|(owner, _, _)| owner == id) {
        return Ok(encoded.clone());
    }
    let portrait = moderation::published(active, id)?;
    let encoded = portrait.pixels.map(|pixels| {
        let mut output = Zeroizing::new([0; avatar::PREVIEW_BYTES]);
        let step = avatar::SIDE / avatar::PREVIEW_SIDE;
        for (index, value) in output.iter_mut().enumerate() {
            let x = (index % avatar::PREVIEW_SIDE) * step;
            let y = (index / avatar::PREVIEW_SIDE) * step;
            let mut rgb = [0usize; 3];
            for dy in 0..step {
                for dx in 0..step {
                    let offset = 2 + 4 * ((y + dy) * avatar::SIDE + x + dx);
                    let alpha = usize::from(pixels[offset + 3]);
                    for (channel, sum) in rgb.iter_mut().enumerate() {
                        *sum += (usize::from(pixels[offset + channel]) * alpha
                            + 128 * (255 - alpha))
                            / 255;
                    }
                }
            }
            let [r, g, b] = rgb.map(|sum| (sum / (step * step)) as u8);
            *value = (r & 0xe0) | ((g & 0xe0) >> 3) | (b >> 6);
        }
        Zeroizing::new(data_encoding::BASE64.encode(&*output))
    });
    // A separate administrator process can decide a pending avatar at any time.
    if portrait.pending {
        return Ok(encoded);
    }
    if cache.entries.len() == 24 {
        cache.entries.pop_front();
    }
    cache.entries.push_back((
        id.to_owned(),
        now + std::time::Duration::from_secs(60),
        encoded.clone(),
    ));
    Ok(encoded)
}

/// Resolve only an explicitly requested projection from the selected application's
/// reply. The CLI removes avatar previews before dispatching to the widget.
pub(super) fn project_profiles(
    value: &mut Zeroizing<String>,
    active: Option<&Active>,
    administrator: Option<&str>,
) -> Result<(), &'static str> {
    const LIMIT: usize = ekdys_peer::account::plugins::MAX_REPLY_BYTES;
    if !has_projection(value) {
        return Ok(());
    }
    let invalid = "account_profile_projection_invalid";
    let mut body: serde_json::Value = serde_json::from_str(value).map_err(|_| invalid)?;
    let body = body.as_object_mut().ok_or(invalid)?;
    body.remove(avatar::PREVIEWS_FIELD);
    body.remove(ACCOUNT_NAMES);
    body.remove(DELETED_ACCOUNT_IDS);
    let mut references = Vec::new();
    for (field, history) in [(ACCOUNT_HISTORY_REFS, true), (ACCOUNT_NAME_REFS, false)] {
        if let Some(raw) = body.remove(field) {
            let serde_json::Value::Array(ids) = raw else {
                return Err(invalid);
            };
            if references.len() + ids.len() > MAX_ACCOUNT_PROJECTION_REFS {
                return Err(invalid);
            }
            for id in ids {
                let serde_json::Value::String(id) = id else {
                    return Err(invalid);
                };
                let key = ekdys_core::encoding::parse_user_id(&id).ok_or(invalid)?;
                references.push((id, key, history));
            }
        }
    }
    let base = Zeroizing::new(serde_json::to_string(body).map_err(|_| invalid)?);
    let mut remaining = LIMIT.saturating_sub(base.len());
    let mut names = serde_json::Map::new();
    let mut deleted = Vec::<serde_json::Value>::new();
    let mut preview_ids = Vec::new();
    for (id, key, history) in &references {
        if names.contains_key(id)
            || deleted
                .iter()
                .any(|item| item.as_str() == Some(id.as_str()))
        {
            continue;
        }
        if *history
            && active.is_some_and(|active| {
                active.history.deletions.get(key) == Some(&DeletionStatus::Deleted)
            })
        {
            let cost = id.len()
                + 3
                + if deleted.is_empty() {
                    DELETED_ACCOUNT_IDS.len() + 6
                } else {
                    0
                };
            if let Some(next) = remaining.checked_sub(cost) {
                remaining = next;
                deleted.push(serde_json::Value::String(id.clone()));
            }
            continue;
        }
        let is_administrator = administrator == Some(id.as_str())
            || active
                .and_then(|active| active.services.as_ref()?.routes.administrator.as_ref())
                .is_some_and(|route| {
                    let selector =
                        ekdys_peer::account::services::administrator_selector(&route.authority, id);
                    route.selectors.contains(&selector)
                });
        let name = if is_administrator {
            Zeroizing::new("Administrator".into())
        } else if let Some(active) = active
            && active
                .users
                .iter()
                .any(|user| user.id == *key && user.enabled)
        {
            nickname(active, id)?
        } else {
            continue;
        };
        let cost = id.len()
            + 4
            + if names.is_empty() {
                ACCOUNT_NAMES.len() + 6
            } else {
                0
            }
            + serde_json::to_string(name.as_str())
                .map_err(|_| invalid)?
                .len();
        if let Some(next) = remaining.checked_sub(cost) {
            remaining = next;
            names.insert(id.clone(), serde_json::Value::String(name.to_string()));
            if !is_administrator {
                preview_ids.push(id);
            }
        }
    }
    if !names.is_empty() {
        body.insert(ACCOUNT_NAMES.into(), serde_json::Value::Object(names));
    }
    if !deleted.is_empty() {
        body.insert(
            DELETED_ACCOUNT_IDS.into(),
            serde_json::Value::Array(deleted),
        );
    }
    if let Some(active) = active {
        let mut previews = serde_json::Map::new();
        let mut available = remaining.saturating_sub(20);
        let preview_cost = 37 + 6 + data_encoding::BASE64.encode_len(avatar::PREVIEW_BYTES);
        for id in preview_ids {
            if available < preview_cost || previews.len() == avatar::MAX_PREVIEWS {
                break;
            }
            if let Ok(Some(encoded)) = avatar_preview(active, id) {
                previews.insert(id.clone(), serde_json::Value::String(encoded.to_string()));
                available -= preview_cost;
            }
        }
        if !previews.is_empty() {
            body.insert(
                avatar::PREVIEWS_FIELD.into(),
                serde_json::Value::Object(previews),
            );
        }
    }
    let encoded = Zeroizing::new(serde_json::to_string(body).map_err(|_| invalid)?);
    if encoded.len() > LIMIT {
        return Err(invalid);
    }
    *value = encoded;
    Ok(())
}

pub(super) fn deliver(
    active: &Active,
    subject: &UserIdentity,
    command: CommandHeader,
    conversation: &mut Conversation<'_, '_>,
    current: &dyn Fn() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let names = Record::open(active, subject.id(), Field::Nickname)?.read()?;
    let nickname = resolved_name(subject.id(), names.as_deref().map(Vec::as_slice))?;
    let raw = Record::open(active, subject.id(), Field::Avatar)?
        .read()?
        .unwrap_or_default();
    let portrait = moderation::Portrait::parse(&raw)?;
    let pixels = (!portrait.published.is_empty()).then_some(portrait.published);
    let mailbox = if command.opcode() == profile::READ {
        let id = subject
            .id()
            .strip_prefix("user:")
            .and_then(ekdys_core::encoding::parse_hex::<16>)
            .ok_or("account_profile_invalid")?;
        Some(
            active
                .users
                .iter()
                .find(|user| user.id == id)
                .ok_or("account_profile_invalid")?
                .email
                .as_bytes(),
        )
    } else {
        None
    };
    let mut reply = Zeroizing::new(Vec::with_capacity(
        command.bytes().len()
            + 2
            + mailbox.map_or(0, |value| 1 + value.len())
            + profile::MAX_NICKNAME_BYTES,
    ));
    reply.extend_from_slice(command.bytes());
    reply.extend_from_slice(&[1, u8::from(pixels.is_some())]);
    if let Some(mailbox) = mailbox {
        reply.push(u8::try_from(mailbox.len()).map_err(|_| "account_profile_invalid")?);
        reply.extend_from_slice(mailbox);
    }
    reply.extend_from_slice(nickname.as_bytes());
    current()?;
    conversation.send(&reply)?;
    if command.opcode() == profile::READ {
        let status = moderation::status(&portrait, names.as_deref().map_or(&[], Vec::as_slice))?;
        let frame = serde_json::to_vec(&status).map_err(|_| "account_profile_invalid")?;
        current()?;
        conversation.send(&frame)?;
    }
    if let Some(pixels) = pixels {
        avatar::send(conversation, pixels, current)?;
    }
    Ok(())
}

impl UserDirectory {
    pub(super) fn write_profile(
        &mut self,
        session: &mut UserSession,
        command: CommandHeader,
        request: Zeroizing<Vec<u8>>,
        conversation: &mut Conversation<'_, '_>,
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        let committed = Cell::new(false);
        let field = if command.opcode() == avatar::WRITE {
            Field::Avatar
        } else {
            Field::Nickname
        };
        let result =
            self.with_active_session(session, control, &|_| Ok(()), |active, subject, current| {
                let mut incoming = match field {
                    Field::Avatar => request,
                    Field::Policy | Field::FileTransfer | Field::Network | Field::Runtime => {
                        unreachable!()
                    }
                    Field::Nickname => {
                        let valid = request.split_first().is_some_and(|(len, bytes)| {
                            usize::from(*len) == bytes.len()
                                && std::str::from_utf8(bytes).is_ok_and(profile::valid_nickname)
                        });
                        if !valid {
                            current()?;
                            return conversation.send(&command.status(0));
                        }
                        let mut record = Zeroizing::new(vec![0; NICKNAME_RECORD_BYTES]);
                        record[..request.len()].copy_from_slice(&request);
                        record
                    }
                };
                let check = || {
                    conversation.check_release()?;
                    current()
                };
                let profiles = Profiles::from(active);
                let (outcome, changed) = profiles.locked(|| {
                    let policy = profiles.policy()?;
                    match field {
                        Field::Avatar => profiles
                            .submit(
                                subject.id(),
                                &mut incoming,
                                policy.avatar_review,
                                moderation::now()?,
                                &check,
                            )
                            .map(|result| (result, result != 0)),
                        Field::Nickname => profiles.update_nickname(
                            subject.id(),
                            &incoming,
                            &policy,
                            moderation::now()?,
                            &check,
                        ),
                        Field::Policy | Field::FileTransfer | Field::Network | Field::Runtime => {
                            unreachable!()
                        }
                    }
                })?;
                committed.set(changed);
                if changed && matches!(field, Field::Avatar) {
                    active
                        .avatar_previews
                        .borrow_mut()
                        .entries
                        .retain(|(owner, _, _)| owner != subject.id());
                }
                current()?;
                conversation.send(&command.status(outcome))
            });
        if committed.get() {
            result.map_err(|_| match field {
                Field::Avatar => "account_avatar_unknown",
                Field::Nickname => "account_nickname_unknown",
                Field::Policy | Field::FileTransfer | Field::Network | Field::Runtime => {
                    unreachable!()
                }
            })
        } else {
            result
        }
    }
}

#[cfg(test)]
#[test]
fn account_deletion_removes_only_owned_profiles_and_retains_id_across_reopen() {
    use super::tests::{Directory, Mail, activate, control};
    use std::sync::atomic::AtomicBool;

    let directory = Directory::new();
    let cancelled = AtomicBool::new(false);
    let control = control(&cancelled);
    let mut owner = directory.init(&control);
    let mut mail = Mail::new();
    let (alice, password) = activate(&mut owner, &mut mail, "alice@example.test", &control);
    let (bob, _) = activate(&mut owner, &mut mail, "bob@example.test", &control);
    let mut current = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    let mut sibling = owner
        .login(&alice, &password, Instant::now(), &control)
        .unwrap();
    for (id, nickname) in [(&alice, "Alice"), (&bob, "Bob")] {
        let mut record = [0; NICKNAME_RECORD_BYTES];
        record[0] = nickname.len() as u8;
        record[1..=nickname.len()].copy_from_slice(nickname.as_bytes());
        Record::open(owner.active().unwrap(), id, Field::Nickname)
            .unwrap()
            .write(&mut record, &|| Ok(()))
            .unwrap();
        Record::open(owner.active().unwrap(), id, Field::Avatar)
            .unwrap()
            .write(&mut [], &|| Ok(()))
            .unwrap();
    }
    let original = owner.selection().unwrap();
    assert_eq!(
        owner
            .begin_account_deletion(
                &mut current,
                &bob,
                &password,
                &control,
                |_| Ok(()),
                |_| Ok(())
            )
            .err(),
        Some("account_deletion_target_changed")
    );
    assert_eq!(
        owner
            .begin_account_deletion(
                &mut current,
                &alice,
                &password,
                &control,
                |id| {
                    assert_eq!(id, alice);
                    Err::<(), _>("synthetic_plugin_refusal")
                },
                |_| panic!("rejected preflight must not publish")
            )
            .err(),
        Some("synthetic_plugin_refusal")
    );
    assert_eq!(
        owner.selection().unwrap().record_hash(),
        original.record_hash()
    );
    let mut pending_hash = String::new();
    let pending = owner
        .begin_account_deletion(
            &mut current,
            &alice,
            &password,
            &control,
            |id| {
                assert_eq!(id, alice);
                Ok(())
            },
            |candidate| {
                pending_hash = candidate.record_hash().to_owned();
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(pending.record_hash(), pending_hash);
    let id = ekdys_core::encoding::parse_user_id(&alice).unwrap();
    assert_eq!(
        owner.active().unwrap().history.deletions.get(&id),
        Some(&DeletionStatus::Pending)
    );
    let projected = |active: &Active, history: bool| {
        let field = if history {
            ACCOUNT_HISTORY_REFS
        } else {
            ACCOUNT_NAME_REFS
        };
        let mut value = Zeroizing::new(
            serde_json::json!({
                (field): [&alice, &bob],
                (ACCOUNT_NAMES): {(&alice): "untrusted name"},
            })
            .to_string(),
        );
        project_profiles(&mut value, Some(active), None).unwrap();
        serde_json::from_str::<serde_json::Value>(&value).unwrap()
    };
    let pending_projection = projected(owner.active().unwrap(), true);
    assert!(pending_projection.get(DELETED_ACCOUNT_IDS).is_none());
    assert_eq!(
        pending_projection[ACCOUNT_NAMES],
        serde_json::json!({(&bob): "Bob"})
    );
    assert_eq!(
        owner
            .with_session(&mut sibling, &control, |_, _| Ok(()))
            .err(),
        Some("account_session_revoked")
    );
    assert_eq!(
        owner
            .complete_account_deletion(
                &alice,
                &control,
                |_| Err::<(), _>("synthetic_cleanup_pending"),
                |_| panic!("incomplete cleanup must not finalize")
            )
            .err(),
        Some("synthetic_cleanup_pending")
    );
    owner.close().unwrap();

    let mut owner = directory.open(&pending_hash, &control);
    let completed = owner
        .complete_account_deletion(&alice, &control, |_| Ok(()), |_| Ok(()))
        .unwrap();
    owner.close().unwrap();
    let mut owner = directory.open(completed.record_hash(), &control);
    let active = owner.active().unwrap();
    assert_eq!(active.users.len(), 1);
    assert_eq!(
        active.history.deletions.get(&id),
        Some(&DeletionStatus::Deleted)
    );
    let history = projected(active, true);
    assert_eq!(history[DELETED_ACCOUNT_IDS], serde_json::json!([&alice]));
    assert_eq!(history[ACCOUNT_NAMES], serde_json::json!({(&bob): "Bob"}));
    assert!(projected(active, false).get(DELETED_ACCOUNT_IDS).is_none());
    let mut forged = Zeroizing::new(format!(r#"{{"\u0064eletedAccountIds":["{bob}"]}}"#));
    project_profiles(&mut forged, Some(active), None).unwrap();
    assert_eq!(forged.as_str(), "{}");
    let mut too_many = Zeroizing::new(
        serde_json::json!({
            (ACCOUNT_HISTORY_REFS): vec![&alice; MAX_ACCOUNT_PROJECTION_REFS],
            (ACCOUNT_NAME_REFS): [&bob],
        })
        .to_string(),
    );
    assert_eq!(
        project_profiles(&mut too_many, Some(active), None),
        Err("account_profile_projection_invalid")
    );
    for field in [Field::Nickname, Field::Avatar] {
        assert!(
            Record::open(active, &alice, field)
                .unwrap()
                .read()
                .unwrap()
                .is_none()
        );
        assert!(
            Record::open(active, &bob, field)
                .unwrap()
                .read()
                .unwrap()
                .is_some()
        );
    }
    let (new_id, new_password) =
        activate(&mut owner, &mut Mail::new(), "alice@example.test", &control);
    assert_ne!(new_id, alice);
    assert!(
        owner
            .login(&alice, &password, Instant::now(), &control)
            .is_err()
    );
    assert!(
        owner
            .login("alice@example.test", &password, Instant::now(), &control)
            .is_err()
    );
    let mut registered = owner
        .login(
            "alice@example.test",
            &new_password,
            Instant::now(),
            &control,
        )
        .unwrap();
    owner
        .with_session(&mut registered, &control, |identity, _| {
            assert_eq!(identity.id(), new_id);
            Ok(())
        })
        .unwrap();
    owner.close().unwrap();
}
