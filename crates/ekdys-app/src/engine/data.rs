//! Plugin-selected records over the original authenticated client connection.
//! Storage results do not commit application state or acknowledge durable events.

use super::{Commit, Engine, Input, MAX_INTEGER, RequestControl};
use serde::Serialize;

#[cfg(all(feature = "sqlcipher", unix))]
use {
    ekdys_core::{CallTicket, Capability},
    serde::Serializer,
    serde_json::Value,
    zeroize::Zeroizing,
};

#[cfg(all(feature = "sqlcipher", unix))]
#[path = "data/action.rs"]
mod action;
#[cfg(all(feature = "sqlcipher", unix))]
pub(super) use action::StorageAction;
#[cfg(all(feature = "sqlcipher", unix))]
#[path = "data/transform.rs"]
mod transform;
#[cfg(all(feature = "sqlcipher", unix))]
pub(super) use transform::PendingTransform;

pub enum DispatchResult {
    Event(Commit),
    Data(DataResult),
    Publication(super::PublicationResult),
    Upload(super::UploadResult),
}

impl DispatchResult {
    pub(super) fn is_failure(&self) -> bool {
        match self {
            Self::Event(_) => false,
            Self::Data(result) => result.is_failure(),
            Self::Publication(result) => result.is_failure(),
            Self::Upload(result) => result.is_failure(),
        }
    }
}

/// One complete storage result for its requesting connection only.
#[derive(Serialize)]
pub struct DataResult {
    version: u8,
    kind: &'static str,
    id: u64,
    #[serde(flatten)]
    outcome: Outcome,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum Outcome {
    #[cfg(all(feature = "sqlcipher", unix))]
    Read {
        operation: &'static str,
        revision: Option<String>,
        #[serde(serialize_with = "serialize_value")]
        value: Option<Zeroizing<String>>,
    },
    #[cfg(all(feature = "sqlcipher", unix))]
    Range {
        operation: &'static str,
        revision: Option<String>,
        #[serde(rename = "totalBytes")]
        total_bytes: Option<usize>,
        offset: usize,
        #[serde(serialize_with = "serialize_value")]
        value: Option<Zeroizing<String>>,
    },
    #[cfg(all(feature = "sqlcipher", unix))]
    Committed {
        operation: &'static str,
        revision: String,
        #[serde(serialize_with = "serialize_value")]
        value: Option<Zeroizing<String>>,
    },
    Rejected {
        code: &'static str,
    },
    Unknown {
        code: &'static str,
    },
}

#[cfg(all(feature = "sqlcipher", unix))]
fn serialize_value<S: Serializer>(
    value: &Option<Zeroizing<String>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match value {
        Some(value) => serializer.serialize_some(value.as_str()),
        None => serializer.serialize_none(),
    }
}

impl DataResult {
    pub fn into_outcome(self) -> Outcome {
        self.outcome
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    pub fn request_id(&self) -> u64 {
        self.id
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    pub fn project_reply(
        &mut self,
        project: impl FnOnce(&mut Zeroizing<String>) -> Result<(), &'static str>,
    ) {
        let (value, committed) = match &mut self.outcome {
            Outcome::Read {
                value: Some(value), ..
            } => (value, false),
            Outcome::Committed {
                value: Some(value), ..
            } => (value, true),
            _ => return,
        };
        if let Err(code) = project(value) {
            self.outcome = if committed {
                Outcome::Unknown { code }
            } else {
                Outcome::Rejected { code }
            };
        }
    }

    pub(super) fn is_failure(&self) -> bool {
        matches!(
            self.outcome,
            Outcome::Rejected { .. } | Outcome::Unknown { .. }
        )
    }

    pub(super) fn new(id: u64, outcome: Outcome) -> Self {
        Self {
            version: 1,
            kind: "data_result",
            id,
            outcome,
        }
    }

    pub(super) fn failure(id: u64, code: &'static str) -> Self {
        let outcome = match code {
            "storage_commit_unknown" | "storage_commit_unknown_rollback_failed" => {
                Outcome::Unknown { code }
            }
            _ => Outcome::Rejected { code },
        };
        Self::new(id, outcome)
    }
}

impl Engine {
    /// A trusted ingress supplies an authenticated subject and selected app input.
    /// IDs and revisions share the ordinary data path's source of truth.
    pub fn dispatch_selected_data(
        &mut self,
        subject: &str,
        application: &str,
        action: &str,
        value: &str,
        control: &RequestControl<'_>,
    ) -> Result<DataResult, &'static str> {
        control.check_commit()?;
        if self.app.manifest().id != application {
            return Err("application_unavailable");
        }
        let index = self.subject_index(subject)?;
        self.dispatch_participant(subject, action, value, Some(index), control)
    }

    /// An authenticated account may use an explicitly selected application input.
    /// The ingress owns account authorization and rechecks it through RequestControl.
    #[cfg(all(feature = "sqlcipher", unix))]
    pub fn dispatch_authenticated_account_input(
        &mut self,
        account: &str,
        application: &str,
        action: &str,
        value: &str,
        control: &RequestControl<'_>,
    ) -> Result<DataResult, &'static str> {
        control.check_commit()?;
        if self.app.manifest().id != application {
            return Err("application_unavailable");
        }
        let subject = crate::subjects::account_subject(account)?;
        let index = self.subject_ids.iter().position(|id| id == &subject);
        self.dispatch_participant(&subject, action, value, index, control)
    }

