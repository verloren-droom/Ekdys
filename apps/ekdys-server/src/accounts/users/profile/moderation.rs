//! Account-owned profile policy and revision-bound avatar review.
use super::*;
use ekdys_core::encoding::write_user_id;
use ekdys_peer::account::management::{self, ProfileModeration};
use nix::{
    errno::Errno,
    fcntl::{OFlag, openat},
    sys::stat::{Mode, mkdirat},
};
use profile::ReviewState;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{cmp::Reverse, collections::BinaryHeap};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    revision: u32,
    pub(super) avatar_review: bool,
    nickname_filter: bool,
    words: Vec<String>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            revision: 0,
            avatar_review: false,
            nickname_filter: true,
            words: vec!["官方客服".into(), "official support".into()],
        }
    }
}

impl Policy {
    fn read(record: &Record) -> Result<Self, &'static str> {
        record
            .read()?
            .as_deref()
            .map(|bytes| Self::decode(bytes))
            .transpose()
            .map(Option::unwrap_or_default)
    }

    pub(super) fn decode(bytes: &[u8]) -> Result<Self, &'static str> {
        serde_json::from_slice::<Self>(bytes)
            .ok()
            .filter(|p| p.revision > 0 && management::valid_nickname_words(&p.words))
            .ok_or("profile_moderation_invalid")
    }

    pub(super) fn blocks(&self, name: &str) -> bool {
        if !self.nickname_filter || name.is_empty() {
            return false;
        }
        let name = profile::folded_nickname(name);
        self.words
            .iter()
            .any(|word| name.contains(&profile::folded_nickname(word)))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct TransferSettings {
    revision: u32,
    enabled: bool,
    max_bytes: String,
}

impl Default for TransferSettings {
    fn default() -> Self {
        Self {
            revision: 0,
            enabled: true,
            max_bytes: ekdys_app::limits::DEFAULT_FILE_TRANSFER_BYTES.to_string(),
        }
    }
}

impl TransferSettings {
    pub(super) fn decode(bytes: &[u8]) -> Result<Self, &'static str> {
        serde_json::from_slice::<Self>(bytes)
            .ok()
            .filter(|s| s.revision > 0 && management::file_transfer_bytes(&s.max_bytes).is_some())
            .ok_or("file_transfer_limit_invalid")
    }
    fn read(record: &Record) -> Result<Self, &'static str> {
        record
            .read()?
            .as_deref()
            .map(|bytes| Self::decode(bytes))
            .transpose()
            .map(Option::unwrap_or_default)
    }
}

// The record's scope identifies the directory and policy, independent of
// mutable account data or service restarts. Keep it out of stored settings.
fn policy_receipt(record: &Record, settings: &impl Serialize) -> Value {
    let mut receipt = json!(settings);
    receipt["scope"] = encode_hex(&record.binding).into();
    receipt
}

// A zero frame duration distinguishes a moderation header from published raw frames.
const HEADER: usize = 28;
pub(super) struct Portrait<'a> {
    pub(super) published: &'a [u8],
    pending: Option<(&'a [u8], &'a [u8])>,
    state: ReviewState,
    until: u64,
}

