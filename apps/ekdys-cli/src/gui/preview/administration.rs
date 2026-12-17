//! Server settings use the plugin's real data handler with a session-local record set.
use super::{CallError, Instant, Package, Path, Value, WIDGET_LIFETIME};
use ekdys_app::engine::administration::{
    Directory, MANAGEMENT_VALUE_BYTES, TransformOutput, TransformSelection,
};
use ekdys_core::{parse_json, valid_record_id};
use ekdys_executor::{Cancellation, ExecutionReport, WorkerCommand};
use serde_json::json;
use std::{collections::BTreeMap, time::Duration};
use zeroize::Zeroizing;

const INVALID: &str = "management_plugin_response_invalid";
const STALE: &str = "gui_widget_stale";
const MAX_RECORDS: usize = 32;

pub(in crate::gui) struct Administration {
    id: u64,
    deadline: Instant,
    package: Package,
    records: BTreeMap<String, Zeroizing<String>>,
}

pub(in crate::gui) fn mount(
    active: &mut Option<Administration>,
    worker: &Path,
    id: u64,
    package: Package,
    reset: bool,
    locale: String,
) -> Result<Value, CallError> {
    let manifest = package.manifest();
    if !manifest.permissions.is_empty() || !manifest.has_administration() {
        return Err("management_plugin_unavailable".into());
    }
    let previous = active.as_mut().filter(|old| {
        !reset
            && old.deadline > Instant::now()
            && old.package.manifest().name == manifest.name
            && old.package.manifest().repository == manifest.repository
    });
    let mut next = Administration {
        id,
        deadline: Instant::now() + WIDGET_LIFETIME,
        package,
        records: BTreeMap::new(),
    };
    let describe = json!({"operation": "describe", "locale": locale}).to_string();
    let records = previous.as_ref().map_or(&next.records, |old| &old.records);
    let (description, write) = next.invoke(worker, describe, records)?;
    if write.is_some() {
        return Err(INVALID.into());
    }
    let description = description.as_str();
    let view = parse_json(description).map_err(|_| INVALID)?;
    if !view["title"].is_string()
        || !view["sections"].is_array()
        || !view["operations"].is_array()
        || !view["labels"].is_object()
    {
        return Err(INVALID.into());
    }
    let response = json!({"status": "administration", "widgetId": id, "sequence": id,
        "plugin": next.package.manifest().name, "description": description,
        "resumed": previous.is_some(),
        "lifetimeSeconds": next.deadline.saturating_duration_since(Instant::now()).as_secs()});
    crate::gui_frames::encode(&response)?;
    if let Some(old) = previous {
        old.current(old.id)?;
        next.records = std::mem::take(&mut old.records);
    }
    *active = Some(next);
    Ok(response)
}

pub(in crate::gui) fn command(
    active: Option<&mut Administration>,
    worker: &Path,
    id: u64,
    command: String,
) -> Result<Value, CallError> {
    let current = active.ok_or(STALE)?;
    current.current(id)?;
    let (value, write) = current.invoke(worker, command, &current.records)?;
    let status = if let Some((key, body)) = write {
        if current.records.len() >= MAX_RECORDS && !current.records.contains_key(&key) {
            return Err("storage_quota_exceeded".into());
        }
        current.records.insert(key, body);
        "committed"
    } else {
        "read"
    };
    Ok(json!({"status":status, "value":value.as_str()}))
}

pub(in crate::gui) fn close(
    active: &mut Option<Administration>,
    id: u64,
) -> Result<Value, CallError> {
    if active.as_ref().is_none_or(|current| current.id != id) {
        return Err(STALE.into());
    }
    *active = None;
    Ok(json!({"status":"ready"}))
}

type RecordWrite = (String, Zeroizing<String>);
impl Administration {
    fn current(&self, id: u64) -> Result<(), CallError> {
        if id != self.id || Instant::now() >= self.deadline {
            return Err(STALE.into());
        }
        Ok(())
    }

    fn evaluate(&self, worker: &Path, input: &Value) -> Result<String, CallError> {
        self.current(self.id)?;
        let raw = ekdys_executor::execute(
            WorkerCommand::new(worker),
            self.package.program(),
            &input.to_string(),
            Duration::from_secs(1),
            &Cancellation::default(),
            &mut ExecutionReport::default(),
        )?;
        self.current(self.id)?;
        Ok(raw)
    }

    fn invoke(
        &self,
        worker: &Path,
        command: String,
        records: &BTreeMap<String, Zeroizing<String>>,
    ) -> Result<(Zeroizing<String>, Option<RecordWrite>), CallError> {
        if command.len() > MANAGEMENT_VALUE_BYTES
            || !parse_json(&command).is_ok_and(|value| value.is_object())
        {
            return Err("management_plugin_command_invalid".into());
        }
        let mut input = json!({"dataVersion": 1, "state": null, "request": {
            "id": 1, "source": "administrator", "action": "admin", "value": command
        }});
        let raw = self.evaluate(worker, &input)?;
        if let Some(directory) = Directory::parse(&raw) {
            let (entries, next) = match directory {
                Directory::Accounts => ((1..=3).map(|n| format!("user:{n:032x}")).collect(), None),
                Directory::Keys { prefix, after } => {
                    if !valid_record_id(&prefix)
                        || !prefix.contains(':')
                        || after
                            .as_ref()
                            .is_some_and(|key| !valid_record_id(key) || !key.starts_with(&prefix))
                    {
                        return Err("storage_invalid_input".into());
                    }
                    let mut keys = records
                        .keys()
                        .filter(|key| key.starts_with(&prefix) && Some(*key) > after.as_ref());
                    let page: Vec<_> = keys.by_ref().take(8).cloned().collect();
                    let next = keys.next().and_then(|_| page.last().cloned());
                    (page, next)
                }
            };
            let response = json!({"entries":entries,"nextAfter":next}).to_string();
            return Ok((Zeroizing::new(response), None));
        }
        let selection = TransformSelection::parse(&raw)?;
        let read = |key: &String| records.get(key).map(|body| body.as_str());
        input["record"] = json!({"value": read(&selection.record)});
        if !selection.guards.is_empty() {
            input["guards"] = Value::Array(
                selection
                    .guards
                    .iter()
                    .map(|key| json!({"value": read(key)}))
                    .collect(),
            );
        }
        let output = TransformOutput::parse(&self.evaluate(worker, &input)?)?;
        if !parse_json(&output.response).is_ok_and(|value| value.is_object()) {
            return Err(INVALID.into());
        }
        Ok((
            output.response,
            output.value.map(|value| (selection.record, value)),
        ))
    }
}
