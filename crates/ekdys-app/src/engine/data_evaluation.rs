//! Bounded data selection can leave the actor; authority and Store never do.
//!
//! A prepared request spends its ID once and retains the original Host ticket.
//! The caller owns scheduling, cancellation, connection identity and thread cleanup.

#[cfg(feature = "sqlcipher")]
use super::data::PendingTransform;
#[cfg(feature = "sqlcipher")]
#[path = "data/administration.rs"]
mod administration;
use super::{
    DataResult, Engine, EvaluatedSelection, Input, ParsedRequest, RequestControl, SelectionJob,
    data::StorageAction,
};
#[cfg(feature = "sqlcipher")]
pub use administration::AccountList;
use ekdys_core::{CallTicket, Capability};
use zeroize::Zeroizing;

const MANAGEMENT_SOURCE: &str = "administrator";
use super::administration::MANAGEMENT_VALUE_BYTES;

/// An admitted data request is either complete or has one pure evaluator job.
pub enum PreparedData {
    Immediate(DataResult),
    Evaluation {
        pending: PendingData,
        job: SelectionJob,
    },
}

/// Data preparation consumes its parse; other kinds return the same parse owner.
pub enum PreparedDataDispatch {
    Data(PreparedData),
    Other(ParsedRequest),
}

impl PreparedData {
    pub fn into_evaluation(self) -> Result<(PendingData, SelectionJob), DataResult> {
        match self {
            Self::Immediate(result) => Err(result),
            Self::Evaluation { pending, job } => Ok((pending, job)),
        }
    }
}

/// Actor-owned authority and exact state snapshot. Never sent to an evaluator.
pub struct PendingData {
    subject: String,
    id: u64,
    revision: u64,
    input_revision: u64,
    requested_revision: u64,
    requested_input_revision: u64,
    action: String,
    value: Zeroizing<String>,
    ticket: CallTicket,
    #[cfg(feature = "sqlcipher")]
    transform: Option<Box<PendingTransform>>,
}

impl PendingData {
    #[cfg(feature = "sqlcipher")]
    pub(super) fn evaluation_input(&self, engine: &Engine) -> Zeroizing<String> {
        engine.serialize_storage_request(&self.subject, self.id, &self.action, &self.value)
    }

    pub fn request_id(&self) -> u64 {
        self.id
    }
}