impl<'a> Portrait<'a> {
    pub(super) fn parse(bytes: &'a [u8]) -> Result<Self, &'static str> {
        let invalid = "account_avatar_invalid";
        if !bytes.starts_with(&[0, 0]) {
            if !bytes.is_empty() {
                avatar::validate(bytes)?;
            }
            return Ok(Self {
                published: bytes,
                pending: None,
                state: if bytes.is_empty() {
                    ReviewState::None
                } else {
                    ReviewState::Published
                },
                until: 0,
            });
        }
        let (h, data) = bytes.split_at_checked(HEADER).ok_or(invalid)?;
        let state = match h[2] {
            1 => ReviewState::Published,
            2 => ReviewState::Pending,
            3 => ReviewState::Rejected,
            4 => ReviewState::Withdrawn,
            _ => return Err(invalid),
        };
        let until = u64::from_be_bytes(h[3..11].try_into().unwrap());
        let (published, candidate) = data
            .split_at_checked(usize::from(h[11]) * avatar::FRAME_BYTES)
            .ok_or(invalid)?;
        if !published.is_empty() {
            avatar::validate(published)?;
        }
        let pending = if state == ReviewState::Pending {
            avatar::validate(candidate)?;
            Some((&h[12..28], candidate))
        } else {
            if !candidate.is_empty() || h[12..28] != [0; 16] {
                return Err(invalid);
            }
            None
        };
        Ok(Self {
            published,
            pending,
            state,
            until,
        })
    }

    fn encode(
        state: ReviewState,
        until: u64,
        published: &[u8],
        candidate: Option<(&[u8; 16], &[u8])>,
    ) -> Zeroizing<Vec<u8>> {
        let mut bytes = Zeroizing::new(Vec::with_capacity(
            HEADER + published.len() + candidate.map_or(0, |(_, v)| v.len()),
        ));
        bytes.extend([0, 0, state as u8]);
        bytes.extend(until.to_be_bytes());
        bytes.push((published.len() / avatar::FRAME_BYTES) as u8);
        bytes.extend_from_slice(candidate.map_or(&[0; 16], |(id, _)| id));
        bytes.extend_from_slice(published);
        if let Some((_, data)) = candidate {
            bytes.extend_from_slice(data);
        }
        bytes
    }
}

pub(super) fn now() -> Result<u64, &'static str> {
    Ok(crate::accounts::announcements::now()? / 1000)
}
fn remaining(until: u64, now: u64) -> u64 {
    until
        .saturating_sub(now)
        .min(profile::CHANGE_COOLDOWN_SECONDS)
}
fn cooldown(now: u64) -> u64 {
    now.saturating_add(profile::CHANGE_COOLDOWN_SECONDS)
}

pub(in crate::accounts::users) struct Profiles<'a> {
    pub(in crate::accounts::users) target: &'a Target,
    pub(in crate::accounts::users) path: &'a Path,
    pub(in crate::accounts::users) deployment: &'a [u8; 32],
    pub(in crate::accounts::users) directory: &'a [u8; 32],
    pub(in crate::accounts::users) key: &'a Arc<ConfidentialKey>,
}

impl<'a> From<&'a Active> for Profiles<'a> {
    fn from(active: &'a Active) -> Self {
        Self {
            target: &active.target,
            path: &active.path,
            deployment: &active.deployment,
            directory: &active.history.directory_id,
            key: &active.key.0,
        }
    }
}

pub(super) fn policy_lock(parent: &File, name: &str, shared: bool) -> Result<File, &'static str> {
    match mkdirat(parent, name, Mode::S_IRWXU) {
        Ok(()) | Err(Errno::EEXIST) => (),
        _ => return Err("account_unavailable"),
    }
    let lock = File::from(
        openat(
            parent,
            name,
            OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| "account_invalid_target")?,
    );
    let stat = lock.metadata().map_err(|_| "account_unavailable")?;
    if stat.uid() != nix::unistd::geteuid().as_raw() || stat.mode() & 0o077 != 0 {
        return Err("account_permissions");
    }
    (if shared {
        lock.try_lock_shared()
    } else {
        lock.try_lock()
    })
    .map_err(|err| match err {
        std::fs::TryLockError::WouldBlock => "account_busy",
        _ => "account_unavailable",
    })?;
    Ok(lock)
}

pub(in crate::accounts::users) fn write_policy<T>(
    parent: &File,
    name: &str,
    action: impl FnOnce() -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let lock = policy_lock(parent, name, false)?;
    let result = action();
    // A concurrent fork can hold a duplicate until exec, even with CLOEXEC.
    lock.unlock()
        .map_err(|_| "account_unknown_cleanup_failed")?;
    result
}

