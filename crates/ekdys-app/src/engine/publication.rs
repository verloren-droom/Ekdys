//! Immutable event declarations, independent of mutable application state and delivery.

use super::RequestControl;
use super::{
    Engine,
    protocol::{safe_integer, one},
};
use crate::encoding::parse_hex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::Zeroizing;

#[cfg(all(feature = "sqlcipher", unix))]
use {
    super::{EvaluatedSelection, SelectionJob, fits_json_budget, identifier},
    crate::encoding::encode_hex,
    ekdys_core::{CallTicket, Capability, parse_json},
    ekdys_storage::EventKey,
    ring::digest::{Context as DigestContext, SHA256},
};

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Publish {
        #[serde(deserialize_with = "one")]
        version: u8,
        kind: String,
        #[serde(deserialize_with = "safe_integer")]
        id: u64,
        key: String,
        #[serde(deserialize_with = "safe_integer")]
        revision: u64,
        #[serde(rename = "inputRevision", deserialize_with = "safe_integer")]
        input_revision: u64,
        action: String,
        #[serde(deserialize_with = "secret_string")]
        value: Zeroizing<String>,
    },
    Lookup {
        #[serde(deserialize_with = "one")]
        version: u8,
        kind: String,
        #[serde(deserialize_with = "safe_integer")]
        id: u64,
        key: String,
    },
}

fn secret_string<'de, D>(deserializer: D) -> Result<Zeroizing<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    String::deserialize(deserializer).map(Zeroizing::new)
}

impl Request {
    fn parse(parsed: Value) -> Result<Self, &'static str> {
        let request: Self = serde_json::from_value(parsed).map_err(|_| "invalid_input")?;
        let (version, kind, _, key) = request.identity();
        if version != 1
            || kind != "event"
            || !parse_hex::<16>(key).is_some_and(|bytes| bytes != [0; 16])
        {
            return Err("invalid_input");
        }
        Ok(request)
    }

    fn identity(&self) -> (u8, &str, u64, &str) {
        match self {
            Self::Publish {
                version,
                kind,
                id,
                key,
                ..
            }
            | Self::Lookup {
                version,
                kind,
                id,
                key,
            } => (*version, kind, *id, key),
        }
    }
}

#[derive(Serialize)]
pub struct PublicationResult {
    version: u8,
    kind: &'static str,
    id: u64,
    key: String,
    #[serde(flatten)]
    outcome: Outcome,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
enum Outcome {
    #[cfg(all(feature = "sqlcipher", unix))]
    Committed {
        duplicate: bool,
    },
    #[cfg(all(feature = "sqlcipher", unix))]
    Found {
        topic: String,
        payload: Value,
    },
    #[cfg(all(feature = "sqlcipher", unix))]
    Missing,
    Rejected {
        code: &'static str,
    },
    Unknown {
        code: &'static str,
    },
}

impl PublicationResult {
    fn from_result(id: u64, key: String, result: Result<Outcome, &'static str>) -> Self {
        let outcome = result.unwrap_or_else(|code| match code {
            "storage_commit_unknown" | "storage_commit_unknown_rollback_failed" => {
                Outcome::Unknown { code }
            }
            _ => Outcome::Rejected { code },
        });
        Self {
            version: 1,
            kind: "event_result",
            id,
            key,
            outcome,
        }
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    pub fn request_id(&self) -> u64 {
        self.id
    }

    pub(super) fn is_failure(&self) -> bool {
        matches!(
            self.outcome,
            Outcome::Rejected { .. } | Outcome::Unknown { .. }
        )
    }
}

/// Existing declarations still retain their original permit until FIFO finish.
#[cfg(all(feature = "sqlcipher", unix))]
pub enum PreparedPublication {
    Immediate(PublicationResult),
    Evaluation {
        pending: PendingPublication,
        job: Option<SelectionJob>,
    },
}

/// Actor-owned publication identity, authority and original request declaration.
#[cfg(all(feature = "sqlcipher", unix))]
pub struct PendingPublication {
    subject: String,
    request: Request,
    identity: EventKey,
    ticket: CallTicket,
    // Only a newly selected declaration depends on the current public view.
    snapshot: Option<(u64, u64)>,
}

#[cfg(all(feature = "sqlcipher", unix))]
impl PendingPublication {
    pub fn request_id(&self) -> u64 {
        self.request.identity().2
    }
}

impl Engine {
    pub(super) fn dispatch_publication(
        &mut self,
        subject: &str,
        subject_index: usize,
        parsed: Value,
        control: Option<&RequestControl<'_>>,
    ) -> Result<PublicationResult, &'static str> {
        #[cfg(all(feature = "sqlcipher", unix))]
        {
            match self.prepare_publication(subject, subject_index, parsed, control, true)? {
                PreparedPublication::Immediate(result) => Ok(result),
                PreparedPublication::Evaluation { pending, job } => {
                    let stopped = || Self::check_request(control).is_err();
                    let evaluated = job.map(|job| job.execute(&stopped));
                    // The outer synchronous dispatcher accounts for rejection.
                    Ok(self.finish_publication(pending, evaluated, control))
                }
            }
        }
        #[cfg(not(all(feature = "sqlcipher", unix)))]
        {
            let request = Request::parse(parsed)?;
            let (_, _, id, key) = request.identity();
            let result = if id <= self.highest_request[subject_index] {
                Err("request_repeated")
            } else {
                self.highest_request[subject_index] = id;
                self.apply_publication(subject, &request, control)
            };
            Ok(PublicationResult::from_result(id, key.into(), result))
        }
    }

