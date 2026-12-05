//! One explicit read between the selected account, consumer and provider.

use super::{
    DataOutcome, DataResult, Engine, ExecutionReport, RequestControl,
    data::{MAX_DATA_BYTES, StorageAction},
};
use ekdys_core::{ApiScope, CallTicket, Capability, PLUGIN_API_REQUEST_PREFIX, parse_json};
use ekdys_package::Package;
use ekdys_peer::account::plugins::MAX_CALL_BYTES;
use serde_json::{Value, json};
use std::sync::Arc;
use zeroize::Zeroizing;

const PLUGIN_API_ACTION: &str = "plugin-api";
const INVALID_INPUT: &str = "invalid_plugin_api_input";
const INVALID_OUTPUT: &str = "invalid_plugin_api_output";
const UNAVAILABLE: &str = "plugin_api_unavailable";

struct ApiCall<'a> {
    consumer: &'a str,
    provider: &'a str,
    invoke: CallTicket,
    handle: CallTicket,
    read: CallTicket,
}

impl ApiCall<'_> {
    fn check(&self, engine: &Engine, control: &RequestControl<'_>) -> Result<(), &'static str> {
        control.check_bound_commit()?;
        engine
            .host
            .validate_call(self.consumer, &self.invoke, Capability::AppInvoke)
            .map_err(|error| error.code())?;
        engine
            .host
            .validate_call(self.provider, &self.handle, Capability::AppHandle)
            .map_err(|error| error.code())?;
        engine
            .host
            .validate_call(self.provider, &self.read, Capability::StorageRead)
            .map_err(|error| error.code())
    }
}

impl Engine {
    pub(super) fn dispatch_plugin_api(
        &mut self,
        subject: &str,
        id: u64,
        raw: &str,
        control: &RequestControl<'_>,
    ) -> DataResult {
        self.read_plugin_api(subject, id, raw, control)
            .unwrap_or_else(|code| DataResult::failure(id, code))
    }

    fn read_plugin_api(
        &mut self,
        subject: &str,
        id: u64,
        raw: &str,
        control: &RequestControl<'_>,
    ) -> Result<DataResult, &'static str> {
        if raw.len() > MAX_CALL_BYTES - PLUGIN_API_REQUEST_PREFIX.len() {
            return Err(INVALID_INPUT);
        }
        let selection = parse_json(raw).map_err(|_| INVALID_INPUT)?;
        let (Some(consumer_id), Some(scope_text), Some(input)) = (
            selection["consumer"].as_str(),
            selection["scope"].as_str(),
            selection.get("input"),
        ) else {
            return Err(INVALID_INPUT);
        };
        if selection.as_object().is_none_or(|fields| fields.len() != 3) {
            return Err(INVALID_INPUT);
        }
        let scope = ApiScope::parse(scope_text).ok_or(INVALID_INPUT)?;
        let consumer = self
            .extension
            .as_ref()
            .filter(|package| package.manifest().id == consumer_id)
            .cloned()
            .ok_or(UNAVAILABLE)?;
        let provider = Arc::clone(&self.app);
        let contract = provider.manifest().api_export(scope).ok_or(UNAVAILABLE)?;
        let permission = consumer
            .manifest()
            .permissions
            .iter()
            .find(|p| p.capability == Capability::AppInvoke)
            .filter(|permission| permission.scope == scope_text)
            .ok_or(UNAVAILABLE)?;
        if !contract.validate_input(input) {
            return Err(INVALID_INPUT);
        }
        let permit = |plugin, cap| {
            self.host
                .begin_call(plugin, cap)
                .map_err(|error| error.code())
        };
        let call = ApiCall {
            consumer: consumer_id,
            provider: scope.provider,
            invoke: permit(consumer_id, permission.capability)?,
            handle: permit(scope.provider, Capability::AppHandle)?,
            read: permit(scope.provider, Capability::StorageRead)?,
        };
        self.storage
            .as_ref()
            .ok_or("storage_unavailable")?
            .check_available(&self.host)?;
        call.check(self, control)?;
        let initial =
            Zeroizing::new(json!({"pluginApiVersion":1,"selection":selection}).to_string());
        let proposal = self.evaluate_consumer(&consumer, &initial, control)?;
        if proposal.as_object().is_none_or(|fields| fields.len() != 1)
            || proposal["apiRequest"] != true
        {
            return Err(INVALID_OUTPUT);
        }
        call.check(self, control)?;

        let value = Zeroizing::new(
            json!({"api":scope.api,"operation":scope.operation,"input":input}).to_string(),
        );
        let action =
            self.select_storage_action(subject, id, PLUGIN_API_ACTION, &value, Some(control))?;
        let StorageAction::Transform { record, guards, file_transfer_policy } = action else {
            return Err(INVALID_OUTPUT);
        };
        call.check(self, control)?;
        let (pending, job) =
            self.prepare_transform(subject, id, PLUGIN_API_ACTION, &value, (record, guards, file_transfer_policy))?;
        let evaluated = job.execute(&|| Self::check_request(Some(control)).is_err());
        let projection = self.finish_selection_evaluation(evaluated, subject, id, Some(control))?;
        call.check(self, control)?;
        let result =
            self.finish_transform(id, &call.handle, pending, &projection, Some(control), true)?;
        let DataOutcome::Read {
            value: Some(value), ..
        } = result.into_outcome()
        else {
            return Err(INVALID_OUTPUT);
        };
        let result = parse_json(&value).map_err(|_| INVALID_OUTPUT)?;
        if !contract.validate_output(&result) {
            return Err(INVALID_OUTPUT);
        }
        call.check(self, control)?;
        let answer = Zeroizing::new(
            json!({"pluginApiVersion":1,"selection":selection,"result":result}).to_string(),
        );
        let output = self.evaluate_consumer(&consumer, &answer, control)?;
        let value = output
            .get("value")
            .filter(|value| contract.validate_output(value))
            .filter(|_| output.as_object().is_some_and(|fields| fields.len() == 1))
            .ok_or(INVALID_OUTPUT)?;
        let output = Zeroizing::new(value.to_string());
        if output.len() > MAX_DATA_BYTES {
            return Err(INVALID_OUTPUT);
        }
        call.check(self, control)?;
        Ok(DataResult::new(
            id,
            DataOutcome::Read {
                operation: "api",
                revision: None,
                value: Some(output),
            },
        ))
    }

    fn evaluate_consumer(
        &mut self,
        consumer: &Package,
        input: &str,
        control: &RequestControl<'_>,
    ) -> Result<Value, &'static str> {
        Self::check_request(Some(control))?;
        let stopped = || Self::check_request(Some(control)).is_err();
        let mut report = ExecutionReport::default();
        let evaluated =
            (self.evaluate)(consumer.program(), input, &stopped, &mut report).map(Zeroizing::new);
        self.executions
            .extension(evaluated.as_ref().err().copied(), report);
        self.observe_execution_failure(evaluated.as_ref().err().copied());
        let raw = evaluated.map_err(super::ServerError::code)?;
        if raw.len() > MAX_DATA_BYTES {
            return Err(INVALID_OUTPUT);
        }
        parse_json(&raw).map_err(|_| INVALID_OUTPUT)
    }
}
