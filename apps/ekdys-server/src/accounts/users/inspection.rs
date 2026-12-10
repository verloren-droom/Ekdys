//! One bounded, private delivery under both original current-record owners.
use super::*;
use crate::accounts::AdministratorSession;
use ekdys_peer::{account::management, current::Client};
use serde_json::{Value, json};
#[cfg(any(feature = "sqlcipher", test))]
use std::sync::{Arc, Mutex, TryLockError};

/// Read-only access to the activated directory for application administration.
#[cfg(any(feature = "sqlcipher", test))]
pub struct ApplicationAccounts {
    directory: Arc<Mutex<UserDirectory>>,
    registered_accounts: bool,
}

#[cfg(any(feature = "sqlcipher", test))]
impl ApplicationAccounts {
    pub fn new(directory: Arc<Mutex<UserDirectory>>, registered_accounts: bool) -> Self {
        Self {
            directory,
            registered_accounts,
        }
    }

    #[cfg(feature = "sqlcipher")]
    pub(crate) fn transfer_reader(
        &self,
    ) -> Result<
        impl Fn() -> Result<crate::engine::FileTransferLimit, &'static str> + Send + use<>,
        &'static str,
    > {
        let owner = self
            .directory
            .lock()
            .map_err(|_| "user_directory_unavailable")?;
        profile::Profiles::from(owner.active()?).transfer_reader()
    }

    pub(crate) fn registered_accounts(&self) -> bool {
        self.registered_accounts
    }

    pub(crate) fn project_names(
        &self,
        value: &mut Zeroizing<String>,
        administrator: &str,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<bool, &'static str> {
        if !value.contains(profile::ACCOUNT_NAME_REFS)
            && !value.contains(ekdys_peer::account::avatar::PREVIEWS_FIELD)
        {
            return Ok(false);
        }
        match self.directory.try_lock() {
            Ok(owner) => {
                let active = owner.active()?;
                active.current(check)?;
                profile::project_names(value, Some(active), Some(administrator))?;
                active.current(check)
            }
            // A waiting account call may already own the directory. It must
            // be able to complete without the actor waiting for that owner.
            Err(TryLockError::WouldBlock) => {
                profile::project_names(value, None, Some(administrator))
            }
            Err(TryLockError::Poisoned(_)) => Err("user_directory_unavailable"),
        }?;
        Ok(true)
    }

    pub(crate) fn enabled(
        &self,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Vec<String>, &'static str> {
        check()?;
        // The directory may be held by a session waiting for this actor.
        let owner = self.directory.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => "user_directory_busy",
            TryLockError::Poisoned(_) => "user_directory_unavailable",
        })?;
        let read = || {
            let active = owner.active()?;
            active
                .current_authority
                .as_ref()
                .ok_or("current_unavailable")?;
            active.current(check)?;
            let ids = enabled_ids(&active.users);
            active.current(check)?;
            Ok::<_, &'static str>(ids)
        };
        read().map_err(|_| "user_directory_unavailable")
    }
}

fn enabled_ids(users: &[User]) -> Vec<String> {
    users
        .iter()
        .filter(|user| user.enabled)
        .map(|user| format!("user:{}", encode_hex(&user.id)))
        .collect()
}

/// An administrator's read-only view of the independently selected account directory.
/// It observes the original writer's committed snapshot without taking its lease.
pub struct UserInspection {
    path: PathBuf,
    deployment: [u8; 32],
    instance: [u8; 32],
    key: UserDirectoryKey,
    authority: current::Binding,
}

