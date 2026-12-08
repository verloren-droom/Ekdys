//! A projection or revision-checked replacement of one selected record.

use super::{DataResult, MAX_DATA_BYTES, Outcome, RecordInput, commit_write, text_record};
use crate::engine::{
    Engine, RequestControl, SelectionJob, json_budget::serialize_json_with_budget, protocol::one,
};
use ekdys_core::{CallTicket, Capability, JsonObject, MAX_JSON_BYTES};
use serde::{Deserialize, de};
use zeroize::Zeroizing;

const MAX_RECORD_BYTES: usize = 32 * 1024;

pub(in super::super) struct PendingTransform {
    record: String,
    revision: Option<u64>,
    storage_generation: u64,
    ticket: CallTicket,
    guards: Vec<(String, Option<u64>)>,
    projected: Vec<(String, Option<u64>)>,
    file_limit: Option<Option<u64>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Output {
    #[serde(rename = "dataVersion", deserialize_with = "one")]
    _data_version: u8,
    #[serde(deserialize_with = "replacement")]
    value: Option<Zeroizing<String>>,
    #[serde(deserialize_with = "super::action::bounded::<_, MAX_DATA_BYTES>")]
    response: Zeroizing<String>,
}

fn replacement<'de, D: de::Deserializer<'de>>(d: D) -> Result<Option<Zeroizing<String>>, D::Error> {
    #[derive(Deserialize)]
    struct Text(
        #[serde(deserialize_with = "super::action::bounded::<_, MAX_RECORD_BYTES>")]
        Zeroizing<String>,
    );
    Option::<Text>::deserialize(d).map(|text| text.map(|Text(text)| text))
}

impl Engine {
    pub(in super::super) fn prepare_transform(
        &mut self,
        subject: &str,
        id: u64,
        action: &str,
        value: &str,
        (record, guards, use_policy): (String, Vec<String>, bool),
    ) -> Result<(PendingTransform, SelectionJob), &'static str> {
        let store = self.storage.as_mut().ok_or("storage_unavailable")?;
        let ticket = self
            .host
            .begin_call(&self.app.manifest().id, Capability::StorageRead)
            .map_err(|error| error.code())?;
        let snapshot = store.begin_read(&self.host, &record)?.finish(&self.host)?;
        let (revision, body) = text_record(snapshot, MAX_RECORD_BYTES)?;
        let mut guard_reads = Vec::with_capacity(guards.len());
        let mut guard_bodies = Vec::with_capacity(guards.len());
        for key in guards {
            let snapshot = store.begin_read(&self.host, &key)?.finish(&self.host)?;
            let (revision, body) = text_record(snapshot, MAX_RECORD_BYTES)?;
            guard_reads.push((key, revision));
            guard_bodies.push(body);
        }
        let file_limit = use_policy
            .then(|| {
                crate::engine::file_limit(self.file_limit_reader.as_deref())
                    .map(|limit| limit.bytes)
            })
            .transpose()?;
        let pending = PendingTransform {
            file_limit,
            record,
            revision,
            storage_generation: self.storage_generation,
            ticket,
            guards: guard_reads,
            projected: Vec::new(),
        };
        let input = self.serialize_data_input(
            subject,
            id,
            action,
            value,
            Some(RecordInput {
                file_transfer_limit: file_limit.flatten().map(|n| n.to_string()),
                value: body.as_deref().map(String::as_str),
            }),
            &guard_bodies
                .iter()
                .map(|body| RecordInput {
                    file_transfer_limit: None,
                    value: body.as_deref().map(String::as_str),
                })
                .collect::<Vec<_>>(),
        )?;
        Ok((pending, self.selection_job(input)))
    }

