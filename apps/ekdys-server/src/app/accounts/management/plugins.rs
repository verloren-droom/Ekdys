//! Remote batches use the same deployment confirmation and Host controls as the console.
use super::*;
use ekdys_core::{Capability, Permission};
use ekdys_peer::account::management::{
    PluginConfiguration, PluginRole, PluginStorage, PluginStorageOperation, PluginTarget,
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    id: String,
    sha256: String,
    generation: u64,
    enabled: bool,
    #[serde(rename = "lifetimeSeconds")]
    lifetime_seconds: u64,
    permissions: Vec<Permission>,
    granted: Vec<Capability>,
}

fn permission_action(cap: Capability, allow: bool) -> Option<Action> {
    use Action::*;
    Some(match (cap, allow) {
        (Capability::AppHandle, true) => ApproveApplication,
        (Capability::AppHandle, false) => RevokeApplication,
        (Capability::RecordRead, true) => ApproveRecordRead,
        (Capability::RecordRead, false) => RevokeRecordRead,
        (Capability::RecordWrite, true) => ApproveRecordWrite,
        (Capability::RecordWrite, false) => RevokeRecordWrite,
        (Capability::StorageRead, true) => ApproveStorageRead,
        (Capability::StorageRead, false) => RevokeStorageRead,
        (Capability::StorageWrite, true) => ApproveStorageWrite,
        (Capability::StorageWrite, false) => RevokeStorageWrite,
        (Capability::MediaDecode, true) => ApproveMedia,
        (Capability::MediaDecode, false) => RevokeMedia,
        (Capability::EventSubscribe, true) => ApproveExtensionSubscribe,
        (Capability::EventSubscribe, false) => RevokeExtensionSubscribe,
        (Capability::EventRead, true) => ApproveExtensionRead,
        (Capability::EventRead, false) => RevokeExtensionRead,
        (Capability::AppInvoke, true) => ApproveExtensionInvoke,
        (Capability::AppInvoke, false) => RevokeExtensionInvoke,
        _ => return None,
    })
}

fn actions(
    review: &Review,
    role: PluginRole,
    selected: Option<&[Capability]>,
) -> Result<Vec<Action>, &'static str> {
    let Some(selected) = selected else {
        return Ok(if !review.enabled {
            vec![]
        } else {
            vec![match role {
                PluginRole::Application => Action::StopApplication,
                PluginRole::Extension => Action::StopExtension,
            }]
        });
    };
    if review
        .permissions
        .iter()
        .any(|p| p.required && !selected.contains(&p.capability))
        || selected
            .iter()
            .any(|cap| !review.permissions.iter().any(|p| p.capability == *cap))
    {
        return Err("management_plugin_selection_invalid");
    }
    let mut changes = Vec::new();
    // Restrict first. A later refusal must not regrant a permission the administrator removed.
    for allow in [false, true] {
        for p in &review.permissions {
            if selected.contains(&p.capability) == allow
                && review.granted.contains(&p.capability) != allow
            {
                changes.push(
                    permission_action(p.capability, allow)
                        .ok_or("management_plugin_selection_invalid")?,
                );
            }
        }
    }
    if !review.enabled {
        changes.push(match role {
            PluginRole::Application => Action::StartApplication,
            PluginRole::Extension => Action::StartExtension,
        });
    }
    Ok(changes)
}

impl Supervisor {
    pub(super) fn plugin_storage(
        &mut self,
        storage: &PluginStorage,
        deadline: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let target = &storage.target;
        let Some(child) = self.process.as_mut() else {
            return Ok(json!({"state":"rejected","code":"management_service_stopped"}));
        };
        if self.plan_changed
            || self.generation != target.generation
            || parse_hex::<32>(&target.sha256).is_none()
        {
            return Ok(json!({"state":"rejected","code":"management_plugin_changed"}));
        }
        let role = match target.role {
            PluginRole::Application => "app",
            PluginRole::Extension => "extension",
        };
        let mode = match storage.operation {
            PluginStorageOperation::Inspect => "inspect".to_owned(),
            PluginStorageOperation::ClearCache => "clear-cache".to_owned(),
            PluginStorageOperation::DeleteData => format!(
                "delete-data {}",
                storage
                    .revision
                    .as_deref()
                    .ok_or("management_plugin_selection_invalid")?
            ),
        };
        child.write(
            format!("plugin-storage {role} {} {mode}\n", target.sha256).as_bytes(),
            deadline,
            check,
        )?;
        let line = child
            .line(deadline, check)?
            .ok_or("management_service_failed")?;
        if let Some(code) = line.strip_prefix("control_rejected ") {
            return match code {
                "storage_commit_unknown" => Err("storage_commit_unknown"),
                "storage_commit_unknown_rollback_failed" => {
                    Err("storage_commit_unknown_rollback_failed")
                }
                _ => Ok(json!({"state":"rejected","code":code})),
            };
        }
        let value = ekdys_core::parse_json(&line).map_err(|_| "management_output_invalid")?;
        if value["state"] != "storage" {
            return Err("management_output_invalid");
        }
        Ok(value)
    }

    pub(super) fn review_plugin(
        &mut self,
        target: &PluginTarget,
        deadline: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let stale = || json!({"state":"rejected","code":"management_plugin_changed"});
        let Some(child) = self
            .process
            .as_mut()
            .filter(|_| self.generation == target.generation)
        else {
            return Ok(stale());
        };
        child.write(
            match target.role {
                PluginRole::Application => b"review app\n",
                PluginRole::Extension => b"review extension\n",
            },
            deadline,
            check,
        )?;
        let line = child
            .line(deadline, check)?
            .ok_or("management_service_failed")?;
        if let Some(code) = line.strip_prefix("control_rejected ") {
            return Ok(json!({"state":"rejected","code":code}));
        }
        let value = ekdys_core::parse_json(&line).map_err(|_| "management_output_invalid")?;
        if value["sha256"].as_str() != Some(&target.sha256) {
            return Ok(stale());
        }
        let hash = ring::digest::digest(&ring::digest::SHA256, line.as_bytes());
        Ok(json!({"state":"reviewed","review":encode_hex(hash.as_ref()),"plugin":value}))
    }

    pub(super) fn configure_plugin(
        &mut self,
        change: PluginConfiguration,
        channel: &mut Channel<'_>,
        reading: &Cell<bool>,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let mut receipt = self.review_plugin(&change.target, channel.deadline, check)?;
        if receipt["state"] == "rejected" {
            return Ok(receipt);
        }
        if receipt["review"].as_str() != Some(&change.review) {
            return Ok(json!({"state":"rejected","code":"management_plugin_changed"}));
        }
        let review: Review = serde_json::from_value(receipt["plugin"].take())
            .map_err(|_| "management_output_invalid")?;
        if review.id.is_empty()
            || review.sha256 != change.target.sha256
            || review.lifetime_seconds == 0
            || review.generation == 0
        {
            return Err("management_output_invalid");
        }
        let changes = match actions(&review, change.target.role, change.permissions.as_deref()) {
            Ok(actions) => actions,
            Err(code) => return Ok(json!({"state":"rejected","code":code})),
        };
        for (completed, action) in changes.iter().enumerate() {
            check()?;
            let result = self.control(action, channel, reading, check)?;
            if result["state"] != "completed" {
                return Ok(
                    json!({"state":if completed == 0 { "rejected" } else { "partial" },
                    "code":result["code"],"completed":completed,"action":action.name()}),
                );
            }
        }
        self.status(channel.deadline, check)
    }
}