impl UserInspection {
    pub fn new(
        path: PathBuf,
        deployment: [u8; 32],
        instance: [u8; 32],
        key: UserDirectoryKey,
        client: Client,
    ) -> Result<Self, &'static str> {
        if !path.is_absolute() || instance == [0; 32] || deployment == [0; 32] {
            return Err("user_directory_inspection_selection_invalid");
        }
        Ok(Self {
            path,
            deployment,
            instance,
            key,
            authority: current::Binding::new(client),
        })
    }

    fn read<T>(
        &self,
        check: &dyn Fn() -> Result<(), &'static str>,
        project: impl FnOnce(&[User]) -> T,
    ) -> Result<T, &'static str> {
        self.with_profiles(check, |directory, _, _| Ok(project(&directory.users)))
    }

    fn with_profiles<T>(
        &self,
        check: &dyn Fn() -> Result<(), &'static str>,
        operation: impl FnOnce(
            &DecodedDirectory,
            &profile::Profiles<'_>,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        check()?;
        let target = Target::open(&self.path, Role::UserDirectory)?;
        let (source, ciphertext) = target.read()?;
        let hash = parse_hex(&record_hash(&ciphertext)).expect("record digest");
        let directory = decode_record(&ciphertext, &self.key, &self.deployment)?;
        let budget = budget::Budget::open(
            &self.path,
            &target,
            &self.key,
            &self.deployment,
            &directory.history.directory_id,
        )?;
        let selected = current::snapshot(
            self.deployment,
            self.instance,
            (directory.revision, hash),
            budget.selection(),
        )?;
        let current = || {
            check_record(
                &target,
                &source,
                &self.path,
                &hash,
                Role::UserDirectory,
                check,
            )?;
            budget.current(check)
        };
        current()?;
        self.authority.check(selected, check)?;
        let profiles = profile::Profiles {
            path: &self.path,
            target: &target,
            deployment: &self.deployment,
            directory: &directory.history.directory_id,
            key: &self.key.0,
        };
        let result = operation(&directory, &profiles, &|| {
            current()?;
            self.authority.check(selected, check)
        })?;
        self.authority.check(selected, check)?;
        current()?;
        Ok(result)
    }

    pub fn network_policy(
        &self,
        change: &ekdys_peer::admission::Change,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        self.with_profiles(check, |_, profiles, current| {
            profiles.manage_network(change, current)
        })
    }

    pub fn transfer_policy(
        &self,
        action: &management::FileTransferPolicy,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        self.with_profiles(check, |_, profiles, current| {
            profiles.manage_transfer(action, current)
        })
    }

    pub fn moderate(
        &self,
        action: &management::ProfileModeration,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        self.with_profiles(check, |directory, profiles, current| {
            profiles.manage(action, &directory.users, current)
        })
    }

    pub fn user_details(
        &self,
        id: &str,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let key =
            ekdys_core::encoding::parse_user_id(id).ok_or("account_management_user_invalid")?;
        self.with_profiles(check, |directory, _, _| {
            if let Some(status) = directory.history.deletions.get(&key) {
                return Ok(json!({"id":id, "status":status.label()}));
            }
            let user = directory.users.iter().find(|u| u.id == key).ok_or("account_management_user_unavailable")?;
            Ok(json!({"id":id, "email":user.email.as_str(), "enabled":user.enabled, "registeredDevices":user.devices.len(), "connections":null}))
        })
    }

    pub fn list(
        &self,
        page: &management::UserPage,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let after = page
            .after
            .as_deref()
            .and_then(ekdys_core::encoding::parse_user_id);
        let query = page.query.as_ref().map(|query| query.to_ascii_lowercase());
        self.with_profiles(check, |directory, _, _| {
            let mut rows: Vec<_> = directory
                .users
                .iter()
                .filter(|user| after.is_none_or(|after| user.id > after))
                .filter(|user| {
                    query.as_ref().is_none_or(|query| {
                        if query.contains('@') {
                            user.email.eq_ignore_ascii_case(query)
                        } else {
                            format!("user:{}", encode_hex(&user.id)).contains(query)
                        }
                    })
                })
                .map(|user| (user.id, Ok(user.enabled)))
                .collect();
            let limit = management::USER_PAGE_SIZE;
            rows.sort_unstable_by_key(|(id, _)| *id);
            rows.truncate(limit + 1);
            if !query.as_ref().is_some_and(|query| query.contains('@')) {
                for (&id, &status) in directory
                    .history
                    .deletions
                    .iter()
                    .filter(|(id, _)| after.is_none_or(|after| **id > after))
                {
                    if rows.len() > limit && id > rows[limit].0 {
                        break;
                    }
                    if query
                        .as_ref()
                        .is_none_or(|query| format!("user:{}", encode_hex(&id)).contains(query))
                    {
                        let index = rows.partition_point(|(current, _)| *current < id);
                        rows.insert(index, (id, Err(status)));
                        rows.truncate(limit + 1);
                    }
                }
            }
            let next =
                (rows.len() > limit).then(|| format!("user:{}", encode_hex(&rows[limit - 1].0)));
            let users: Vec<_> = rows
                .into_iter()
                .take(limit)
                .map(|(id, state)| {
                    let id = format!("user:{}", encode_hex(&id));
                    match state {
                        Ok(enabled) => json!({"id":id, "enabled":enabled}),
                        Err(status) => json!({"id":id, "status":status.label()}),
                    }
                })
                .collect();
            Ok(json!({"state":"listed", "next":next, "users":users}))
        })
    }

    pub fn enabled_recipients(
        &self,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Vec<String>, &'static str> {
        self.read(check, enabled_ids)
    }

    pub fn recipients_enabled(
        &self,
        ids: &[String],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<bool, &'static str> {
        self.read(check, |users| {
            ids.iter().all(|id| {
                ekdys_core::encoding::parse_user_id(id)
                    .is_some_and(|id| users.iter().any(|row| row.enabled && row.id == id))
            })
        })
    }
}

