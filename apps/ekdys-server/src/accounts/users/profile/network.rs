//! The directory owns the encrypted deployment policy. Only a new socket consults it.
use super::*;
use ekdys_peer::admission::{Admission, Change, Settings};
use nix::{
    errno::Errno,
    fcntl::AtFlags,
    sys::stat::{Mode, SFlag, fstatat, mkdirat},
};
use serde_json::{Value, json};

pub(super) fn decode(bytes: &[u8]) -> Result<Settings, &'static str> {
    let settings: Settings = serde_json::from_slice(bytes).map_err(|_| "network_policy_invalid")?;
    if settings.revision == 0 {
        return Err("network_policy_invalid");
    }
    settings.rules.validate()?;
    Ok(settings)
}

struct PolicyRecord {
    record: Record,
    marker: String,
}

impl PolicyRecord {
    fn new(profiles: &Profiles<'_>) -> Result<Self, &'static str> {
        let record = profiles.record("", Field::Network)?;
        let marker = format!("network-policy-{}.configured", encode_hex(&record.binding));
        Ok(Self { record, marker })
    }

    // A durable marker records the first successful policy publication.
    // A missing ciphertext after that point must never restore permissive defaults.
    fn unpublished(&self) -> Result<(), &'static str> {
        match fstatat(
            &self.record.target.directory,
            self.marker.as_str(),
            AtFlags::AT_SYMLINK_NOFOLLOW,
        ) {
            Err(Errno::ENOENT) => Ok(()),
            _ => Err("network_policy_unavailable"),
        }
    }

    fn confirm_publication(&self) -> Result<(), &'static str> {
        let directory = &self.record.target.directory;
        match mkdirat(directory, self.marker.as_str(), Mode::S_IRWXU) {
            Ok(()) => (),
            Err(Errno::EEXIST) => {
                let entry = fstatat(
                    directory,
                    self.marker.as_str(),
                    AtFlags::AT_SYMLINK_NOFOLLOW,
                )
                .map_err(|_| "network_policy_unknown")?;
                if SFlag::from_bits_truncate(entry.st_mode) & SFlag::S_IFMT != SFlag::S_IFDIR {
                    return Err("network_policy_unknown");
                }
            }
            Err(_) => return Err("network_policy_unknown"),
        }
        directory.sync_all().map_err(|_| "network_policy_unknown")
    }

    fn load(&self) -> Result<Settings, &'static str> {
        match self.record.target.read_optional()? {
            Some((_, ciphertext)) => decode(&self.record.decrypt(&ciphertext)?),
            None => {
                self.unpublished()?;
                Ok(Settings::default())
            }
        }
    }
}

impl UserDirectory {
    pub fn connection_admission(&self) -> Result<Admission, &'static str> {
        let policy = PolicyRecord::new(&Profiles::from(self.active()?))?;
        let mut previous = None;
        let mut revision = 0;
        let mut rules = Arc::new(ekdys_peer::admission::Rules::default());
        Ok(Admission::new(move || {
            match policy.record.target.read_optional()? {
                None if revision == 0 => policy.unpublished()?,
                None => return Err("network_policy_unavailable"),
                Some((_, ciphertext)) if previous.as_ref() != Some(&ciphertext) => {
                    let current = decode(&policy.record.decrypt(&ciphertext)?)?;
                    if current.revision <= revision {
                        return Err("network_policy_changed");
                    }
                    revision = current.revision;
                    rules = Arc::new(current.rules);
                    previous = Some(ciphertext);
                }
                Some(_) => (),
            }
            Ok(rules.clone())
        }))
    }
}

