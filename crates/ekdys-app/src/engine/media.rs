//! Plugin selects; the original Engine owns identity, grants, Store and delivery.
use super::{Engine, Input, ParsedRequest, REQUEST_TIMEOUT, RequestControl};
use ekdys_core::{Capability, JsonObject};
use ekdys_media::{DecodeControl, MediaError, MediaRuntime, Preview, RecordSelection};
use ekdys_peer::account::media::{Profile as MediaProfile, Request as MediaSelection};
use serde::Deserialize;
use std::time::Instant;
use zeroize::Zeroizing;

const INVALID: &str = "media_plugin_selection_invalid";
const CAPS: [Capability; 3] = [
    Capability::AppHandle,
    Capability::StorageRead,
    Capability::MediaDecode,
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireSelection {
    #[serde(rename = "mediaVersion", deserialize_with = "super::protocol::one")]
    _media_version: u8,
    record: String,
    revision: String,
    profile: Profile,
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Profile {
    Rgba,
    Pcm,
}
struct Selection(MediaSelection);

impl Selection {
    fn parse(raw: &str) -> Result<Self, MediaError> {
        let invalid = || MediaError::new(INVALID, "plugin_select");
        if raw.len() > 512 {
            return Err(invalid());
        }
        let JsonObject(value): JsonObject<WireSelection> =
            serde_json::from_str(raw).map_err(|_| invalid())?;
        let revision = super::protocol::record_revision(&value.revision).ok_or_else(invalid)?;
        let profile = match value.profile {
            Profile::Rgba => MediaProfile::Rgba,
            Profile::Pcm => MediaProfile::Pcm,
        };
        MediaSelection::new(&value.record, revision, profile)
            .map(Self)
            .map_err(|_| invalid())
    }
}

impl Engine {
    /// Trusted assembly supplies the exact runtime and a bound identity/object
    /// gate. This is not an automatic public data or P2P transport route.
    pub fn preview_media(
        &mut self,
        subject: &str,
        raw: &str,
        runtime: &MediaRuntime,
        control: &RequestControl<'_>,
    ) -> Result<Zeroizing<Vec<u8>>, MediaError> {
        self.preview_media_with(subject, raw, runtime, control, |_, bytes, check| {
            check().map_err(|code| MediaError::new(code, "plugin_deliver"))?;
            Ok(bytes)
        })
    }

    /// A remote ordinary account may preview only its exact attached namespace.
    /// The callback borrows the retained tickets/record gate through delivery;
    /// no authorization snapshot or independently owned Store escapes.
    pub fn deliver_own_media<T>(
        &mut self,
        user: &str,
        raw: &str,
        runtime: &MediaRuntime,
        control: &RequestControl<'_>,
        deliver: impl FnOnce(&MediaSelection, Zeroizing<Vec<u8>>, &mut dyn FnMut() -> Result<(), &'static str>) -> Result<T, MediaError>,
    ) -> Result<T, MediaError> {
        control.check_bound_commit().map_err(|code| MediaError::new(code, "plugin_authorize"))?;
        let store = self.storage.as_ref().ok_or_else(|| MediaError::new("storage_unavailable", "plugin_authorize"))?;
        if store.context().namespace() != user {
            return Err(MediaError::new("account_media_namespace_denied", "plugin_authorize"));
        }
        let subject = crate::subjects::account_subject(user)
            .map_err(|code| MediaError::new(code, "plugin_authorize"))?;
        self.preview_media_with(&subject, raw, runtime, control, deliver)
    }

    fn preview_media_with<T>(
        &mut self,
        subject: &str,
        raw: &str,
        runtime: &MediaRuntime,
        control: &RequestControl<'_>,
        deliver: impl FnOnce(&MediaSelection, Zeroizing<Vec<u8>>, &mut dyn FnMut() -> Result<(), &'static str>) -> Result<T, MediaError>,
    ) -> Result<T, MediaError> {
        let bounded = control.until(Instant::now() + REQUEST_TIMEOUT);
        let result = self.preview_media_inner(subject, raw, runtime, &bounded, deliver);
        if result.is_err() {
            self.metrics.rejected = self.metrics.rejected.saturating_add(1);
        }
        result
    }

    fn preview_media_inner<T>(
        &mut self,
        subject: &str,
        raw: &str,
        runtime: &MediaRuntime,
        control: &RequestControl<'_>,
        deliver: impl FnOnce(&MediaSelection, Zeroizing<Vec<u8>>, &mut dyn FnMut() -> Result<(), &'static str>) -> Result<T, MediaError>,
    ) -> Result<T, MediaError> {
        let authorize = |code| MediaError::new(code, "plugin_authorize");
        control.check_bound_commit().map_err(authorize)?;
        let subject_index = self.subject_index(subject).map_err(authorize)?;
        let parsed = ParsedRequest::parse(raw).into_value().map_err(authorize)?;
        let input: Input =
            serde_json::from_value(parsed).map_err(|_| authorize("invalid_input"))?;
        if input.kind != "data" {
            return Err(authorize("invalid_input"));
        }
        if input.id <= self.highest_request[subject_index] {
            return Err(authorize("request_repeated"));
        }
        self.highest_request[subject_index] = input.id;
        let view = self.view().map_err(authorize)?;
        self.validate_input_revisions(view, input.revision, input.input_revision)
            .map_err(authorize)?;
        Self::validate_public_input(view, &input.action, &input.value).map_err(authorize)?;
        let plugin = self.app.manifest().name.clone();
        let retained = [
            self.host
                .begin_call(&plugin, CAPS[0])
                .map_err(|e| authorize(e.code()))?,
            self.host
                .begin_call(&plugin, CAPS[1])
                .map_err(|e| authorize(e.code()))?,
            self.host
                .begin_call(&plugin, CAPS[2])
                .map_err(|e| authorize(e.code()))?,
        ];
        self.storage
            .as_ref()
            .ok_or_else(|| authorize("storage_unavailable"))?
            .check_available(&self.host)
            .map_err(authorize)?;
        let request =
            self.serialize_storage_request(subject, input.id, &input.action, &input.value);
        let selected = self
            .evaluate_application(&request, false, Some((subject, input.id)), Some(control))
            .map_err(|e| MediaError::new(e.code(), "plugin_select"))
            .and_then(|raw| Selection::parse(&raw));
        drop(request);
        let current = || {
            control.check_bound_commit()?;
            for (ticket, capability) in retained.iter().zip(CAPS) {
                self.host
                    .validate_call(&plugin, ticket, capability)
                    .map_err(|e| e.code())?;
            }
            control.check_bound_commit()
        };
        let result = selected.and_then(|selected| {
            current().map_err(authorize)?;
            let store = self.storage.as_mut().expect("retained Store");
            let output = runtime.preview_record(
                store,
                &self.host,
                &RecordSelection::new(selected.0.record(), selected.0.revision())?,
                match selected.0.profile() {
                    MediaProfile::Rgba => Preview::RgbaFrame,
                    MediaProfile::Pcm => Preview::MonoPcm,
                },
                &DecodeControl {
                    deadline: control.deadline(),
                    current: &current,
                },
            )?;
            let mut check = || {
                current()?;
                store.validate_record_read(&self.host, &retained[1], selected.0.record(), Some(selected.0.revision()))?;
                current()
            };
            check().map_err(authorize)?;
            let delivered = deliver(&selected.0, output, &mut check);
            if let Err(code) = check() {
                let mut error = MediaError::new(code, "plugin_deliver");
                error.prior = delivered.err().map(Box::new);
                return Err(error);
            }
            delivered
        });
        let finished = current().and_then(|()| {
            for (ticket, capability) in retained.into_iter().zip(CAPS) {
                self.host
                    .finish_call(&plugin, ticket, capability)
                    .map_err(|e| e.code())?;
            }
            control.check_bound_commit()
        });
        if let Err(code) = finished {
            let mut error = MediaError::new(code, "plugin_deliver");
            if let Err(prior) = result {
                error.prior = Some(Box::new(prior));
            }
            return Err(error);
        }
        result
    }
}