impl Engine {
    /// Recognize strict public data requests without consuming another kind's ID.
    /// The actor supplies and later rechecks the authenticated connection owner.
    pub fn prepare_data_connection(
        &mut self,
        subject: &str,
        raw: &str,
        control: &RequestControl<'_>,
    ) -> Result<Option<PreparedData>, &'static str> {
        let result = (|| {
            Self::check_request(Some(control))?;
            let subject_index = self.subject_index(subject)?;
            self.prepare_data_parsed_inner(
                subject,
                subject_index,
                ParsedRequest::parse(raw),
                control,
            )
        })();
        self.record_data_preparation(&result);
        result.map(|prepared| match prepared {
            PreparedDataDispatch::Data(data) => Some(data),
            PreparedDataDispatch::Other(_) => None,
        })
    }

    /// Reuse one bounded strict parse across actor deferral and final routing.
    pub fn prepare_data_parsed(
        &mut self,
        subject: &str,
        parsed: ParsedRequest,
        control: &RequestControl<'_>,
    ) -> Result<PreparedDataDispatch, &'static str> {
        let result = (|| {
            Self::check_request(Some(control))?;
            let subject_index = self.subject_index(subject)?;
            self.prepare_data_parsed_inner(subject, subject_index, parsed, control)
        })();
        self.record_data_preparation(&result);
        result
    }

    fn record_data_preparation(&mut self, result: &Result<PreparedDataDispatch, &'static str>) {
        if result.is_err()
            || matches!(result, Ok(PreparedDataDispatch::Data(PreparedData::Immediate(result))) if result.is_failure())
        {
            self.metrics.rejected = self.metrics.rejected.saturating_add(1);
        }
    }

    fn prepare_data_parsed_inner(
        &mut self,
        subject: &str,
        subject_index: usize,
        parsed: ParsedRequest,
        control: &RequestControl<'_>,
    ) -> Result<PreparedDataDispatch, &'static str> {
        parsed.validate()?;
        if !parsed.is_data() {
            return Ok(PreparedDataDispatch::Other(parsed));
        }
        let parsed = parsed.into_value()?;
        let input: Input = serde_json::from_value(parsed).map_err(|_| "invalid_input")?;
        if input.version != 1 || input.kind != "data" {
            return Err("invalid_input");
        }
        if input.id <= self.highest_request[subject_index] {
            return Ok(PreparedDataDispatch::Data(PreparedData::Immediate(
                DataResult::failure(input.id, "request_repeated"),
            )));
        }
        // Admission spends the ID even if validation, execution or finish fails.
        let id = input.id;
        self.highest_request[subject_index] = id;
        let prepared = match self.prepare_data_selection(subject, input, Some(control)) {
            Ok((pending, job)) => PreparedData::Evaluation { pending, job },
            Err(code) => PreparedData::Immediate(DataResult::failure(id, code)),
        };
        Ok(PreparedDataDispatch::Data(prepared))
    }

    pub(super) fn prepare_data_selection(
        &mut self,
        subject: &str,
        input: Input,
        control: Option<&RequestControl<'_>>,
    ) -> Result<(PendingData, SelectionJob), &'static str> {
        Self::check_request(control)?;
        let view = self.view()?;
        self.validate_input_revisions(view, input.revision, input.input_revision)?;
        Self::validate_data_input(view, subject, &input.action, &input.value)?;
        self.check_data_backend(subject)?;
        let ticket = self
            .host
            .begin_call(&self.app.manifest().name, Capability::AppHandle)
            .map_err(|error| error.code())?;
        let job = self.selection_job(self.serialize_storage_request(
            subject,
            input.id,
            &input.action,
            &input.value,
        ));
        let pending = PendingData {
            subject: subject.to_owned(),
            id: input.id,
            revision: self.revision,
            input_revision: self.input_revision,
            requested_revision: input.revision,
            requested_input_revision: input.input_revision,
            action: input.action,
            value: Zeroizing::new(input.value),
            ticket,
            #[cfg(feature = "sqlcipher")]
            transform: None,
        };
        Ok((pending, job))
    }

    fn check_data_backend(&self, subject: &str) -> Result<(), &'static str> {
        if subject != MANAGEMENT_SOURCE
            && self.app.manifest().permissions.iter().any(|p| {
                matches!(
                    p.capability,
                    Capability::RecordRead | Capability::RecordWrite
                )
            })
        {
            return Ok(());
        }
        #[cfg(feature = "sqlcipher")]
        return self
            .storage
            .as_ref()
            .ok_or("storage_unavailable")?
            .check_available(&self.host);
        #[cfg(not(feature = "sqlcipher"))]
        Err("storage_unsupported")
    }

    pub(super) fn validate_data_input(
        view: &serde_json::Value,
        subject: &str,
        action: &str,
        value: &str,
    ) -> Result<(), &'static str> {
        if subject == MANAGEMENT_SOURCE {
            if action != "admin" || value.len() > MANAGEMENT_VALUE_BYTES {
                return Err("management_plugin_command_invalid");
            }
            return Ok(());
        }
        let input = &view["input"];
        if input["attachmentPages"] == true
            && input["id"].as_str() == Some(action)
            && super::protocol::text(value, ekdys_core::MAX_ATTACHMENT_INPUT_BYTES, false)
        {
            return Ok(());
        }
        Self::validate_public_input(view, action, value)
    }

    /// Finish only on the actor, after its ordering and connection barriers.
    pub fn finish_prepared_data(
        &mut self,
        pending: PendingData,
        evaluated: EvaluatedSelection,
        control: Option<&RequestControl<'_>>,
    ) -> DataResult {
        let id = pending.id;
        match self.complete_data_selection(pending, evaluated, control) {
            Ok(result) => result,
            Err(code) => {
                self.metrics.rejected = self.metrics.rejected.saturating_add(1);
                DataResult::failure(id, code)
            }
        }
    }

    pub(super) fn complete_data_selection(
        &mut self,
        pending: PendingData,
        evaluated: EvaluatedSelection,
        control: Option<&RequestControl<'_>>,
    ) -> Result<DataResult, &'static str> {
        let step = self.advance_data_selection(pending, evaluated, control)?;
        self.complete_data_steps(step, control)
    }

    fn complete_data_steps(
        &mut self,
        mut step: PreparedData,
        control: Option<&RequestControl<'_>>,
    ) -> Result<DataResult, &'static str> {
        while let PreparedData::Evaluation { pending, job } = step {
            let stopped = || Self::check_request(control).is_err();
            step = self.advance_data_selection(pending, job.execute(&stopped), control)?;
        }
        let PreparedData::Immediate(result) = step else {
            unreachable!("completed data selection")
        };
        Ok(result)
    }

    #[cfg(feature = "sqlcipher")]
    pub(super) fn advance_prepared_data(
        &mut self,
        pending: PendingData,
        evaluated: EvaluatedSelection,
        control: Option<&RequestControl<'_>>,
    ) -> PreparedData {
        let id = pending.id;
        match self.advance_data_selection(pending, evaluated, control) {
            Ok(step) => step,
            Err(code) => {
                self.metrics.rejected = self.metrics.rejected.saturating_add(1);
                PreparedData::Immediate(DataResult::failure(id, code))
            }
        }
    }

    fn advance_data_selection(
        &mut self,
        pending: PendingData,
        evaluated: EvaluatedSelection,
        control: Option<&RequestControl<'_>>,
    ) -> Result<PreparedData, &'static str> {
        let raw = self.validate_data_evaluation(&pending, evaluated, control)?;
        self.select_data_action(pending, &raw, control)
    }

    fn validate_data_evaluation(
        &mut self,
        pending: &PendingData,
        evaluated: EvaluatedSelection,
        control: Option<&RequestControl<'_>>,
    ) -> Result<Zeroizing<String>, &'static str> {
        let raw =
            self.finish_selection_evaluation(evaluated, &pending.subject, pending.id, control)?;
        Self::check_request(control)?;
        self.host
            .validate_call(
                &self.app.manifest().name,
                &pending.ticket,
                Capability::AppHandle,
            )
            .map_err(|error| error.code())?;
        // An unchanged input declaration is insufficient: selection read state.
        if self.revision != pending.revision || self.input_revision != pending.input_revision {
            return Err("stale_revision");
        }
        let view = self.view()?;
        self.validate_input_revisions(
            view,
            pending.requested_revision,
            pending.requested_input_revision,
        )?;
        Self::validate_data_input(view, &pending.subject, &pending.action, &pending.value)?;
        Ok(raw)
    }

    fn select_data_action(
        &mut self,
        pending: PendingData,
        raw: &str,
        control: Option<&RequestControl<'_>>,
    ) -> Result<PreparedData, &'static str> {
        #[cfg(feature = "sqlcipher")]
        let mut pending = pending;
        #[cfg(feature = "sqlcipher")]
        if let Some(mut transform) = pending.transform.take() {
            if let Some(job) = self.prepare_projection(&mut transform, raw, &pending, control)? {
                pending.transform = Some(transform);
                return Ok(PreparedData::Evaluation { pending, job });
            }
            return self
                .finish_transform(pending.id, &pending.ticket, *transform, raw, control, false)
                .map(PreparedData::Immediate);
        }
        match StorageAction::parse(raw)? {
            #[cfg(feature = "sqlcipher")]
            StorageAction::Transform {
                record,
                guards,
                file_transfer_policy,
            } => {
                if let Some(control) = control {
                    control.check_commit()?;
                }
                let (transform, job) = self.prepare_transform(
                    &pending.subject,
                    pending.id,
                    &pending.action,
                    &pending.value,
                    (record, guards, file_transfer_policy),
                )?;
                pending.transform = Some(Box::new(transform));
                Ok(PreparedData::Evaluation { pending, job })
            }
            _ if pending.subject == MANAGEMENT_SOURCE => Err("management_plugin_command_invalid"),
            action => self
                .finish_selected_data(
                    &pending.subject,
                    pending.id,
                    pending.ticket,
                    action,
                    control,
                )
                .map(PreparedData::Immediate),
        }
    }
}