    fn dispatch_participant(
        &mut self,
        subject: &str,
        action: &str,
        value: &str,
        index: Option<usize>,
        control: &RequestControl<'_>,
    ) -> Result<DataResult, &'static str> {
        let counter = match index {
            Some(index) => &mut self.highest_request[index],
            #[cfg(all(feature = "sqlcipher", unix))]
            None => &mut self.participant_request,
            #[cfg(not(all(feature = "sqlcipher", unix)))]
            None => return Err("invalid_subject"),
        };
        let id = counter
            .checked_add(1)
            .filter(|id| *id <= MAX_INTEGER)
            .ok_or("request_id_exhausted")?;
        *counter = id;
        #[cfg(all(feature = "sqlcipher", unix))]
        if let Some(request) = value.strip_prefix(ekdys_core::PLUGIN_API_REQUEST_PREFIX) {
            return Ok(self.dispatch_plugin_api(subject, id, request, control));
        }
        let input = Input {
            version: 1,
            kind: "data".into(),
            id,
            revision: self.revision,
            input_revision: self.input_revision,
            action: action.into(),
            value: value.into(),
        };
        Ok(self.dispatch_data(subject, input, Some(control)))
    }

    pub(super) fn dispatch_data(
        &mut self,
        subject: &str,
        input: Input,
        control: Option<&RequestControl<'_>>,
    ) -> DataResult {
        let id = input.id;
        #[cfg(all(feature = "sqlcipher", unix))]
        let result = self.apply_data(subject, input, control);
        #[cfg(not(all(feature = "sqlcipher", unix)))]
        let result = (|| {
            let view = self.view()?;
            self.validate_input_revisions(view, input.revision, input.input_revision)?;
            Self::validate_public_input(view, &input.action, &input.value)?;
            self.apply_data(subject, input, control)
        })();
        match result {
            Ok(result) => result,
            Err(code) => DataResult::failure(id, code),
        }
    }

