//! The deployment controller selects the same encrypted snapshot for both services.
use crate::private_file::{Role, Target};
use ekdys_core::encoding::{decode_hex, encode_hex, parse_hex};
use ekdys_peer::account::announcement::{
    self, Announcement, Change, Delivery, History, Poll, Style, Summary, Trigger,
};
use ekdys_private::envelope::ConfidentialKey;
use ring::digest::{Context, SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

const DOMAIN: &[u8] = b"Ekdys deployment announcement\0\x01";
const OVERHEAD: usize = 48;
const MAX_SNAPSHOT_BYTES: usize = 80 * 1024;
const MAX_ACCOUNTS: usize = super::users::CAPACITY;
const DAY: u64 = 86_400_000;
pub(crate) const CIPHERTEXT_CHARS: usize = (MAX_SNAPSHOT_BYTES + OVERHEAD) * 2;

pub(super) fn now() -> Result<u64, &'static str> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "announcement_clock")?;
    let millis = u64::try_from(elapsed.as_millis()).map_err(|_| "announcement_clock")?;
    if !(1..=announcement::MAX_TIME).contains(&millis) {
        return Err("announcement_clock");
    }
    Ok(millis)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u8,
    rules: Vec<Rule>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    id: String,
    style: Style,
    title: String,
    text: String,
    trigger: Trigger,
    at: Option<u64>,
    #[serde(deserialize_with = "announcement::read_recipients")]
    recipients: Option<Vec<String>>,
    created: u64,
    seen: BTreeMap<String, u64>,
}

impl Rule {
    fn occurrence(&self, time: u64, connected: u64) -> Option<u64> {
        let start = self.at.unwrap_or(self.created);
        if time < start || (self.trigger == Trigger::FirstConnection && connected < self.created) {
            return None;
        }
        Some(if self.trigger == Trigger::Daily {
            start + (time - start) / DAY * DAY
        } else {
            start
        })
    }

    fn for_user(&self, user: &str) -> bool {
        self.recipients
            .as_ref()
            .is_none_or(|ids| ids.iter().any(|id| id.strip_prefix("user:") == Some(user)))
    }

    fn preview(&self) -> Value {
        json!({
            "id":self.id,"style":self.style,"trigger":self.trigger,"at":self.at,
            "recipientCount":self.recipients.as_ref().map(Vec::len),
            "title":self.title,
            "preview":self.text.split_whitespace().flat_map(|word| word.chars().chain([' ']))
                .take(12).collect::<String>().trim_end(),
        })
    }

    fn notice(&self, id: String, published_at: u64) -> Announcement {
        Announcement {
            id,
            published_at,
            style: self.style,
            title: self.title.clone(),
            text: self.text.clone(),
        }
    }
}

#[derive(PartialEq, Eq)]
pub(super) struct Offer {
    rule: String,
    occurrence: u64,
    id: String,
}

impl Offer {
    fn new(rule: &Rule, occurrence: u64) -> Self {
        let mut digest = Context::new(&SHA256);
        digest.update(b"Ekdys announcement occurrence\0\x01");
        digest.update(rule.id.as_bytes());
        digest.update(&occurrence.to_be_bytes());
        let id = encode_hex(&digest.finish().as_ref()[..16]);
        Self {
            rule: rule.id.clone(),
            occurrence,
            id,
        }
    }
}

pub struct Announcements {
    target: Target,
    key: ConfidentialKey,
    deployment: [u8; 32],
}

