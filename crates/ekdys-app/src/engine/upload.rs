//! One bounded candidate per authenticated subject; no native transaction spans messages.

use super::{
    Engine, RequestControl,
    protocol::{safe_integer, one},
};
use serde::{Deserialize, Serialize, de};
use serde_json::Value;

#[cfg(all(feature = "sqlcipher", unix))]
use {
    super::data::StorageAction,
    ekdys_core::{CallTicket, Capability},
    std::time::Instant,
    zeroize::Zeroizing,
};

#[cfg(all(feature = "sqlcipher", unix))]
const CHUNK_BYTES: usize = 4_096;

#[derive(Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Request {
    Begin {
        #[serde(deserialize_with = "one")]
        version: u8,
        kind: String,
        #[serde(deserialize_with = "safe_integer")]
        id: u64,
        #[serde(deserialize_with = "safe_integer")]
        revision: u64,
        #[serde(deserialize_with = "safe_integer")]
        input_revision: u64,
        action: String,
        value: String,
    },
    Append {
        #[serde(deserialize_with = "one")]
        version: u8,
        kind: String,
        #[serde(deserialize_with = "safe_integer")]
        id: u64,
        #[serde(deserialize_with = "safe_integer")]
        upload_id: u64,
        #[serde(deserialize_with = "offset")]
        offset: usize,
        value: String,
    },
    Cancel {
        #[serde(deserialize_with = "one")]
        version: u8,
        kind: String,
        #[serde(deserialize_with = "safe_integer")]
        id: u64,
        #[serde(deserialize_with = "safe_integer")]
        upload_id: u64,
    },
}

fn offset<'de, D: de::Deserializer<'de>>(input: D) -> Result<usize, D::Error> {
    let value = f64::deserialize(input)?;
    if (0.0..=65_536.0).contains(&value) && value.fract() == 0.0 {
        Ok(value as usize)
    } else {
        Err(de::Error::custom("invalid offset"))
    }
}