impl Profiles<'_> {
    pub(in crate::accounts::users) fn manage_network(
        &self,
        change: &Change,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let policy = PolicyRecord::new(self)?;
        let scope = encode_hex(&policy.record.binding);
        let receipt = |settings: &Settings| json!({"scope":scope, "revision":settings.revision,"rules":settings.rules});
        let Change::Set {
            scope: expected,
            revision,
            rules,
        } = change
        else {
            return Ok(receipt(&policy.load()?));
        };
        rules.validate()?;
        if expected != &scope {
            return Err("network_policy_changed");
        }
        check()?;
        moderation::write_policy(
            &policy.record.target.directory,
            "network-policy-write.lock",
            || {
                let existing = policy.load()?;
                if existing.revision != *revision {
                    return Err("network_policy_changed");
                }
                if *rules == existing.rules {
                    if existing.revision > 0 {
                        check()?;
                        policy.confirm_publication()?;
                    }
                    return Ok(receipt(&existing));
                }
                let next = Settings {
                    revision: revision
                        .checked_add(1)
                        .ok_or("network_policy_revision_exhausted")?,
                    rules: rules.clone(),
                };
                let mut encoded = Zeroizing::new(
                    serde_json::to_vec(&next).map_err(|_| "network_policy_invalid")?,
                );
                policy.record.write(&mut encoded, check)?;
                policy.confirm_publication()?;
                Ok(receipt(&next))
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::users::tests::{Directory, control};
    use ekdys_peer::admission::{Rejection, Rules};
    use std::{net::Ipv4Addr, sync::atomic::AtomicBool};

    #[test]
    fn network_policy_persists_rejects_stale_write_and_fails_closed_on_removal() {
        let directory = Directory::new();
        let cancelled = AtomicBool::new(false);
        let control = control(&cancelled);
        let owner = directory.init(&control);
        let hash = owner.selection().unwrap().record_hash;
        let profiles = Profiles::from(owner.active().unwrap());
        let gate = owner.connection_admission().unwrap();
        let held = gate.acquire(Ipv4Addr::LOCALHOST).unwrap();
        let rules = Rules {
            deny: vec!["127.0.0.1".to_owned().try_into().unwrap()],
            ..Default::default()
        };
        let scope = profiles.manage_network(&Change::Read, &|| Ok(())).unwrap()["scope"]
            .as_str()
            .unwrap()
            .to_owned();
        let save = Change::Set {
            scope,
            revision: 0,
            rules,
        };
        assert_eq!(
            profiles.manage_network(&save, &|| Ok(())).unwrap()["revision"],
            1
        );
        assert!(matches!(
            gate.acquire(Ipv4Addr::LOCALHOST),
            Err(Rejection::Address)
        ));
        assert_eq!(
            profiles.manage_network(&save, &|| Ok(())),
            Err("network_policy_changed")
        );
        drop(held);
        owner.close().unwrap();
        let reopened = directory.open(&hash, &control);
        let profiles = Profiles::from(reopened.active().unwrap());
        assert_eq!(
            profiles.manage_network(&Change::Read, &|| Ok(())).unwrap()["rules"]["deny"][0],
            "127.0.0.1"
        );
        let record = profiles.record("", Field::Network).unwrap();
        // A first publication may have committed its ciphertext before its
        // marker was durable. Explicit confirmation must finish that step.
        let marker = PolicyRecord::new(&profiles).unwrap().marker;
        std::fs::remove_dir(profiles.path.with_file_name(&marker)).unwrap();
        let Change::Set { scope, rules, .. } = save else {
            unreachable!()
        };
        let confirm = Change::Set {
            scope,
            revision: 1,
            rules,
        };
        assert_eq!(
            profiles.manage_network(&confirm, &|| Ok(())).unwrap()["revision"],
            1
        );
        assert!(profiles.path.with_file_name(marker).is_dir());
        let (_, ciphertext) = record.target.read().unwrap();
        assert!(!ciphertext.contains("127.0.0.1"));
        let path = profiles.path.with_file_name(format!(
            "network-policy-{}.enc",
            encode_hex(&record.binding)
        ));
        std::fs::remove_file(path).unwrap();
        assert!(matches!(
            reopened
                .connection_admission()
                .unwrap()
                .acquire(Ipv4Addr::LOCALHOST),
            Err(Rejection::Unavailable)
        ));
    }
}