    #[cfg(not(all(feature = "sqlcipher", unix)))]
    fn apply_data(
        &mut self,
        _subject: &str,
        _input: Input,
        _control: Option<&RequestControl<'_>>,
    ) -> Result<DataResult, &'static str> {
        Err("storage_unsupported")
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    fn apply_data(
        &mut self,
        subject: &str,
        input: Input,
        control: Option<&RequestControl<'_>>,
    ) -> Result<DataResult, &'static str> {
        let (pending, job) = self.prepare_data_selection(subject, input, control)?;
        let stopped = || Self::check_request(control).is_err();
        let evaluated = job.execute(&stopped);
        self.complete_data_selection(pending, evaluated, control, None)
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    pub(super) fn finish_selected_data(
        &mut self,
        id: u64,
        ticket: CallTicket,
        action: StorageAction,
        control: Option<&RequestControl<'_>>,
    ) -> Result<DataResult, &'static str> {
        Self::check_request(control)?;
        let store = self.storage.as_mut().ok_or("storage_unavailable")?;
        let outcome = match action {
            StorageAction::WriteUpload { .. } | StorageAction::Transform { .. } => {
                return Err("invalid_storage_action");
            }
            StorageAction::Read { record } => {
                let record = store.begin_read(&self.host, &record)?.finish(&self.host)?;
                let (revision, value) = text_record(record, MAX_DATA_BYTES)?;
                Outcome::Read {
                    operation: "read",
                    revision: revision.map(|revision| revision.to_string()),
                    value,
                }
            }
            StorageAction::ReadRange { record, range } => {
                let chunk = store
                    .begin_read_range(&self.host, &record, range)?
                    .finish(&self.host)?;
                match chunk {
                    Some(chunk) => Outcome::Range {
                        operation: "read_range",
                        revision: Some(chunk.revision.to_string()),
                        total_bytes: Some(chunk.total_bytes),
                        offset: chunk.offset,
                        value: Some(Zeroizing::new(data_encoding::BASE64.encode(&chunk.value))),
                    },
                    None => Outcome::Range {
                        operation: "read_range",
                        revision: None,
                        total_bytes: None,
                        offset: 0,
                        value: None,
                    },
                }
            }
            StorageAction::Write {
                record,
                expected,
                value,
            } => {
                let pending = store.begin_write(
                    &self.host,
                    &record,
                    expected,
                    value.as_bytes(),
                    ekdys_storage::Compression::Disabled,
                )?;
                let revision = commit_write(
                    pending,
                    &self.host,
                    &self.app.manifest().id,
                    &ticket,
                    || Self::check_request(control),
                )?;
                return Ok(DataResult::new(
                    id,
                    Outcome::Committed {
                        operation: "write",
                        revision: revision.to_string(),
                        value: None,
                    },
                ));
            }
        };
        self.host
            .finish_call(&self.app.manifest().id, ticket, Capability::AppHandle)
            .map_err(|error| error.code())?;
        Self::check_request(control)?;
        Ok(DataResult::new(id, outcome))
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    pub(super) fn select_storage_action(
        &mut self,
        subject: &str,
        id: u64,
        action: &str,
        value: &str,
        control: Option<&RequestControl<'_>>,
    ) -> Result<StorageAction, &'static str> {
        let request = self.serialize_storage_request(subject, id, action, value);
        let raw = self
            .evaluate_application(&request, false, Some((subject, id)), control)
            .map_err(crate::CallError::code)?;
        drop(request);
        StorageAction::parse(&raw)
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    pub(super) fn serialize_storage_request(
        &self,
        subject: &str,
        id: u64,
        action: &str,
        value: &str,
    ) -> Zeroizing<String> {
        self.serialize_data_input(subject, id, action, value, None, &[])
            .expect("validated data request must serialize within its budget")
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    fn serialize_data_input(
        &self,
        subject: &str,
        id: u64,
        action: &str,
        value: &str,
        record: Option<RecordInput<'_>>,
        guards: &[RecordInput<'_>],
    ) -> Result<Zeroizing<String>, &'static str> {
        super::json_budget::serialize_json_with_budget(
            &DataInput {
                data_version: 1,
                state: &self.state,
                record,
                guards,
                request: DataRequest {
                    id,
                    source: subject,
                    action,
                    value,
                },
            },
            ekdys_core::MAX_JSON_BYTES,
        )
        .map_err(|_| "storage_value_unsupported")
    }
}

#[cfg(all(feature = "sqlcipher", unix))]
pub(super) const MAX_DATA_BYTES: usize = 2_048;

#[cfg(all(feature = "sqlcipher", unix))]
fn text_record(
    record: Option<ekdys_storage::Record>,
    max_bytes: usize,
) -> Result<(Option<u64>, Option<Zeroizing<String>>), &'static str> {
    let Some(mut record) = record else {
        return Ok((None, None));
    };
    if record.value.len() > max_bytes || std::str::from_utf8(&record.value).is_err() {
        return Err("storage_value_unsupported");
    }
    let value = String::from_utf8(std::mem::take(&mut *record.value))
        .expect("record UTF-8 was validated before moving its buffer");
    Ok((Some(record.revision), Some(Zeroizing::new(value))))
}

#[cfg(all(feature = "sqlcipher", unix))]
fn commit_write(
    pending: ekdys_storage::PendingWrite<'_>,
    host: &ekdys_core::Host,
    application: &str,
    ticket: &CallTicket,
    current: impl FnOnce() -> Result<(), &'static str>,
) -> Result<u64, &'static str> {
    let authorized = host
        .validate_call(application, ticket, Capability::AppHandle)
        .map_err(|error| error.code())
        .and_then(|()| current());
    if let Err(code) = authorized {
        pending.cancel()?;
        return Err(code);
    }
    pending.commit(host)
}

#[cfg(all(feature = "sqlcipher", unix))]
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DataInput<'a> {
    data_version: u8,
    state: &'a Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    record: Option<RecordInput<'a>>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    guards: &'a [RecordInput<'a>],
    request: DataRequest<'a>,
}

#[cfg(all(feature = "sqlcipher", unix))]
#[derive(Serialize)]
struct RecordInput<'a> {
    #[serde(rename = "fileTransferLimit", skip_serializing_if = "Option::is_none")]
    file_transfer_limit: Option<String>,
    value: Option<&'a str>,
}

#[cfg(all(feature = "sqlcipher", unix))]
#[derive(Serialize)]
struct DataRequest<'a> {
    id: u64,
    source: &'a str,
    action: &'a str,
    value: &'a str,
}
