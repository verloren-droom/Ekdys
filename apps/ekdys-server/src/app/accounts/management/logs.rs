//! A supervisor owns one encrypted journal. Reads and writes touch one page at a time.
mod cleanup;
mod files;

use ekdys_core::encoding::{decode_hex, encode_hex};
use ekdys_peer::account::management::{self, LogPage, MAX_BYTES};
use ekdys_private::envelope::{ConfidentialKey, OVERHEAD_BYTES};
use ring::{digest, hmac};
use serde_json::{Value, json};
use std::{fs::File, io::Write, num::NonZeroU64, path::Path, time::Instant};
use zeroize::Zeroizing;

const UNAVAILABLE: &str = "management_log_unavailable";
const DOMAIN: &[u8] = b"Ekdys administrator service logs\0\x01";

#[derive(Default, serde::Deserialize, serde::Serialize)]
struct Page {
    sequence: u64,
    entries: Vec<Value>,
}

pub(super) struct Journal {
    directory: files::Directory,
    key: ConfidentialKey,
    context: digest::Context,
    first: u64,
    last: u64,
    retain: NonZeroU64,
    revision: u64,
    write_failed: bool,
}

// Select only protocol tags. In particular, mail and plugin payloads must not be serialized for logging.
pub(super) fn action_name(action: &management::Action) -> String {
    use ekdys_peer::account::{announcement, registration};
    use management::{Action, Maintenance, ProfileModeration};
    let operation = match action {
        Action::Registration(change) => match change {
            registration::Change::GetPolicy => "get-policy",
            registration::Change::GetMailDomains => "get-mail-domains",
            registration::Change::SetMailDomains { .. } => "set-mail-domains",
            registration::Change::GetPendingCount => "pending-count",
            registration::Change::List { .. } => "list",
            registration::Change::Require { .. } => "require",
            registration::Change::Decide { approved: true, .. } => "approve",
            registration::Change::Decide { .. } => "reject",
            registration::Change::GetMailTemplate => "get-mail-template",
            registration::Change::SetMailTemplate { .. } => "set-mail-template",
            registration::Change::GetMailSender => "get-mail-sender",
            registration::Change::SetMailSender { .. } => "set-mail-sender",
        },
        Action::Announcement(change) => match change {
            announcement::Change::Create { .. } => "create",
            announcement::Change::Remove { .. } => "remove",
            announcement::Change::List => "list",
        },
        Action::ProfileModeration(change) => match change {
            ProfileModeration::Policy => "policy",
            ProfileModeration::Pending => "pending",
            ProfileModeration::Configure { .. } => "configure",
            ProfileModeration::Queue { .. } => "queue",
            ProfileModeration::Preview { .. } => "preview",
            ProfileModeration::Decide { .. } => "decide",
        },
        Action::Maintenance(change) => match change {
            Maintenance::List => "list",
            Maintenance::Cancel { .. } => "cancel",
            Maintenance::Save { .. } => "save",
        },
        Action::PluginStorage(change) => match change.operation {
            management::PluginStorageOperation::Inspect => "inspect",
            management::PluginStorageOperation::ClearCache => "clear-cache",
            management::PluginStorageOperation::DeleteData => "delete-data",
        },
        Action::NetworkPolicy(_) | Action::FileTransferPolicy(_) | Action::RuntimePolicy(_) => {
            if action.changes_state() {
                "set"
            } else {
                "read"
            }
        }
        _ => return action.name(),
    };
    format!("{}.{}", action.name(), operation)
}

pub(super) fn log_key(root: &[u8; 32]) -> ConfidentialKey {
    let key = hmac::Key::new(hmac::HMAC_SHA256, root);
    let mut bytes = Zeroizing::new([0; 32]);
    bytes.copy_from_slice(hmac::sign(&key, DOMAIN).as_ref());
    ConfidentialKey::new(bytes)
}