impl<'a> Profiles<'a> {
    pub(in crate::accounts::users) const LOCK: &'static str = "profile-moderation.lock";
    pub(super) fn record(&self, subject: &str, field: Field) -> Result<Record, &'static str> {
        let mut hash = Context::new(&SHA256);
        for bytes in [
            field.domain(),
            self.deployment,
            self.directory,
            subject.as_bytes(),
        ] {
            hash.update(bytes);
        }
        let binding = *<&[u8; 32]>::try_from(hash.finish().as_ref()).expect("SHA256 length");
        let (prefix, role) = match field {
            Field::Avatar => ("avatar", Role::UserAvatar),
            Field::Nickname => ("nickname", Role::UserNickname),
            Field::Network => ("network-policy", Role::NetworkPolicy),
            Field::Runtime => ("runtime-policy", Role::RuntimePolicy),
            Field::FileTransfer => ("file-transfer-policy", Role::FileTransferPolicy),
            Field::Policy => ("profile-policy", Role::ProfilePolicy),
        };
        let path = self
            .path
            .with_file_name(format!("{prefix}-{}.enc", encode_hex(&binding)));
        let target = self.target.open_related(&path, role)?;
        if identity(&target.directory)? != identity(&self.target.directory)? {
            return Err("account_source_changed");
        }
        Ok(Record {
            target,
            binding,
            key: self.key.clone(),
            field,
        })
    }

    // The account listener holds the parent directory lease for its lifetime.
    // Both processes serialize profile commits on this stable child directory.
    pub(super) fn locked<T>(
        &self,
        action: impl FnOnce() -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        write_policy(&self.target.directory, Self::LOCK, action)
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    pub(in crate::accounts::users) fn transfer_reader(
        &self,
    ) -> Result<
        impl Fn() -> Result<crate::engine::FileTransferLimit, &'static str> + Send + use<>,
        &'static str,
    > {
        let record = self.record("", Field::FileTransfer);
        Ok(move || {
            let record = record.as_ref().map_err(|code| *code)?;
            let lock = policy_lock(&record.target.directory, "file-transfer-policy.lock", true)?;
            let settings = TransferSettings::read(record)?;
            let bytes = if settings.enabled {
                management::file_transfer_bytes(&settings.max_bytes)
            } else {
                None
            };
            Ok(crate::engine::FileTransferLimit::new(bytes, Some(lock)))
        })
    }

    pub(in crate::accounts::users) fn manage_transfer(
        &self,
        action: &management::FileTransferPolicy,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let record = self.record("", Field::FileTransfer)?;
        match action {
            management::FileTransferPolicy::Read => {
                Ok(policy_receipt(&record, &TransferSettings::read(&record)?))
            }
            management::FileTransferPolicy::Set {
                scope,
                revision,
                enabled,
                max_bytes,
            } => write_policy(
                &record.target.directory,
                "file-transfer-policy.lock",
                || {
                    if scope != &encode_hex(&record.binding) {
                        return Err("file_transfer_policy_changed");
                    }
                    let existing = TransferSettings::read(&record)?;
                    if *revision != existing.revision {
                        return Err("file_transfer_policy_changed");
                    }
                    if management::file_transfer_bytes(max_bytes).is_none() {
                        return Err("file_transfer_limit_invalid");
                    }
                    if existing.enabled == *enabled && existing.max_bytes == *max_bytes {
                        return Ok(policy_receipt(&record, &existing));
                    }
                    let next = TransferSettings {
                        revision: revision
                            .checked_add(1)
                            .ok_or("file_transfer_revision_exhausted")?,
                        enabled: *enabled,
                        max_bytes: max_bytes.clone(),
                    };
                    let mut bytes = Zeroizing::new(
                        serde_json::to_vec(&next).map_err(|_| "file_transfer_limit_invalid")?,
                    );
                    record.write(&mut bytes, check)?;
                    Ok(policy_receipt(&record, &next))
                },
            ),
        }
    }

    pub(super) fn policy(&self) -> Result<Policy, &'static str> {
        Policy::read(&self.record("", Field::Policy)?)
    }

    pub(super) fn submit(
        &self,
        user: &str,
        pixels: &mut [u8],
        review: bool,
        time: u64,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<u8, &'static str> {
        let record = self.record(user, Field::Avatar)?;
        let previous = record.read()?.unwrap_or_default();
        let portrait = Portrait::parse(&previous)?;
        if portrait.pending.is_some() || portrait.until > time {
            return Ok(0);
        }
        let mut id = [0; 16];
        let mut bytes = if review {
            SystemRandom::new()
                .fill(&mut id)
                .map_err(|_| "account_unavailable")?;
            Portrait::encode(
                ReviewState::Pending,
                cooldown(time),
                portrait.published,
                Some((&id, pixels)),
            )
        } else {
            Portrait::encode(ReviewState::Published, cooldown(time), pixels, None)
        };
        record.write(&mut bytes, check)?;
        Ok(if review { 2 } else { 1 })
    }

    pub(in crate::accounts::users) fn withdraw(
        &self,
        user: &str,
        id: &[u8; 16],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<bool, &'static str> {
        self.locked(|| {
            let record = self.record(user, Field::Avatar)?;
            let bytes = record.read()?.unwrap_or_default();
            let portrait = Portrait::parse(&bytes)?;
            if !portrait.pending.is_some_and(|(selected, _)| selected == id) {
                return Ok(false);
            }
            let mut next = Portrait::encode(
                ReviewState::Withdrawn,
                portrait.until,
                portrait.published,
                None,
            );
            record.write(&mut next, check)?;
            Ok(true)
        })
    }

    pub(super) fn update_nickname(
        &self,
        user: &str,
        incoming: &[u8],
        policy: &Policy,
        time: u64,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(u8, bool), &'static str> {
        let record = self.record(user, Field::Nickname)?;
        let previous = record.read()?.unwrap_or_default();
        let (state, until) = nickname_state(&previous)?;
        if until > time {
            return Ok((0, false));
        }
        let name = std::str::from_utf8(stored_nickname(incoming).ok_or("account_profile_invalid")?)
            .map_err(|_| "account_profile_invalid")?;
        let blocked = policy.blocks(name);
        let mut value = Zeroizing::new(vec![0; NICKNAME_RECORD_BYTES]);
        if blocked {
            if !previous.is_empty() {
                value.copy_from_slice(&previous[..NICKNAME_RECORD_BYTES]);
            }
        } else {
            value.copy_from_slice(incoming);
        }
        if !blocked
            && state == ReviewState::Published
            && previous[..NICKNAME_RECORD_BYTES] == *incoming
        {
            return Ok((1, false));
        }
        value.push(if blocked {
            ReviewState::Rejected
        } else {
            ReviewState::Published
        } as u8);
        value.extend(cooldown(time).to_be_bytes());
        record.write(&mut value, check)?;
        Ok((u8::from(!blocked), true))
    }

    // Authenticate and validate once. Drop the pixels before reading the
    // nickname or moving on to another account.
    fn pending_avatar(&self, user: &str) -> Result<Option<(String, usize)>, &'static str> {
        let record = self.record(user, Field::Avatar)?;
        let Some((_, ciphertext)) = record.target.read_optional()? else {
            return Ok(None);
        };
        let bytes = record.decrypt(&ciphertext)?;
        Ok(Portrait::parse(&bytes)?
            .pending
            .map(|(id, pixels)| (encode_hex(id), pixels.len())))
    }

    pub(in crate::accounts::users) fn manage(
        &self,
        action: &ProfileModeration,
        users: &[User],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        use ProfileModeration::*;
        let missing = "profile_submission_changed";
        match action {
            Policy => {
                let record = self.record("", Field::Policy)?;
                Ok(policy_receipt(&record, &self::Policy::read(&record)?))
            }
            Configure {
                scope,
                revision,
                avatar_review,
                nickname_filter,
                words,
            } => self.locked(|| {
                let record = self.record("", Field::Policy)?;
                if scope != &encode_hex(&record.binding)
                    || self::Policy::read(&record)?.revision != *revision
                {
                    return Err("profile_policy_changed");
                }
                let next = self::Policy {
                    revision: revision
                        .checked_add(1)
                        .ok_or("profile_moderation_invalid")?,
                    avatar_review: *avatar_review,
                    nickname_filter: *nickname_filter,
                    words: words.clone(),
                };
                let mut bytes = Zeroizing::new(
                    serde_json::to_vec(&next).map_err(|_| "profile_moderation_invalid")?,
                );
                record.write(&mut bytes, check)?;
                Ok(policy_receipt(&record, &next))
            }),
            Pending => {
                let mut submissions = Vec::new();
                let mut subject = String::new();
                for user in users.iter().filter(|user| user.enabled) {
                    check()?;
                    write_user_id(&mut subject, &user.id);
                    if let Some((id, _)) = self.pending_avatar(&subject)? {
                        submissions.push(id);
                    }
                }
                Ok(json!({"submissions": submissions}))
            }
            Queue { after } => {
                const PAGE: usize = 8;
                let after = after.as_deref().and_then(parse_user_id).unwrap_or_default();
                // Order only the IDs we visit. Whether an account has a
                // submission is known only after reading its encrypted record.
                let mut ids: BinaryHeap<_> = users
                    .iter()
                    .filter(|u| u.enabled && u.id > after)
                    .map(|u| Reverse(&u.id))
                    .collect();
                let mut rows = Vec::new();
                let mut next = None;
                let mut user = String::new();
                while let Some(Reverse(id)) = ids.pop() {
                    check()?;
                    write_user_id(&mut user, id);
                    let Some((submission, bytes)) = self.pending_avatar(&user)? else {
                        continue;
                    };
                    if rows.len() == PAGE {
                        next = rows.last().map(|v: &Value| v["user"].clone());
                        break;
                    }
                    check()?;
                    let name = display_name(self, &user)?;
                    rows.push(json!({
                        "name":name.as_str(), "user":user, "submission":submission, "bytes":bytes
                    }));
                }
                Ok(json!({"items":rows,"next":next}))
            }
            Preview {
                user, submission, ..
            }
            | Decide {
                user, submission, ..
            } => {
                let action_on_submission = || {
                    let user_id = parse_user_id(user).ok_or(missing)?;
                    if !users.iter().any(|u| u.id == user_id && u.enabled) {
                        return Err(missing);
                    }
                    let record = self.record(user, Field::Avatar)?;
                    let bytes = record.read()?.ok_or(missing)?;
                    let portrait = Portrait::parse(&bytes)?;
                    let (id, pixels) = portrait
                        .pending
                        .filter(|(id, _)| encode_hex(id) == *submission)
                        .ok_or(missing)?;
                    match action {
                        Preview { offset, .. } => {
                            let chunk = pixels
                                .get(*offset..)
                                .filter(|s| !s.is_empty())
                                .ok_or(missing)?;
                            Ok(
                                json!({"submission":encode_hex(id), "offset":offset, "pixels":data_encoding::BASE64.encode(&chunk[..chunk.len().min(management::AVATAR_REVIEW_CHUNK)])}),
                            )
                        }
                        Decide { approve, .. } => {
                            let mut result = Portrait::encode(
                                if *approve {
                                    ReviewState::Published
                                } else {
                                    ReviewState::Rejected
                                },
                                portrait.until,
                                if *approve { pixels } else { portrait.published },
                                None,
                            );
                            record.write(&mut result, check)?;
                            Ok(json!({"submission":submission, "approved":approve}))
                        }
                        _ => unreachable!(),
                    }
                };
                if matches!(action, Decide { .. }) {
                    self.locked(action_on_submission)
                } else {
                    action_on_submission()
                }
            }
        }
    }
}