    #[cfg(not(all(feature = "sqlcipher", unix)))]
    fn apply_publication(
        &mut self,
        _subject: &str,
        request: &Request,
        _control: Option<&RequestControl<'_>>,
    ) -> Result<Outcome, &'static str> {
        // Keep the declaration meaningful even on a target without a backend.
        if let Request::Publish {
            revision,
            input_revision,
            action,
            value,
            ..
        } = request
        {
            let view = self.view()?;
            self.validate_input_revisions(view, *revision, *input_revision)?;
            Self::validate_public_input(view, action, value)?;
        } else {
            self.view()?;
        }
        Err("storage_unsupported")
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    pub(super) fn prepare_publication(
        &mut self,
        subject: &str,
        subject_index: usize,
        parsed: Value,
        control: Option<&RequestControl<'_>>,
        allow_immediate: bool,
    ) -> Result<PreparedPublication, &'static str> {
        Self::check_request(control)?;
        let request = Request::parse(parsed)?;
        let (_, _, id, key) = request.identity();
        let key = key.to_owned();
        if id <= self.highest_request[subject_index] {
            return Ok(PreparedPublication::Immediate(
                PublicationResult::from_result(id, key, Err("request_repeated")),
            ));
        }
        // Even a preparation or selection failure spends the original ID once.
        self.highest_request[subject_index] = id;
        Ok(
            match self.prepare_publication_selection(subject, request, control, allow_immediate) {
                Ok(prepared) => prepared,
                Err(code) => PreparedPublication::Immediate(PublicationResult::from_result(
                    id,
                    key,
                    Err(code),
                )),
            },
        )
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    fn prepare_publication_selection(
        &mut self,
        subject: &str,
        request: Request,
        control: Option<&RequestControl<'_>>,
        allow_immediate: bool,
    ) -> Result<PreparedPublication, &'static str> {
        let (_, _, _, key) = request.identity();
        let ticket = self
            .host
            .begin_call(&self.app.manifest().id, Capability::AppHandle)
            .map_err(|error| error.code())?;
        let identity = EventKey::new(
            *self.app.sha256(),
            subject,
            parse_hex(key).ok_or("invalid_input")?,
        )?;
        // Lookup never selects: defer its sole Store read to FIFO completion.
        // Publish must distinguish a stored declaration before creating a job.
        let stored = if matches!(&request, Request::Publish { .. }) {
            self.read_publication(subject, key, &identity)?
        } else {
            None
        };
        let exists = stored.is_some();
        if allow_immediate && let Some(record) = stored {
            // No earlier selection owner exists, so no management or Store work
            // can interleave this read with its final authorization and receipt.
            self.host
                .finish_call(&self.app.manifest().id, ticket, Capability::AppHandle)
                .map_err(|error| error.code())?;
            Self::check_request(control)?;
            let Request::Publish {
                id, action, value, ..
            } = &request
            else {
                unreachable!("only publish performs the preparation read")
            };
            let result = if record.request_hash == request_hash(action, value) {
                Ok(Outcome::Committed { duplicate: true })
            } else {
                Err("publication_conflict")
            };
            return Ok(PreparedPublication::Immediate(
                PublicationResult::from_result(*id, key.into(), result),
            ));
        }
        let (snapshot, job) = match &request {
            Request::Publish {
                revision,
                input_revision,
                action,
                value,
                ..
            } if !exists => {
                let view = self.view()?;
                self.validate_input_revisions(view, *revision, *input_revision)?;
                Self::validate_public_input(view, action, value)?;
                Self::check_request(control)?;
                self.storage
                    .as_ref()
                    .ok_or("storage_unavailable")?
                    .check_create_ready(&self.host)?;
                let input = Zeroizing::new(
                    serde_json::to_string(&PublicationInput {
                        publish_version: 1,
                        request: PublicationRequest {
                            source: subject,
                            key,
                            action,
                            value,
                        },
                    })
                    .expect("bounded publication input must serialize"),
                );
                (
                    Some((self.revision, self.input_revision)),
                    Some(self.selection_job(input)),
                )
            }
            // A duplicate or lookup never executes a selector. Its authoritative
            // Store read belongs after earlier flights finish in FIFO order.
            _ => (None, None),
        };
        Ok(PreparedPublication::Evaluation {
            pending: PendingPublication {
                subject: subject.into(),
                request,
                identity,
                ticket,
                snapshot,
            },
            job,
        })
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    pub(super) fn finish_prepared_publication(
        &mut self,
        pending: PendingPublication,
        evaluated: Option<EvaluatedSelection>,
        control: Option<&RequestControl<'_>>,
    ) -> PublicationResult {
        let result = self.finish_publication(pending, evaluated, control);
        if result.is_failure() {
            self.metrics.rejected = self.metrics.rejected.saturating_add(1);
        }
        result
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    fn finish_publication(
        &mut self,
        pending: PendingPublication,
        evaluated: Option<EvaluatedSelection>,
        control: Option<&RequestControl<'_>>,
    ) -> PublicationResult {
        let (_, _, id, key) = pending.request.identity();
        let key = key.to_owned();
        let result = self.finish_publication_selection(pending, evaluated, control);
        PublicationResult::from_result(id, key, result)
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    fn read_publication(
        &mut self,
        subject: &str,
        key: &str,
        identity: &EventKey,
    ) -> Result<Option<StoredEvent>, &'static str> {
        let pending = {
            #[cfg(test)]
            let _phase = super::publication_subphase("event_read_begin");
            self.storage
                .as_mut()
                .ok_or("storage_unavailable")?
                .begin_event_read(&self.host, identity)?
        };
        let record = {
            #[cfg(test)]
            let _phase = super::publication_subphase("event_read_finish");
            pending.finish(&self.host)?
        };
        #[cfg(test)]
        let _phase = super::publication_subphase("event_record_open");
        record
            .map(|record| StoredEvent::open(record, self.app.sha256(), subject, key))
            .transpose()
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    fn finish_publication_selection(
        &mut self,
        pending: PendingPublication,
        evaluated: Option<EvaluatedSelection>,
        control: Option<&RequestControl<'_>>,
    ) -> Result<Outcome, &'static str> {
        let PendingPublication {
            subject,
            request,
            identity,
            ticket,
            snapshot,
        } = pending;
        let (_, _, id, key) = request.identity();
        let Some((revision, input_revision)) = snapshot else {
            debug_assert!(evaluated.is_none());
            Self::check_request(control)?;
            self.host
                .validate_call(&self.app.manifest().id, &ticket, Capability::AppHandle)
                .map_err(|error| error.code())?;
            let record = self.read_publication(&subject, key, &identity)?;
            self.host
                .finish_call(&self.app.manifest().id, ticket, Capability::AppHandle)
                .map_err(|error| error.code())?;
            Self::check_request(control)?;
            return match (record, &request) {
                (Some(record), Request::Publish { action, value, .. })
                    if record.request_hash != request_hash(action, value) =>
                {
                    Err("publication_conflict")
                }
                (Some(_), Request::Publish { .. }) => Ok(Outcome::Committed { duplicate: true }),
                (Some(record), Request::Lookup { .. }) => Ok(Outcome::Found {
                    topic: record.topic,
                    payload: record.payload,
                }),
                (None, Request::Lookup { .. }) => Ok(Outcome::Missing),
                // An observed existing immutable record may not be recreated
                // when the final Store owner no longer contains it.
                (None, Request::Publish { .. }) => Err("storage_revision_conflict"),
            };
        };
        let raw = self.finish_selection_evaluation(
            evaluated.expect("a new publication owns its evaluator result"),
            &subject,
            id,
            control,
        )?;
        let output = PublishedEvent::parse(&raw)?;
        Self::check_request(control)?;
        self.host
            .validate_call(&self.app.manifest().id, &ticket, Capability::AppHandle)
            .map_err(|error| error.code())?;
        if self.revision != revision || self.input_revision != input_revision {
            return Err("stale_revision");
        }
        let Request::Publish {
            revision,
            input_revision,
            action,
            value,
            ..
        } = &request
        else {
            unreachable!("only a new publication owns a selector")
        };
        let view = self.view()?;
        self.validate_input_revisions(view, *revision, *input_revision)?;
        Self::validate_public_input(view, action, value)?;
        let record = StoredEvent {
            publication_version: 1,
            package_hash: encode_hex(self.app.sha256()),
            subject,
            key: key.into(),
            request_hash: request_hash(action, value),
            topic: output.topic,
            payload: output.payload,
        };
        let encoded = Zeroizing::new(
            serde_json::to_vec(&record).expect("bounded publication record must serialize"),
        );
        if encoded.len() > MAX_EVENT_RECORD_BYTES {
            return Err("invalid_publication_output");
        }
        let pending = self
            .storage
            .as_mut()
            .ok_or("storage_unavailable")?
            .begin_event_write(&self.host, &identity, &encoded)?;
        let authorized = self
            .host
            .finish_call(&self.app.manifest().id, ticket, Capability::AppHandle)
            .map_err(|error| error.code())
            .and_then(|()| Self::check_request(control));
        if let Err(error) = authorized {
            pending.cancel()?;
            return Err(error);
        }
        pending.commit(&self.host)?;
        Ok(Outcome::Committed { duplicate: false })
    }
}

#[cfg(all(feature = "sqlcipher", unix))]
const MAX_EVENT_PAYLOAD_BYTES: usize = 2_048;
#[cfg(all(feature = "sqlcipher", unix))]
const MAX_EVENT_RECORD_BYTES: usize = 4_096;

#[cfg(all(feature = "sqlcipher", unix))]
fn request_hash(action: &str, value: &str) -> String {
    let mut digest = DigestContext::new(&SHA256);
    digest.update(b"Ekdys publication request\0\x01");
    for field in [action.as_bytes(), value.as_bytes()] {
        digest.update(&(field.len() as u64).to_be_bytes());
        digest.update(field);
    }
    encode_hex(digest.finish().as_ref())
}

#[cfg(all(feature = "sqlcipher", unix))]
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PublicationInput<'a> {
    publish_version: u8,
    request: PublicationRequest<'a>,
}
#[cfg(all(feature = "sqlcipher", unix))]
#[derive(Serialize)]
struct PublicationRequest<'a> {
    source: &'a str,
    key: &'a str,
    action: &'a str,
    value: &'a str,
}