impl Journal {
    pub(super) fn open(
        record: &Path,
        key: ConfidentialKey,
        deployment: &[u8; 32],
        administrator: &str,
        retain: NonZeroU64,
    ) -> Result<Self, &'static str> {
        let directory = files::Directory::open(record)?;
        let (first, last) = directory.range()?;
        let mut context = digest::Context::new(&digest::SHA256);
        context.update(deployment);
        context.update(administrator.as_bytes());
        let journal = Self {
            directory,
            key,
            context,
            first,
            last,
            retain,
            revision: 0,
            write_failed: false,
        };
        if last > 0 {
            journal.read(last)?;
        }
        Ok(journal)
    }

    fn binding(&self, page: u64) -> [u8; 32] {
        let mut context = self.context.clone();
        context.update(&page.to_be_bytes());
        context.finish().as_ref().try_into().expect("SHA256 size")
    }

    fn read(&self, page: u64) -> Result<(File, Page), &'static str> {
        let (file, encoded) = self.directory.page(page)?.read()?;
        let mut record = Zeroizing::new(vec![0; encoded.len() / 2]);
        decode_hex(&encoded, &mut record).ok_or(UNAVAILABLE)?;
        let body = self
            .key
            .open_record(DOMAIN, &self.binding(page), &mut record)
            .map_err(|_| UNAVAILABLE)?;
        let entries = serde_json::from_slice(body).map_err(|_| UNAVAILABLE)?;
        Ok((file, entries))
    }

    pub(super) fn query(&self, request: LogPage, deadline: Instant) -> Value {
        if request.before.is_none() && request.revision == Some(self.revision) {
            return json!({"state":"logs-current"});
        }
        let newest = match request.before {
            None => self.last,
            Some(before) if before.get() > self.first && before.get() <= self.last => {
                before.get() - 1
            }
            Some(_) => return json!({"state":"rejected","code":"management_log_expired"}),
        };
        let matches = cleanup::matcher(&request.filter);
        let mut entries = Vec::new();
        let mut page = 0;
        let mut more = false;
        for number in cleanup::search_range(&request.filter, self.first, newest).rev() {
            if Instant::now() >= deadline {
                return json!({"state":"rejected","code":"management_deadline"});
            }
            let Ok((_, rows)) = self.read(number) else {
                if page != 0 {
                    // Keep newer events readable. The next request reports the damaged page.
                    more = true;
                    break;
                }
                return json!({"state":"rejected","code":UNAVAILABLE});
            };
            let mut found = rows.entries.into_iter().rev().filter(&matches).peekable();
            if found.peek().is_none() {
                continue;
            }
            if page != 0 {
                more = true;
                break;
            }
            page = number;
            entries.extend(found);
        }
        json!({"state":"logs","page":page,"more":more,"revision":self.revision,
               "writeFailed":self.write_failed,"entries":entries})
    }

    pub(super) fn record(&mut self, entry: Value) {
        if let Err(code) = self.append(entry) {
            if !self.write_failed {
                let _ = writeln!(std::io::stderr().lock(), "{code}");
            }
            self.write_failed = true;
        }
    }

    fn append(&mut self, entry: Value) -> Result<(), &'static str> {
        // A failed write also changes what the administrator must see.
        self.revision += 1;
        let mut page = self.last.max(1);
        let mut data = if self.last == 0 {
            Page::default()
        } else {
            self.read(page)?.1
        };
        let mut entry = entry;
        data.sequence = data.sequence.checked_add(1).ok_or(UNAVAILABLE)?;
        entry["id"] = format!("{}.{}", page, data.sequence).into();
        data.entries.push(entry);
        // Both booleans use their longest spelling, even when retention later changes.
        let header = json!({"state":"logs","page":u64::MAX,"more":false,"writeFailed":false,
                            "entries":[],"revision":u64::MAX,"pollAfterMs":u64::MAX});
        let overhead = management::response(&[0; 32], &header, MAX_BYTES)?.len() - 2;
        let mut bytes = Zeroizing::new(serde_json::to_vec(&data).map_err(|_| UNAVAILABLE)?);
        if bytes.len() + overhead > MAX_BYTES {
            if data.entries.len() == 1 {
                return Err(UNAVAILABLE);
            }
            page = page.checked_add(1).ok_or(UNAVAILABLE)?;
            let mut newest = data.entries.pop().ok_or(UNAVAILABLE)?;
            newest["id"] = format!("{page}.1").into();
            bytes = Zeroizing::new(
                serde_json::to_vec(&Page {
                    sequence: 1,
                    entries: vec![newest],
                })
                .map_err(|_| UNAVAILABLE)?,
            );
            if bytes.len() + overhead > MAX_BYTES {
                return Err(UNAVAILABLE);
            }
            // Finish a previous committed rotation before allocating another page.
            if self.write_failed {
                self.prune()?;
            }
        }
        self.write(page, &mut bytes, &|| Ok(()))?;
        if page > self.last {
            self.last = page;
        }
        self.prune()
    }

    fn prune(&mut self) -> Result<(), &'static str> {
        while self.last.saturating_sub(self.first) >= self.retain.get() {
            let (file, _) = self.read(self.first)?;
            self.directory.page(self.first)?.remove_verified(&file)?;
            self.first += 1;
        }
        Ok(())
    }

    fn write(
        &self,
        page: u64,
        bytes: &mut [u8],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let mut sealed = vec![0; bytes.len() + OVERHEAD_BYTES];
        self.key
            .seal_payload(DOMAIN, &self.binding(page), bytes, &mut sealed)
            .map_err(|_| UNAVAILABLE)?;
        let target = self.directory.page(page)?;
        let encoded = encode_hex(&sealed);
        if page <= self.last {
            target.replace_checked(encoded.as_bytes(), check)?;
        } else {
            target.create_checked(encoded.as_bytes(), check)?;
        }
        Ok(())
    }

    pub(super) fn close(&self) -> Result<(), &'static str> {
        self.directory.close()
    }
}

#[cfg(test)]
mod tests;