pub(super) struct PublishedAvatar {
    pub(super) pixels: Option<Zeroizing<Vec<u8>>>,
    pub(super) pending: bool,
}

pub(super) fn published(active: &Active, id: &str) -> Result<PublishedAvatar, &'static str> {
    let Some(mut bytes) = Record::open(active, id, Field::Avatar)?.read()? else {
        return Ok(PublishedAvatar {
            pixels: None,
            pending: false,
        });
    };
    let portrait = Portrait::parse(&bytes)?;
    let len = portrait.published.len();
    let pending = portrait.pending.is_some();
    if len == 0 {
        return Ok(PublishedAvatar {
            pixels: None,
            pending,
        });
    }
    if bytes.starts_with(&[0, 0]) {
        bytes.copy_within(HEADER..HEADER + len, 0);
        use zeroize::Zeroize;
        bytes[len..].zeroize();
        bytes.truncate(len);
    }
    Ok(PublishedAvatar {
        pixels: Some(bytes),
        pending,
    })
}

pub(super) fn nickname_state(bytes: &[u8]) -> Result<(ReviewState, u64), &'static str> {
    if bytes.is_empty() {
        return Ok((ReviewState::None, 0));
    }
    let suffix = bytes
        .get(NICKNAME_RECORD_BYTES..)
        .ok_or("account_profile_invalid")?;
    match suffix {
        [] => Ok((ReviewState::Published, 0)),
        [status, seconds @ ..] if seconds.len() == 8 && matches!(status, 1 | 3) => Ok((
            if *status == 1 {
                ReviewState::Published
            } else {
                ReviewState::Rejected
            },
            u64::from_be_bytes(seconds.try_into().unwrap()),
        )),
        _ => Err("account_profile_invalid"),
    }
}

