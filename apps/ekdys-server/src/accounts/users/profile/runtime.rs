//! Persist only explicit limits. Each service start resolves its own automatic values.
use super::{policy::PolicyRecord, *};
use ekdys_peer::account::management::{RuntimePolicy, RuntimePolicyAction};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    revision: u32,
    #[serde(deserialize_with = "RuntimePolicy::deserialize_object")]
    limits: RuntimePolicy,
}

pub(super) fn decode(bytes: &[u8]) -> Result<Settings, &'static str> {
    let ekdys_core::JsonObject(settings) =
        serde_json::from_slice::<ekdys_core::JsonObject<Settings>>(bytes)
            .map_err(|_| "runtime_policy_invalid")?;
    if settings.revision == 0 {
        return Err("runtime_policy_invalid");
    }
    Ok(settings)
}

impl UserDirectory {
    pub fn runtime_policy(&self) -> Result<RuntimePolicy, &'static str> {
        let active = self.active()?;
        active.current(&|| Ok(()))?;
        let policy = PolicyRecord::new(&Profiles::from(active), Field::Runtime)?;
        let settings = policy.load(decode)?;
        active.current(&|| Ok(()))?;
        Ok(settings.limits)
    }
}

impl Profiles<'_> {
    pub(in crate::accounts::users) fn manage_runtime_policy(
        &self,
        action: &RuntimePolicyAction,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let policy = PolicyRecord::new(self, Field::Runtime)?;
        let scope = encode_hex(&policy.record.binding);
        let receipt = |settings: &Settings| {
            json!({
                "scope":scope, "revision":settings.revision, "limits":settings.limits
            })
        };
        let RuntimePolicyAction::Set {
            scope: expected,
            revision,
            limits,
        } = action
        else {
            return Ok(receipt(&policy.load(decode)?));
        };
        limits.validate()?;
        if *expected != scope {
            return Err("runtime_policy_changed");
        }
        check()?;
        moderation::write_policy(
            &policy.record.target.directory,
            "runtime-policy.lock",
            || {
                let current = policy.load(decode)?;
                if current.revision != *revision {
                    return Err("runtime_policy_changed");
                }
                if current.limits == *limits {
                    if current.revision > 0 {
                        check()?;
                        policy.confirm_publication()?;
                    }
                    return Ok(receipt(&current));
                }
                let next = Settings {
                    revision: revision
                        .checked_add(1)
                        .ok_or("runtime_policy_revision_exhausted")?,
                    limits: *limits,
                };
                let mut encoded = Zeroizing::new(
                    serde_json::to_vec(&next).map_err(|_| "runtime_policy_invalid")?,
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
    use RuntimePolicyAction::{Read, Set};
    use std::{fs, num::NonZeroU32, sync::atomic::AtomicBool};

    fn overrides() -> RuntimePolicy {
        RuntimePolicy {
            workers: NonZeroU32::new(7),
            selection_workers: NonZeroU32::new(3),
            ..Default::default()
        }
    }

    #[test]
    fn runtime_policy_uses_one_writer_and_keeps_only_explicit_values_across_restarts() {
        let directory = Directory::new();
        let cancelled = AtomicBool::new(false);
        let control = control(&cancelled);
        let owner = directory.init(&control);
        let hash = owner.selection().unwrap().record_hash;
        let profiles = Profiles::from(owner.active().unwrap());
        let read = profiles
            .manage_runtime_policy(&Read {}, &|| Ok(()))
            .unwrap();
        let scope = read["scope"].as_str().unwrap().to_owned();
        let change = |revision, limits| {
            profiles.manage_runtime_policy(
                &Set {
                    scope: scope.clone(),
                    revision,
                    limits,
                },
                &|| Ok(()),
            )
        };
        let auto = RuntimePolicy::default();
        assert_eq!(owner.runtime_policy(), Ok(auto));
        let initial = json!({"scope": scope, "revision": 0, "limits": {}});
        assert_eq!(read, initial);
        assert_eq!(change(0, auto), Ok(initial));
        let held =
            moderation::policy_lock(&profiles.target.directory, "runtime-policy.lock", false)
                .unwrap();
        assert_eq!(change(0, overrides()), Err("account_busy"));
        held.unlock().unwrap();
        let save = Set {
            scope: scope.clone(),
            revision: 0,
            limits: overrides(),
        };
        let checked = Cell::new(false);
        let cancelled_write = || {
            if checked.replace(true) {
                Err("cancelled")
            } else {
                Ok(())
            }
        };
        assert_eq!(
            profiles.manage_runtime_policy(&save, &cancelled_write),
            Err("cancelled")
        );
        assert_eq!(owner.runtime_policy(), Ok(auto));
        let saved = change(0, overrides()).unwrap();
        assert_eq!(
            saved,
            json!({"scope":scope, "revision":1, "limits":{"workers":7, "selectionWorkers":3}})
        );
        assert_eq!(change(0, auto), Err("runtime_policy_changed"));
        assert_eq!(change(1, overrides()), Ok(saved.clone()));
        owner.close().unwrap();

        let reopened = directory.open(&hash, &control);
        assert_eq!(reopened.runtime_policy(), Ok(overrides()));
        let profiles = Profiles::from(reopened.active().unwrap());
        assert_eq!(
            profiles.manage_runtime_policy(&Read {}, &|| Ok(())),
            Ok(saved)
        );
        let reset = Set {
            scope: scope.clone(),
            revision: 1,
            limits: auto,
        };
        assert_eq!(
            profiles.manage_runtime_policy(&reset, &|| Ok(())),
            Ok(json!({"scope":scope,"revision":2,"limits":{}}))
        );
        assert_eq!(reopened.runtime_policy(), Ok(auto));
    }

    #[test]
    fn identical_revisions_cannot_carry_a_runtime_edit_across_directories() {
        let cancelled = AtomicBool::new(false);
        let control = control(&cancelled);
        let first = Directory::new();
        let second = Directory::new();
        let previous = first.init(&control);
        let next = second.init(&control);
        let old = Profiles::from(previous.active().unwrap())
            .manage_runtime_policy(&Read {}, &|| Ok(()))
            .unwrap();
        let edit = Set {
            scope: old["scope"].as_str().unwrap().to_owned(),
            revision: 0,
            limits: overrides(),
        };
        let current = Profiles::from(next.active().unwrap());
        let before = current.manage_runtime_policy(&Read {}, &|| Ok(())).unwrap();
        assert_eq!(before["revision"], old["revision"]);
        assert_ne!(before["scope"], old["scope"]);
        assert_eq!(
            current.manage_runtime_policy(&edit, &|| Ok(())),
            Err("runtime_policy_changed")
        );
        assert_eq!(
            current.manage_runtime_policy(&Read {}, &|| Ok(())),
            Ok(before)
        );
    }

    #[test]
    fn runtime_policy_binds_its_record_and_reports_uncertain_publication_before_reconciliation() {
        let directory = Directory::new();
        let cancelled = AtomicBool::new(false);
        let owner = directory.init(&control(&cancelled));
        let profiles = Profiles::from(owner.active().unwrap());
        let policy = PolicyRecord::new(&profiles, Field::Runtime).unwrap();
        let marker = profiles.path.with_file_name(&policy.marker);
        let save = |revision| Set {
            scope: encode_hex(&policy.record.binding),
            revision,
            limits: overrides(),
        };
        let checked = Cell::new(false);
        let fail_confirmation = || {
            if checked.replace(true) {
                fs::write(&marker, b"invalid marker").unwrap();
            }
            Ok(())
        };
        assert_eq!(
            profiles.manage_runtime_policy(&save(0), &fail_confirmation),
            Err("runtime_policy_unknown")
        );
        assert_eq!(
            profiles
                .manage_runtime_policy(&Read {}, &|| Ok(()))
                .unwrap()["revision"],
            1
        );
        assert_eq!(
            profiles.manage_runtime_policy(&save(0), &|| Ok(())),
            Err("runtime_policy_changed")
        );
        fs::remove_file(&marker).unwrap();
        let (_, ciphertext) = policy.record.target.read().unwrap();
        assert!(!ciphertext.contains("selectionWorkers"));
        let other = profiles.record("", Field::Network).unwrap();
        assert_ne!(policy.record.binding, other.binding);
        assert!(other.decrypt(&ciphertext).is_err());
        assert_eq!(
            profiles
                .manage_runtime_policy(&save(1), &|| Ok(()))
                .unwrap()["revision"],
            1
        );
        assert!(marker.is_dir());
        let path = marker.with_extension("enc");
        fs::write(&path, "00").unwrap();
        assert_eq!(owner.runtime_policy(), Err("account_profile_invalid"));
        assert!(
            profiles
                .manage_runtime_policy(&save(1), &|| Ok(()))
                .is_err()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "00");
        fs::remove_file(&path).unwrap();
        assert_eq!(owner.runtime_policy(), Err("runtime_policy_unavailable"));
    }
}