    /// Read a bounded page selected by the plugin after inspecting its primary record.
    /// The final evaluator can only return a projection. Every read uses the same Store
    /// and all selected revisions are checked again before the result leaves the actor.
    pub(in super::super) fn prepare_projection(
        &mut self,
        pending: &mut PendingTransform,
        raw: &str,
        request: &crate::engine::PendingData,
        control: Option<&RequestControl<'_>>,
    ) -> Result<Option<SelectionJob>, &'static str> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Selection {
            #[serde(rename = "dataVersion", deserialize_with = "one")]
            _version: u8,
            records: Vec<String>,
            #[serde(deserialize_with = "super::action::bounded::<_, MAX_DATA_BYTES>")]
            context: Zeroizing<String>,
        }
        // Ordinary reads and writes retain their existing one-record path.
        if !pending.projected.is_empty() || raw.len() > 4096 {
            return Ok(None);
        }
        let Ok(JsonObject(plan)) = serde_json::from_str::<JsonObject<Selection>>(raw) else {
            return Ok(None);
        };
        if !(1..=8).contains(&plan.records.len())
            || plan.records.iter().enumerate().any(|(i, key)| {
                !ekdys_storage::valid_identifier(key) || plan.records[..i].contains(key)
            })
        {
            return Err("invalid_storage_action");
        }
        if self.storage_generation != pending.storage_generation {
            return Err("storage_revision_conflict");
        }
        let mut input = request.evaluation_input(self);
        let store = self.storage.as_mut().ok_or("storage_unavailable")?;
        pending.validate_reads(store, &self.host)?;
        // The input is our own serialized DataInput object, with a bounded JSON string per value.
        input.pop();
        input.push_str(",\"projection\":{\"context\":");
        input.push_str(&Zeroizing::new(
            serde_json::to_string(plan.context.as_str()).expect("string"),
        ));
        input.push_str(",\"values\":[");
        for key in plan.records {
            Self::check_request(control)?;
            let snapshot = store.begin_read(&self.host, &key)?.finish(&self.host)?;
            let (revision, value) = text_record(snapshot, MAX_RECORD_BYTES)?;
            let remaining = MAX_JSON_BYTES.saturating_sub(input.len() + 4);
            let Ok(encoded) = serialize_json_with_budget(&value.as_deref(), remaining) else {
                break;
            };
            if !pending.projected.is_empty() {
                input.push(',');
            }
            input.push_str(&encoded);
            pending.projected.push((key, revision));
        }
        if pending.projected.is_empty() {
            return Err("storage_value_unsupported");
        }
        input.push_str("]}}");
        Ok(Some(self.selection_job(input)))
    }

    pub(in super::super) fn finish_transform(
        &mut self,
        id: u64,
        app_ticket: &CallTicket,
        pending: PendingTransform,
        raw: &str,
        control: Option<&RequestControl<'_>>,
        read_only: bool,
    ) -> Result<DataResult, &'static str> {
        if raw.len() > MAX_JSON_BYTES {
            return Err("invalid_storage_action");
        }
        let JsonObject(output): JsonObject<Output> =
            serde_json::from_str(raw).map_err(|_| "invalid_storage_action")?;
        if self.storage_generation != pending.storage_generation {
            return Err("storage_revision_conflict");
        }
        let store = self.storage.as_mut().ok_or("storage_unavailable")?;
        pending.validate_reads(store, &self.host)?;
        if output.value.is_some() && (read_only || !pending.projected.is_empty()) {
            return Err("invalid_storage_action");
        }
        let application = &self.app.manifest().id;
        let limit = pending
            .file_limit
            .map(|_| crate::engine::file_limit(self.file_limit_reader.as_deref()))
            .transpose()?;
        if limit.as_ref().map(|current| current.bytes) != pending.file_limit {
            return Err("file_transfer_policy_changed");
        }
        let current = || control.map_or(Ok(()), RequestControl::check_commit);
        let outcome = if let Some(value) = output.value {
            let write = store.begin_write(
                &self.host,
                &pending.record,
                pending.revision,
                value.as_bytes(),
                ekdys_storage::Compression::Disabled,
            )?;
            let revision = commit_write(write, &self.host, application, app_ticket, current)?;
            Outcome::Committed {
                operation: "transform",
                revision: revision.to_string(),
                value: Some(output.response),
            }
        } else {
            self.host
                .validate_call(application, app_ticket, Capability::AppHandle)
                .map_err(|error| error.code())?;
            current()?;
            Outcome::Read {
                operation: "transform",
                revision: pending.revision.map(|revision| revision.to_string()),
                value: Some(output.response),
            }
        };
        Ok(DataResult::new(id, outcome))
    }
}

impl PendingTransform {
    fn validate_reads(
        &self,
        store: &mut ekdys_storage::Store,
        host: &ekdys_core::Host,
    ) -> Result<(), &'static str> {
        store.validate_record_read(host, &self.ticket, &self.record, self.revision)?;
        for (record, revision) in self.guards.iter().chain(&self.projected) {
            store.validate_record_read(host, &self.ticket, record, *revision)?;
        }
        Ok(())
    }
}
