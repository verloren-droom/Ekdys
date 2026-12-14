//! Only the trusted management entry can resolve a directory selection.
use super::{DataResult, Engine, Input, MANAGEMENT_SOURCE, RequestControl};
use crate::engine::DataOutcome;
use ekdys_core::{Capability, JsonObject};
use zeroize::Zeroizing;

pub type AccountList<'a> = dyn Fn() -> Result<Vec<String>, &'static str> + 'a;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct DirectorySelection {
    #[serde(
        rename = "dataVersion",
        deserialize_with = "crate::engine::protocol::one"
    )]
    _version: u8,
    operation: Directory,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Directory {
    Accounts,
    Keys {
        prefix: String,
        after: Option<String>,
    },
}

impl Engine {
    /// Called only by the trusted control owner. Network data ingress resolves
    /// real Engine subjects and can never select the reserved management source.
    pub fn manage_plugin(
        &mut self,
        plugin: &str,
        operator: Option<&str>,
        accounts: Option<&AccountList<'_>>,
        value: String,
        control: &RequestControl<'_>,
    ) -> Result<DataResult, &'static str> {
        control.check_commit()?;
        if self.app.manifest().id != plugin || !self.app.manifest().has_administration() {
            return Err("management_plugin_unavailable");
        }
        let input = Input {
            version: 1,
            kind: "data".into(),
            id: 1,
            revision: self.revision,
            input_revision: self.input_revision,
            action: "admin".into(),
            value,
        };
        let (pending, job) =
            self.prepare_data_selection(MANAGEMENT_SOURCE, input, Some(control))?;
        let stop = || Self::check_request(Some(control)).is_err();
        let raw = self.validate_data_evaluation(&pending, job.execute(&stop), Some(control))?;
        if let Ok(JsonObject(selection)) =
            serde_json::from_str::<JsonObject<DirectorySelection>>(&raw)
        {
            let store = self.storage.as_mut().ok_or("storage_unavailable")?;
            let (entries, next) = match selection.operation {
                Directory::Accounts => {
                    let ticket = self
                        .host
                        .begin_call(&self.app.manifest().id, Capability::StorageRead)
                        .map_err(|error| error.code())?;
                    store.check_available(&self.host)?;
                    let mut ids = if let Some(read) = accounts {
                        control.check_commit()?;
                        read()?
                    } else {
                        self.subject_ids
                            .iter()
                            .filter_map(|id| {
                                let hex = id.strip_prefix("subject:")?;
                                ekdys_core::encoding::parse_hex::<16>(hex)?;
                                Some(format!("user:{hex}"))
                            })
                            .collect()
                    };
                    if let Some(id) = operator {
                        crate::subjects::account_subject(id)?;
                        ids.push(id.to_owned());
                    }
                    ids.sort_unstable();
                    ids.dedup();
                    self.host
                        .finish_call(&self.app.manifest().id, ticket, Capability::StorageRead)
                        .map_err(|error| error.code())?;
                    (ids, None)
                }
                Directory::Keys { prefix, after } => {
                    store.list_record_keys(&self.host, &prefix, after.as_deref())?
                }
            };
            self.host
                .finish_call(
                    &self.app.manifest().id,
                    pending.ticket,
                    Capability::AppHandle,
                )
                .map_err(|error| error.code())?;
            control.check_commit()?;
            let value = serde_json::json!({"entries":entries,"nextAfter":next}).to_string();
            return Ok(DataResult::new(
                pending.id,
                DataOutcome::Read {
                    operation: "directory",
                    revision: None,
                    value: Some(Zeroizing::new(value)),
                },
            ));
        }
        let step = self.select_data_action(pending, &raw, Some(control))?;
        self.complete_data_steps(step, Some(control))
    }
}