pub(super) fn status(
    portrait: &Portrait<'_>,
    nickname: &[u8],
) -> Result<profile::Moderation, &'static str> {
    let (state, until) = nickname_state(nickname)?;
    let time = now()?;
    Ok(profile::Moderation {
        avatar: portrait.state,
        nickname: state,
        avatar_wait: remaining(portrait.until, time),
        nickname_wait: remaining(until, time),
        submission: portrait.pending.map(|(id, _)| encode_hex(id)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::users::tests::{Directory, Mail, activate, control};
    use std::sync::atomic::AtomicBool;

    #[test]
    fn equal_revisions_cannot_carry_transfer_or_profile_edits_to_another_directory() {
        use management::FileTransferPolicy::{Read, Set};
        use management::ProfileModeration::{Configure, Policy};

        let cancelled = AtomicBool::new(false);
        let control = control(&cancelled);
        let (first, second) = (Directory::new(), Directory::new());
        let (left, right) = (first.init(&control), second.init(&control));
        let source = Profiles::from(left.active().unwrap());
        let target = Profiles::from(right.active().unwrap());
        let check = || Ok(());
        let file = source.manage_transfer(&Read, &check).unwrap();
        let profile = source.manage(&Policy, &[], &check).unwrap();
        let file_change = Set {
            scope: file["scope"].as_str().unwrap().to_owned(),
            revision: 0,
            enabled: false,
            max_bytes: "8192".into(),
        };
        let profile_change = Configure {
            scope: profile["scope"].as_str().unwrap().to_owned(),
            revision: 0,
            avatar_review: true,
            nickname_filter: false,
            words: vec![],
        };
        assert_ne!(file["scope"], profile["scope"]);
        assert_eq!(
            target.manage_transfer(&file_change, &check),
            Err("file_transfer_policy_changed")
        );
        assert_eq!(
            target.manage(&profile_change, &[], &check),
            Err("profile_policy_changed")
        );
        assert_eq!(
            target.manage_transfer(&Read, &check).unwrap()["revision"],
            0
        );
        assert_eq!(target.manage(&Policy, &[], &check).unwrap()["revision"], 0);
        assert_eq!(
            source.manage_transfer(&file_change, &check).unwrap()["scope"],
            file["scope"]
        );
        assert_eq!(
            source.manage(&profile_change, &[], &check).unwrap()["scope"],
            profile["scope"]
        );
        left.close().unwrap();
        right.close().unwrap();
    }

    #[cfg(feature = "sqlcipher")]
    #[test]
    fn server_file_transfer_policy_rechecks_live_limit_and_persists_switch() {
        use management::FileTransferPolicy::{Read, Set};
        let directory = Directory::new();
        let cancelled = AtomicBool::new(false);
        let control = control(&cancelled);
        let owner = directory.init(&control);
        let hash = owner.selection().unwrap().record_hash;
        let profiles = Profiles::from(owner.active().unwrap());
        let read = profiles.transfer_reader().unwrap();
        let initial = profiles.manage_transfer(&Read, &|| Ok(())).unwrap();
        let change = |revision, enabled, max: &str| {
            profiles.manage_transfer(
                &Set {
                    scope: initial["scope"].as_str().unwrap().to_owned(),
                    revision,
                    enabled,
                    max_bytes: max.into(),
                },
                &|| Ok(()),
            )
        };
        assert_eq!(read().unwrap().bytes, Some(1 << 30));
        assert_eq!(
            change(0, true, "18446744073709551616"),
            Err("file_transfer_limit_invalid")
        );
        assert_eq!(change(0, true, "0"), Err("file_transfer_limit_invalid"));
        change(0, true, "4294967315").unwrap();
        assert_eq!(read().unwrap().bytes, Some(4294967315));
        assert_eq!(change(0, false, "1"), Err("file_transfer_policy_changed"));
        let committing = read().unwrap();
        assert_eq!(change(1, false, "1"), Err("account_busy"));
        drop(committing);
        let saved = change(1, false, "18446744073709551615").unwrap();
        assert_eq!(read().unwrap().bytes, None);
        drop(read);
        owner.close().unwrap();
        let reopened = directory.open(&hash, &control);
        assert_eq!(
            Profiles::from(reopened.active().unwrap())
                .manage_transfer(&Read, &|| Ok(()))
                .unwrap(),
            saved
        );
    }

    #[test]
    fn profile_moderation_switches_persist_and_decisions_bind_all_frames() {
        let directory = Directory::new();
        let cancelled = AtomicBool::new(false);
        let control = control(&cancelled);
        let mut owner = directory.init(&control);
        let (user, _) = activate(
            &mut owner,
            &mut Mail::new(),
            "reader@example.test",
            &control,
        );
        let hash = owner.selection().unwrap().record_hash;
        let active = owner.active().unwrap();
        let store = Profiles::from(active);
        let check = || Ok(());
        let manage = |action| store.manage(&action, &active.users, &check);
        let initial = manage(ProfileModeration::Policy).unwrap();
        let configure = |revision, avatar_review, nickname_filter| ProfileModeration::Configure {
            scope: initial["scope"].as_str().unwrap().to_owned(),
            revision,
            avatar_review,
            nickname_filter,
            words: vec!["Example".into()],
        };
        let queue = || manage(ProfileModeration::Queue { after: None }).unwrap();
        let id = || {
            queue()["items"][0]["submission"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let decide = |submission, approve| {
            manage(ProfileModeration::Decide {
                user: user.clone(),
                submission,
                approve,
            })
        };
        let mut original = vec![1; avatar::FRAME_BYTES];
        original[..2].copy_from_slice(&100u16.to_be_bytes());
        let mut candidate = original.repeat(2);
        candidate[avatar::FRAME_BYTES + 2] = 9;
        let time = Cell::new(now().unwrap());
        let submit = |data: &mut [u8]| {
            store
                .locked(|| {
                    store.submit(
                        &user,
                        data,
                        store.policy()?.avatar_review,
                        time.get(),
                        &check,
                    )
                })
                .unwrap()
        };
        assert_eq!(submit(&mut original.clone()), 1);
        assert!(store.policy().unwrap().blocks("X OFFICIAL support"));
        manage(configure(0, true, false)).unwrap();
        assert!(!store.policy().unwrap().blocks("ExAmple"));
        assert_eq!(submit(&mut candidate.clone()), 0);
        time.set(time.get() + 60);
        assert_eq!(submit(&mut candidate.clone()), 2);
        let first = id();
        let queue_action = ProfileModeration::Queue { after: None };
        assert_eq!(
            store.manage(&queue_action, &active.users, &|| Err("cancelled")),
            Err("cancelled")
        );
        let after = ProfileModeration::Queue {
            after: Some(user.clone()),
        };
        assert_eq!(
            store.manage(&after, &active.users, &|| panic!("cursor already passed")),
            Ok(json!({"items":[], "next":null}))
        );
        assert_eq!(
            manage(ProfileModeration::Pending).unwrap(),
            json!({"submissions":[first]})
        );
        assert_eq!(submit(&mut candidate.clone()), 0);
        assert!(
            store
                .withdraw(
                    &user,
                    &ekdys_core::encoding::parse_hex(&first).unwrap(),
                    &check
                )
                .unwrap()
        );
        assert_eq!(submit(&mut candidate.clone()), 0);
        time.set(time.get() + 60);
        assert_eq!(submit(&mut candidate.clone()), 2);
        let second = id();
        assert_eq!(
            manage(ProfileModeration::Pending).unwrap(),
            json!({"submissions":[second]})
        );
        assert_ne!(first, second);
        assert!(decide(first, true).is_err());
        assert_eq!(
            published(active, &user)
                .unwrap()
                .pixels
                .as_deref()
                .unwrap()
                .as_slice(),
            original
        );
        manage(configure(1, false, true)).unwrap();
        assert!(manage(configure(1, true, false)).is_err());
        assert!(store.policy().unwrap().blocks("My Ｅx AmPle"));
        assert_eq!(id(), second);
        for (index, chunk) in candidate
            .chunks(management::AVATAR_REVIEW_CHUNK)
            .enumerate()
        {
            let receipt = manage(ProfileModeration::Preview {
                user: user.clone(),
                submission: second.clone(),
                offset: index * management::AVATAR_REVIEW_CHUNK,
            })
            .unwrap();
            assert_eq!(
                data_encoding::BASE64
                    .decode(receipt["pixels"].as_str().unwrap().as_bytes())
                    .unwrap(),
                chunk
            );
            assert!(management::response(&[7; 32], &receipt, management::MAX_BYTES).is_ok());
        }
        decide(second, true).unwrap();
        assert!(queue()["items"].as_array().unwrap().is_empty());
        assert_eq!(
            published(active, &user).unwrap().pixels.unwrap().as_slice(),
            candidate
        );
        manage(configure(2, true, true)).unwrap();
        time.set(time.get() + 60);
        assert_eq!(submit(&mut original.clone()), 2);
        decide(id(), false).unwrap();
        assert_eq!(
            published(active, &user).unwrap().pixels.unwrap().as_slice(),
            candidate
        );
        let name_record = |value: &str| {
            let mut input = vec![0; NICKNAME_RECORD_BYTES];
            input[0] = value.len() as u8;
            input[1..1 + value.len()].copy_from_slice(value.as_bytes());
            input
        };
        let update = |name, time| {
            store
                .locked(|| {
                    store.update_nickname(&user, &name_record(name), &store.policy()?, time, &check)
                })
                .unwrap()
        };
        assert_eq!(update("River", 100), (1, true));
        assert_eq!(update("EXAMPLE", 159), (0, false));
        assert_eq!(update("EXAMPLE", 160), (0, true));
        let stored = store
            .record(&user, Field::Nickname)
            .unwrap()
            .read()
            .unwrap()
            .unwrap();
        assert_eq!(stored_nickname(&stored), Some("River".as_bytes()));
        assert!(nickname_state(&stored).unwrap() == (ReviewState::Rejected, 220));
        assert_eq!(update("Brook", 219), (0, false));
        assert_eq!(update("Brook", 220), (1, true));
        owner.close().unwrap();
        let reopened = directory.open(&hash, &control);
        let policy = Profiles::from(reopened.active().unwrap()).policy().unwrap();
        assert!(policy.avatar_review && policy.nickname_filter && policy.blocks("example"));
    }
}