impl Request {
    fn identity(&self) -> (u8, &str, u64, u64) {
        match self {
            Self::Begin {
                version, kind, id, ..
            } => (*version, kind, *id, *id),
            Self::Append {
                version,
                kind,
                id,
                upload_id,
                ..
            }
            | Self::Cancel {
                version,
                kind,
                id,
                upload_id,
            } => (*version, kind, *id, *upload_id),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadResult {
    version: u8,
    kind: &'static str,
    id: u64,
    upload_id: u64,
    #[serde(flatten)]
    outcome: Outcome,
}

#[derive(Serialize)]
#[serde(
    tag = "status",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
enum Outcome {
    #[cfg(all(feature = "sqlcipher", unix))]
    Staged {
        code: &'static str,
        next_offset: usize,
        total_bytes: usize,
    },
    #[cfg(all(feature = "sqlcipher", unix))]
    Committed {
        code: &'static str,
        record_revision: String,
    },
    #[cfg(all(feature = "sqlcipher", unix))]
    Cancelled {
        code: &'static str,
    },
    Rejected {
        code: &'static str,
    },
    Unknown {
        code: &'static str,
    },
}

impl UploadResult {
    fn new(id: u64, upload_id: u64, outcome: Outcome) -> Self {
        Self {
            version: 1,
            kind: "upload_result",
            id,
            upload_id,
            outcome,
        }
    }

    fn failure(id: u64, upload_id: u64, code: &'static str) -> Self {
        let outcome = match code {
            "storage_commit_unknown" | "storage_commit_unknown_rollback_failed" => {
                Outcome::Unknown { code }
            }
            _ => Outcome::Rejected { code },
        };
        Self::new(id, upload_id, outcome)
    }

    pub(super) fn is_failure(&self) -> bool {
        matches!(
            self.outcome,
            Outcome::Rejected { .. } | Outcome::Unknown { .. }
        )
    }
}

#[cfg(all(feature = "sqlcipher", unix))]
#[derive(PartialEq, Eq)]
struct Target {
    record: String,
    expected: Option<u64>,
    total_bytes: usize,
}

#[cfg(all(feature = "sqlcipher", unix))]
impl Target {
    fn from_action(action: StorageAction) -> Result<Self, &'static str> {
        match action {
            StorageAction::WriteUpload {
                record,
                expected,
                total_bytes,
            } => Ok(Self {
                record,
                expected,
                total_bytes,
            }),
            _ => Err("invalid_storage_action"),
        }
    }
}

#[cfg(all(feature = "sqlcipher", unix))]
struct Selection {
    revision: u64,
    input_revision: u64,
    action: String,
    value: Zeroizing<String>,
}

#[cfg(all(feature = "sqlcipher", unix))]
pub(super) struct Upload {
    connection: u64,
    id: u64,
    deadline: Instant,
    selection: Selection,
    target: Target,
    app_ticket: CallTicket,
    write_ticket: CallTicket,
    value: Zeroizing<Vec<u8>>,
    received: usize,
}

impl Engine {
    pub(super) fn dispatch_upload(
        &mut self,
        subject: &str,
        subject_index: usize,
        connection: Option<u64>,
        parsed: Value,
        control: Option<&RequestControl<'_>>,
    ) -> Result<UploadResult, &'static str> {
        let request: Request = match serde_json::from_value(parsed) {
            Ok(request) => request,
            Err(_) => {
                if let Some(connection) = connection {
                    self.discard_upload_index(subject_index, connection);
                }
                return Err("invalid_input");
            }
        };
        let (version, kind, id, upload_id) = request.identity();
        if version != 1 || kind != "upload" {
            return Err("invalid_input");
        }
        if id <= self.highest_request[subject_index] {
            if let Some(connection) = connection {
                self.discard_upload_index(subject_index, connection);
            }
            return Ok(UploadResult::failure(id, upload_id, "request_repeated"));
        }
        self.highest_request[subject_index] = id;
        let Some(connection) = connection.filter(|connection| *connection != 0) else {
            return Ok(UploadResult::failure(
                id,
                upload_id,
                "upload_connection_required",
            ));
        };
        let Some(control) = control else {
            return Ok(UploadResult::failure(
                id,
                upload_id,
                "upload_connection_required",
            ));
        };
        let result = self.apply_upload(subject, subject_index, connection, request, control);
        Ok(match result {
            Ok(outcome) => UploadResult::new(id, upload_id, outcome),
            Err(code) => {
                self.discard_upload_index(subject_index, connection);
                UploadResult::failure(id, upload_id, code)
            }
        })
    }

    #[cfg(not(all(feature = "sqlcipher", unix)))]
    fn apply_upload(
        &mut self,
        _subject: &str,
        _index: usize,
        _connection: u64,
        request: Request,
        _control: &RequestControl<'_>,
    ) -> Result<Outcome, &'static str> {
        // Parsing remains strict on unsupported targets; no bytes are staged.
        match request {
            Request::Begin {
                revision,
                input_revision,
                action,
                value,
                ..
            } => {
                let _ = (revision, input_revision, action, value);
            }
            Request::Append { offset, value, .. } => {
                let _ = (offset, value);
            }
            Request::Cancel { .. } => {}
        }
        Err("storage_unsupported")
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    fn apply_upload(
        &mut self,
        subject: &str,
        index: usize,
        connection: u64,
        request: Request,
        control: &RequestControl<'_>,
    ) -> Result<Outcome, &'static str> {
        match request {
            Request::Begin {
                id,
                revision,
                input_revision,
                action,
                value,
                ..
            } => {
                let value = Zeroizing::new(value);
                if self.uploads[index].is_some() {
                    return Err("upload_in_progress");
                }
                self.storage
                    .as_ref()
                    .ok_or("storage_unavailable")?
                    .check_write_ready(&self.host)?;
                let view = self.view()?;
                self.validate_input_revisions(view, revision, input_revision)?;
                Self::validate_public_input(view, &action, &value)?;
                let app_ticket = self
                    .host
                    .begin_call(&self.app.manifest().id, Capability::AppHandle)
                    .map_err(|error| error.code())?;
                let write_ticket = self
                    .host
                    .begin_call(&self.app.manifest().id, Capability::StorageWrite)
                    .map_err(|error| error.code())?;
                let target = Target::from_action(self.select_storage_action(
                    subject,
                    id,
                    &action,
                    &value,
                    Some(control),
                )?)?;
                self.host
                    .validate_call(&self.app.manifest().id, &app_ticket, Capability::AppHandle)
                    .map_err(|error| error.code())?;
                self.host
                    .validate_call(
                        &self.app.manifest().id,
                        &write_ticket,
                        Capability::StorageWrite,
                    )
                    .map_err(|error| error.code())?;
                Self::check_request(Some(control))?;
                let total_bytes = target.total_bytes;
                super::file_limit(self.file_limit_reader.as_deref())?.check(total_bytes)?;
                self.uploads[index] = Some(Upload {
                    connection,
                    id,
                    deadline: control.deadline(),
                    selection: Selection {
                        revision,
                        input_revision,
                        action,
                        value,
                    },
                    target,
                    app_ticket,
                    write_ticket,
                    value: Zeroizing::new(vec![0; total_bytes]),
                    received: 0,
                });
                Ok(Outcome::Staged {
                    code: "upload_staged",
                    next_offset: 0,
                    total_bytes,
                })
            }
            Request::Append {
                upload_id,
                offset,
                value,
                ..
            } => {
                let value = Zeroizing::new(value);
                let mut upload = self.take_upload(index, connection, upload_id)?;
                let control = control.until(upload.deadline);
                Self::check_request(Some(&control))?;
                self.check_upload(&upload)?;
                let remaining = upload.value.len() - upload.received;
                let count = remaining.min(CHUNK_BYTES);
                if offset != upload.received || value.len() != count.div_ceil(3) * 4 {
                    return Err("invalid_upload_chunk");
                }
                // The library accepts concatenated padded inputs. The public
                // protocol accepts exactly one canonical encoding per chunk.
                let padding = (3 - count % 3) % 3;
                let (symbols, suffix) = value.as_bytes().split_at(value.len() - padding);
                if symbols.contains(&b'=') || suffix.iter().any(|byte| *byte != b'=') {
                    return Err("invalid_upload_chunk");
                }
                // The library needs up to two padding bytes beyond the decoded
                // length. Keep that scratch bounded and wipe it on every exit.
                let mut decoded = Zeroizing::new([0u8; CHUNK_BYTES + 2]);
                let capacity = data_encoding::BASE64
                    .decode_len(value.len())
                    .map_err(|_| "invalid_upload_chunk")?;
                let written = data_encoding::BASE64
                    .decode_mut(value.as_bytes(), &mut decoded[..capacity])
                    .map_err(|_| "invalid_upload_chunk")?;
                if written != count {
                    return Err("invalid_upload_chunk");
                }
                upload.value[offset..offset + count].copy_from_slice(&decoded[..count]);
                upload.received += count;
                Self::check_request(Some(&control))?;
                self.check_upload(&upload)?;
                if upload.received < upload.value.len() {
                    let outcome = Outcome::Staged {
                        code: "upload_staged",
                        next_offset: upload.received,
                        total_bytes: upload.value.len(),
                    };
                    self.uploads[index] = Some(upload);
                    return Ok(outcome);
                }
                let final_target = Target::from_action(self.select_storage_action(
                    subject,
                    upload.id,
                    &upload.selection.action,
                    &upload.selection.value,
                    Some(&control),
                )?)?;
                if final_target != upload.target {
                    return Err("upload_selection_changed");
                }
                self.check_upload(&upload)?;
                Self::check_request(Some(&control))?;
                let limit = super::file_limit(self.file_limit_reader.as_deref())?;
                limit.check(upload.target.total_bytes)?;
                let store = self.storage.as_mut().ok_or("storage_unavailable")?;
                let pending = store.begin_write(
                    &self.host,
                    &upload.target.record,
                    upload.target.expected,
                    &upload.value,
                    ekdys_storage::Compression::Disabled,
                )?;
                let authorized = self
                    .host
                    .finish_call(
                        &self.app.manifest().id,
                        upload.app_ticket,
                        Capability::AppHandle,
                    )
                    .and_then(|()| {
                        self.host.finish_call(
                            &self.app.manifest().id,
                            upload.write_ticket,
                            Capability::StorageWrite,
                        )
                    })
                    .map_err(|error| error.code())
                    .and_then(|()| Self::check_request(Some(&control)));
                if let Err(error) = authorized {
                    pending.cancel()?;
                    return Err(error);
                }
                let revision = pending.commit(&self.host)?;
                Ok(Outcome::Committed {
                    code: "storage_committed",
                    record_revision: revision.to_string(),
                })
            }
            Request::Cancel { upload_id, .. } => {
                let upload = self.take_upload(index, connection, upload_id)?;
                let control = control.until(upload.deadline);
                Self::check_request(Some(&control))?;
                Ok(Outcome::Cancelled {
                    code: "upload_cancelled",
                })
            }
        }
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    fn take_upload(
        &mut self,
        index: usize,
        connection: u64,
        id: u64,
    ) -> Result<Upload, &'static str> {
        let upload = self.uploads[index].take().ok_or("upload_missing")?;
        if upload.connection != connection || upload.id != id {
            return Err("upload_missing");
        }
        Ok(upload)
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    fn check_upload(&self, upload: &Upload) -> Result<(), &'static str> {
        super::file_limit(self.file_limit_reader.as_deref())?.check(upload.target.total_bytes)?;
        self.storage
            .as_ref()
            .ok_or("storage_unavailable")?
            .check_write_ready(&self.host)?;
        let view = self.view()?;
        self.validate_input_revisions(
            view,
            upload.selection.revision,
            upload.selection.input_revision,
        )?;
        Self::validate_public_input(view, &upload.selection.action, &upload.selection.value)?;
        self.host
            .validate_call(
                &self.app.manifest().id,
                &upload.app_ticket,
                Capability::AppHandle,
            )
            .and_then(|()| {
                self.host.validate_call(
                    &self.app.manifest().id,
                    &upload.write_ticket,
                    Capability::StorageWrite,
                )
            })
            .map_err(|error| error.code())
    }

    pub fn prune_uploads(&mut self) {
        #[cfg(all(feature = "sqlcipher", unix))]
        for index in 0..self.uploads.len() {
            let invalid = self.uploads[index].as_ref().is_some_and(|upload| {
                Instant::now() >= upload.deadline || self.check_upload(upload).is_err()
            });
            if invalid {
                self.uploads[index] = None;
            }
        }
    }

    pub fn discard_connection_upload(&mut self, subject: u8, connection: u64) {
        if let Some(index) = usize::from(subject)
            .checked_sub(1)
            .filter(|index| *index < super::SUBJECT_COUNT)
        {
            self.discard_upload_index(index, connection);
        }
    }

    fn discard_upload_index(&mut self, index: usize, connection: u64) {
        #[cfg(all(feature = "sqlcipher", unix))]
        if self.uploads[index]
            .as_ref()
            .is_some_and(|upload| upload.connection == connection)
        {
            self.uploads[index] = None;
        }
        #[cfg(not(all(feature = "sqlcipher", unix)))]
        let _ = (index, connection);
    }

    pub fn clear_uploads(&mut self) {
        #[cfg(all(feature = "sqlcipher", unix))]
        for upload in &mut self.uploads {
            *upload = None;
        }
    }
}