#[cfg(all(feature = "sqlcipher", unix))]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PublishedEvent {
    #[serde(deserialize_with = "super::protocol::one")]
    publish_version: u8,
    topic: String,
    payload: Value,
}

#[cfg(all(feature = "sqlcipher", unix))]
impl PublishedEvent {
    fn parse(raw: &str) -> Result<Self, &'static str> {
        const ERROR: &str = "invalid_publication_output";
        if raw.len() > 16_384 {
            return Err(ERROR);
        }
        let output: Self =
            serde_json::from_value(parse_json(raw).map_err(|_| ERROR)?).map_err(|_| ERROR)?;
        if output.publish_version != 1
            || !identifier(&output.topic)
            || !fits_json_budget(&output.payload, MAX_EVENT_PAYLOAD_BYTES)
        {
            return Err(ERROR);
        }
        Ok(output)
    }
}

#[cfg(all(feature = "sqlcipher", unix))]
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredEvent {
    publication_version: u8,
    package_hash: String,
    subject: String,
    key: String,
    request_hash: String,
    topic: String,
    payload: Value,
}

#[cfg(all(feature = "sqlcipher", unix))]
impl StoredEvent {
    fn open(
        record: ekdys_storage::Record,
        package: &[u8; 32],
        subject: &str,
        key: &str,
    ) -> Result<Self, &'static str> {
        const ERROR: &str = "publication_record_invalid";
        if record.revision != 1 || record.value.len() > MAX_EVENT_RECORD_BYTES {
            return Err(ERROR);
        }
        let raw = std::str::from_utf8(&record.value).map_err(|_| ERROR)?;
        let stored: Self =
            serde_json::from_value(parse_json(raw).map_err(|_| ERROR)?).map_err(|_| ERROR)?;
        if stored.publication_version != 1
            || stored.package_hash != encode_hex(package)
            || stored.subject != subject
            || stored.key != key
            || parse_hex::<32>(&stored.request_hash).is_none()
            || !identifier(&stored.topic)
            || !fits_json_budget(&stored.payload, MAX_EVENT_PAYLOAD_BYTES)
        {
            return Err(ERROR);
        }
        Ok(stored)
    }
}