impl Announcements {
    fn select(
        path: &Path,
        deployment: &str,
        key: Zeroizing<[u8; 32]>,
    ) -> Result<Self, &'static str> {
        let deployment = parse_hex(deployment)
            .filter(|id| *id != [0; 32])
            .ok_or("announcement_deployment_invalid")?;
        let key = ConfidentialKey::new(key);
        if key.matches_key(&[0; 32]) {
            return Err("announcement_key_invalid");
        }
        Ok(Self {
            target: Target::open(path, Role::Announcements)?,
            key,
            deployment,
        })
    }

    pub fn initialize(
        path: &Path,
        deployment: &str,
        key: Zeroizing<[u8; 32]>,
    ) -> Result<(), &'static str> {
        let owner = Self::select(path, deployment, key)?;
        let sealed = owner.seal(&Snapshot {
            version: 1,
            rules: Vec::new(),
        })?;
        owner.target.lock()?;
        let result = owner.target.create(sealed.as_bytes());
        owner.target.release().and(result)
    }

    pub fn open(
        path: &Path,
        deployment: &str,
        key: Zeroizing<[u8; 32]>,
    ) -> Result<Self, &'static str> {
        let owner = Self::select(path, deployment, key)?;
        owner.read()?;
        Ok(owner)
    }

    fn read(&self) -> Result<Snapshot, &'static str> {
        let (_, body) = self.target.read()?;
        let length = body.len() / 2;
        if length <= OVERHEAD || body.len() != length * 2 {
            return Err("announcement_invalid");
        }
        let mut ciphertext = vec![0; length];
        decode_hex(&body, &mut ciphertext).ok_or("announcement_invalid")?;
        let mut plaintext = Zeroizing::new(vec![0; length - 32]);
        let body = self
            .key
            .open_payload(DOMAIN, &self.deployment, &ciphertext, &mut plaintext)
            .map_err(|_| "announcement_invalid")?;
        let ekdys_core::JsonObject(snapshot): ekdys_core::JsonObject<Snapshot> =
            serde_json::from_slice(body).map_err(|_| "announcement_invalid")?;
        let mut ids = BTreeSet::new();
        if snapshot.version != 1 || snapshot.rules.len() > announcement::MAX_RULES {
            return Err("announcement_invalid");
        }
        for rule in &snapshot.rules {
            announcement::validate_text(rule.style, &rule.text)?;
            announcement::validate_title(&rule.title)?;
            announcement::validate_audience(rule.recipients.as_deref(), MAX_ACCOUNTS)?;
            rule.trigger.validate(rule.at)?;
            if !announcement::valid_id(&rule.id)
                || !ids.insert(&rule.id)
                || !(1..=announcement::MAX_TIME).contains(&rule.created)
                || rule.at.is_some_and(|at| at <= rule.created)
                || rule.seen.len() > MAX_ACCOUNTS
                || rule.seen.iter().any(|(user, occurrence)| {
                    !announcement::valid_id(user)
                        || !rule.for_user(user)
                        || rule.occurrence(*occurrence, *occurrence) != Some(*occurrence)
                })
            {
                return Err("announcement_invalid");
            }
        }
        Ok(snapshot)
    }

    pub fn change(
        &self,
        change: Change,
        current: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        self.change_selected(change, None, None, current)
    }

    pub fn change_selected(
        &self,
        change: Change,
        previous: Option<&str>,
        captured: Option<&[String]>,
        current: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        change.validate()?;
        announcement::validate_audience(captured, MAX_ACCOUNTS)?;
        if captured.is_some() && !matches!(change, Change::Create { .. }) {
            return Err("announcement_invalid");
        }
        if previous.is_some() && !matches!(change, Change::Create { .. }) {
            return Err("announcement_invalid");
        }
        if change == Change::List {
            let rules = self
                .read()?
                .rules
                .iter()
                .map(Rule::preview)
                .collect::<Vec<_>>();
            current()?;
            return Ok(json!({"state":"listed","rules":rules}));
        }
        self.update(current, |snapshot| {
            if let Some(previous) = previous {
                let Some(index) = snapshot.rules.iter().position(|rule| rule.id == previous) else {
                    return Ok((
                        json!({"state":"rejected","code":"announcement_missing"}),
                        false,
                    ));
                };
                snapshot.rules.remove(index);
            }
            let result = match change {
                Change::List => unreachable!("list handled above"),
                Change::Remove { id } => {
                    let Some(index) = snapshot.rules.iter().position(|rule| rule.id == id) else {
                        return Ok((
                            json!({"state":"rejected","code":"announcement_missing"}),
                            false,
                        ));
                    };
                    snapshot.rules.remove(index);
                    json!({"state":"removed","id":id})
                }
                Change::Create {
                    style,
                    title,
                    text,
                    trigger,
                    at,
                    recipients,
                } => {
                    if snapshot.rules.len() == announcement::MAX_RULES {
                        return Ok((
                            json!({"state":"rejected","code":"announcement_capacity"}),
                            false,
                        ));
                    }
                    let created = now()?;
                    if at.is_some_and(|at| at <= created) {
                        return Ok((
                            json!({"state":"rejected","code":"announcement_schedule_elapsed"}),
                            false,
                        ));
                    }
                    let mut id = [0; 16];
                    SystemRandom::new()
                        .fill(&mut id)
                        .map_err(|_| "announcement_random")?;
                    let id = encode_hex(&id);
                    if !announcement::valid_id(&id)
                        || snapshot.rules.iter().any(|rule| rule.id == id)
                    {
                        return Err("announcement_random");
                    }
                    let result = json!({"state":"created","id":id});
                    snapshot.rules.push(Rule {
                        id,
                        style,
                        title,
                        text,
                        trigger,
                        at,
                        recipients: captured.map(<[String]>::to_vec).or(recipients),
                        created,
                        seen: BTreeMap::new(),
                    });
                    result
                }
            };
            Ok((result, true))
        })
    }

    pub fn confirmed_count(&self, id: &str, users: &[String]) -> Result<usize, &'static str> {
        let snapshot = self.read()?;
        let rule = snapshot
            .rules
            .iter()
            .find(|r| r.id == id)
            .ok_or("announcement_missing")?;
        Ok(users
            .iter()
            .filter(|user| {
                user.strip_prefix("user:")
                    .is_some_and(|id| rule.seen.contains_key(id))
            })
            .count())
    }

    pub(super) fn poll(
        &self,
        poll: &Poll,
        user: &[u8; 16],
        connected: Result<u64, &'static str>,
        offered: &mut Option<Offer>,
        current: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Delivery, &'static str> {
        let connected = connected.map_err(|_| "announcement_poll_failed")?;
        let confirming = offered
            .as_ref()
            .is_some_and(|offer| poll.ack.as_ref() == Some(&offer.id));
        self.delivery(poll, user, connected, offered, current)
            .or_else(|error| {
                // Clearing the offer means its acknowledgement already finished.
                // A read failure before that point cannot turn into a commit.
                let unknown = error.contains("unknown") || (confirming && offered.is_none());
                if error.contains("cleanup_failed") {
                    return Err(if unknown {
                        "announcement_unknown_cleanup_failed"
                    } else {
                        "announcement_cleanup_failed"
                    });
                }
                if unknown {
                    return Err("announcement_unknown");
                }
                current()?;
                Err("announcement_poll_failed")
            })
    }

    fn delivery(
        &self,
        poll: &Poll,
        user: &[u8; 16],
        connected: u64,
        offered: &mut Option<Offer>,
        current: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Delivery, &'static str> {
        let user = encode_hex(user);
        if let Some(history) = &poll.history {
            let snapshot = self.read()?;
            let time = now()?;
            let mut eligible: Vec<_> = snapshot
                .rules
                .iter()
                .rev()
                .filter(|rule| rule.for_user(&user))
                .filter_map(|rule| rule.occurrence(time, connected).map(|at| (rule, at)))
                .collect();
            let history = if let Some(id) = &history.rule {
                let notice = eligible
                    .into_iter()
                    .find(|(rule, _)| &rule.id == id)
                    .map(|(rule, at)| rule.notice(rule.id.clone(), at));
                History {
                    entries: Vec::new(),
                    notice,
                }
            } else {
                eligible.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
                History {
                    notice: None,
                    entries: eligible
                        .into_iter()
                        .map(|(rule, published_at)| Summary {
                            id: rule.id.clone(),
                            title: rule.title.clone(),
                            published_at,
                        })
                        .collect(),
                }
            };
            current()?;
            return Ok(Delivery {
                history: Some(history),
                ..Delivery::default()
            });
        }
        if let Some(offer) = offered
            .as_ref()
            .filter(|offer| poll.ack.as_ref() == Some(&offer.id))
        {
            self.update(current, |snapshot| {
                let Some(rule) = snapshot
                    .rules
                    .iter_mut()
                    .find(|rule| rule.id == offer.rule && rule.for_user(&user))
                else {
                    return Ok(((), false));
                };
                if rule
                    .seen
                    .get(&user)
                    .is_some_and(|seen| *seen >= offer.occurrence)
                {
                    return Ok(((), false));
                }
                if rule.seen.len() >= MAX_ACCOUNTS && !rule.seen.contains_key(&user) {
                    return Err("announcement_account_capacity");
                }
                rule.seen.insert(user.clone(), offer.occurrence);
                Ok(((), true))
            })?;
            *offered = None;
        }
        let snapshot = self.read()?;
        let time = now()?;
        let mut next = None;
        for rule in &snapshot.rules {
            if !rule.for_user(&user) {
                continue;
            }
            let Some(occurrence) = rule.occurrence(time, connected) else {
                continue;
            };
            let offer = Offer::new(rule, occurrence);
            if poll.showing.as_ref() == Some(&offer.id) {
                return Ok(Delivery {
                    active: true,
                    ..Delivery::default()
                });
            }
            if next.is_none() && rule.seen.get(&user).is_none_or(|seen| *seen < occurrence) {
                next = Some((rule, offer));
            }
        }
        let notice = next.map(|(rule, offer)| {
            let notice = rule.notice(offer.id.clone(), offer.occurrence);
            *offered = Some(offer);
            notice
        });
        Ok(Delivery {
            notice,
            ..Delivery::default()
        })
    }

    fn update<T>(
        &self,
        current: &dyn Fn() -> Result<(), &'static str>,
        edit: impl FnOnce(&mut Snapshot) -> Result<(T, bool), &'static str>,
    ) -> Result<T, &'static str> {
        self.target.lock()?;
        let result = (|| {
            current()?;
            let mut snapshot = self.read()?;
            let (result, changed) = edit(&mut snapshot)?;
            if changed {
                self.target
                    .replace_checked(self.seal(&snapshot)?.as_bytes(), current)?;
            }
            current().map_err(|_| {
                if changed {
                    "announcement_unknown"
                } else {
                    "announcement_cancelled"
                }
            })?;
            Ok(result)
        })();
        self.target
            .release()
            .map_err(|_| "announcement_unknown_cleanup_failed")?;
        result
    }

    fn seal(&self, snapshot: &Snapshot) -> Result<String, &'static str> {
        let mut body =
            Zeroizing::new(serde_json::to_vec(snapshot).map_err(|_| "announcement_invalid")?);
        if body.len() > MAX_SNAPSHOT_BYTES {
            return Err("announcement_invalid");
        }
        let mut ciphertext = vec![0; body.len() + OVERHEAD];
        self.key
            .seal_payload(DOMAIN, &self.deployment, &mut body, &mut ciphertext)
            .map_err(|_| "announcement_invalid")?;
        Ok(encode_hex(&ciphertext))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn announcement_creation_requires_an_explicit_audience() {
        let mut request = serde_json::json!({
            "operation": "create",
            "style": "dialog",
            "title": "Fixture title",
            "text": "fixture",
            "trigger": "immediate",
        });
        assert!(serde_json::from_value::<Change>(request.clone()).is_err());
        request["recipients"] = serde_json::Value::Null;
        assert!(matches!(
            serde_json::from_value::<Change>(request),
            Ok(Change::Create {
                recipients: None,
                ..
            })
        ));
    }

    #[test]
    fn polling_preserves_storage_failure_and_recovers_after_restoring_the_snapshot() {
        let directory = crate::accounts::tests::Directory::new();
        let path = directory.path().with_file_name("announcements.enc");
        let deployment = "a".repeat(64);
        let key = || Zeroizing::new([7; 32]);
        Announcements::initialize(&path, &deployment, key()).unwrap();
        let owner = Announcements::open(&path, &deployment, key()).unwrap();
        let record = std::fs::read(&path).unwrap();
        let mut offer = None;
        let current = || Ok(());
        let poll = Poll::default();
        let user = [3; 16];
        assert!(matches!(
            owner.poll(
                &poll,
                &user,
                Err("announcement_clock"),
                &mut offer,
                &current
            ),
            Err("announcement_poll_failed")
        ));
        std::fs::write(&path, b"invalid fixture").unwrap();
        assert!(matches!(
            owner.poll(&poll, &user, now(), &mut offer, &current),
            Err("announcement_poll_failed")
        ));
        let id = "1".repeat(32);
        offer = Some(Offer {
            id: id.clone(),
            rule: "2".repeat(32),
            occurrence: 1,
        });
        let ack = Poll {
            ack: Some(id),
            ..Poll::default()
        };
        assert!(matches!(
            owner.poll(&ack, &user, now(), &mut offer, &current),
            Err("announcement_poll_failed")
        ));
        assert!(offer.is_some());
        std::fs::write(&path, record).unwrap();
        assert!(
            owner
                .poll(&poll, &user, now(), &mut offer, &current)
                .unwrap()
                .notice
                .is_none()
        );
    }

    #[test]
    fn rules_only_offer_due_occurrences_and_first_connections() {
        let mut rule = Rule {
            id: "d".repeat(32),
            style: Style::Dialog,
            title: "Fixture title".into(),
            text: "fixture".into(),
            trigger: Trigger::Scheduled,
            at: Some(200),
            recipients: None,
            created: 100,
            seen: BTreeMap::new(),
        };
        assert_eq!(rule.occurrence(199, 0), None);
        assert_eq!(rule.occurrence(200, 0), Some(200));
        assert_eq!(rule.occurrence(200 + DAY, 0), Some(200));
        rule.trigger = Trigger::Daily;
        assert_eq!(rule.occurrence(199, 0), None);
        assert_eq!(rule.occurrence(200 + DAY - 1, 0), Some(200));
        assert_eq!(rule.occurrence(200 + DAY, 0), Some(200 + DAY));
        assert_eq!(
            rule.occurrence(200 + DAY * 10 + 50, 0),
            Some(200 + DAY * 10)
        );
        assert_ne!(Offer::new(&rule, 200).id, Offer::new(&rule, 200 + DAY).id);
        rule.trigger = Trigger::FirstConnection;
        rule.at = None;
        assert_eq!(rule.occurrence(201, 99), None);
        assert_eq!(rule.occurrence(201, 100), Some(100));
        assert_eq!(rule.occurrence(201, 200), Some(100));
    }
}