impl AdministratorSession {
    /// Inspect the independently selected directory through a trusted private
    /// writer. The report cannot authenticate a caller or grant permissions.
    pub fn inspect_users(
        &mut self,
        owner: &mut UserDirectory,
        mut output: impl Write,
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        let result = self.with_current(&|| check(control), |target, deployment, current| {
            let active = owner.active()?;
            active.require_administrator_target(target, deployment)?;
            active.current(current)?;
            let encoded = encode(active)?;
            active.current(current)?;
            output
                .write_all(&encoded)
                .and_then(|()| output.flush())
                .map_err(|_| "user_directory_inspection_output_failed")?;
            active.current(current)
        });
        owner.retire_on_failure(result)
    }
}

fn encode(active: &Active) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct DeviceRow {
        generation: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        public_key: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        fingerprint: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        status: Option<&'static str>,
    }
    #[derive(serde::Serialize)]
    struct UserRow<'a> {
        id: String,
        email: &'a str,
        enabled: bool,
        devices: Vec<DeviceRow>,
    }
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Report<'a> {
        version: u8,
        record_hash: String,
        revision: u64,
        users: Vec<UserRow<'a>>,
        media_permissions: Vec<permissions::Report>,
        media_archive_hash: Option<String>,
        media_archived_millis: String,
    }
    let users = active
        .users
        .iter()
        .map(|user| UserRow {
            id: format!("user:{}", encode_hex(&user.id)),
            email: &user.email,
            enabled: user.enabled,
            devices: user
                .devices
                .iter()
                .map(|device| DeviceRow {
                    generation: device.generation.to_string(),
                    public_key: (device.kind == DeviceKind::SigningKey)
                        .then(|| encode_hex(&device.key)),
                    fingerprint: (device.kind != DeviceKind::SigningKey)
                        .then(|| encode_hex(&device.key)),
                    status: match device.kind {
                        DeviceKind::SigningKey => None,
                        DeviceKind::PendingCertificate => Some("pending"),
                        DeviceKind::ApprovedCertificate => Some("approved"),
                    },
                })
                .collect(),
        })
        .collect();
    // Serialize into a fixed slice: enforce the delivery bound before writing,
    // and never reallocate a buffer that already contains account information.
    let mut encoded = Zeroizing::new(vec![0; 131_072]);
    let mut writer = std::io::Cursor::new(encoded.as_mut_slice());
    serde_json::to_writer(
        &mut writer,
        &Report {
            version: 1,
            record_hash: encode_hex(&active.hash),
            revision: active.revision,
            users,
            media_permissions: permissions::reports(&active.permissions),
            media_archive_hash: (active.history.archive_hash != [0; 32])
                .then(|| encode_hex(&active.history.archive_hash)),
            media_archived_millis: active.history.archived_millis.to_string(),
        },
    )
    .map_err(|error| {
        if error.is_io() {
            "user_directory_inspection_limit"
        } else {
            "user_directory_inspection_encoding"
        }
    })?;
    writer
        .write_all(b"\n")
        .map_err(|_| "user_directory_inspection_limit")?;
    let length = writer.position() as usize;
    encoded.truncate(length);
    Ok(encoded)
}
