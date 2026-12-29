//! Read only the resource already declared by this exact widget revision.
use super::{
    CallError, Channel, Instant, MAX_EXACT_BYTES, REQUEST_TIMEOUT, Runtime, present_object,
};
use crate::host::{
    media::{MediaInfo, MediaKind, inspect, inspect_with_header_limit},
    widget::{ATTACHMENT_PART_BYTES, TRANSFER_PAGE_BYTES},
};
use ekdys_core::ResourceReader;
use ekdys_package::Resource;
use serde::Deserialize;
use serde_json::{Value, json};
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MediaRead {
    pub(super) widget_id: u64,
    revision: u64,
    #[serde(default, deserialize_with = "present_object")]
    range: Option<MediaRange>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MediaRange {
    offset: usize,
    length: usize,
}

impl Runtime<'_> {
    fn media_source(&self, request: &MediaRead) -> Result<(&str, Resource<'_>), CallError> {
        let widget = self.widget.as_ref().ok_or("gui_widget_unavailable")?;
        if request.revision != widget.revision() {
            return Err("gui_widget_stale".into());
        }
        let name = widget
            .snapshot(&self.host)?
            .view()
            .media_resource()
            .ok_or("gui_widget_stale")?;
        let resource = self
            .package
            .resource(name)
            .ok_or("package_resources_missing")?;
        if let Some(range) = &request.range {
            if !self
                .media
                .is_some_and(|(revision, _)| revision == request.revision)
            {
                return Err("media_not_ready".into());
            }
            if !(1..=TRANSFER_PAGE_BYTES).contains(&range.length)
                || range.length > resource.bytes().saturating_sub(range.offset)
            {
                return Err("package_resource_range".into());
            }
        }
        Ok((name, resource))
    }

    pub(super) fn read_media(&mut self, request: MediaRead) -> Result<Value, CallError> {
        let (name, resource) = self.media_source(&request)?;
        let revision = request.revision;
        if let Some(range) = request.range {
            let mut bytes = Zeroizing::new(vec![0; range.length]);
            resource.read_exact_at(range.offset, &mut bytes)?;
            return Ok(json!({
                "status":"media_data", "widgetId":self.id, "revision":revision,
                "value":data_encoding::BASE64.encode(&bytes)
            }));
        }
        let info = if let Some((_, info)) = self.media.filter(|(id, _)| *id == revision) {
            info
        } else {
            let kind = MediaKind::from_name(name).ok_or("media_unsupported")?;
            let deadline = Instant::now() + REQUEST_TIMEOUT / 2;
            let info = inspect(kind, resource.bytes(), |offset, buffer| {
                if Instant::now() >= deadline {
                    return Err("media_inspection_timeout");
                }
                resource.read_exact_at(offset, buffer)
            })?;
            self.media = Some((revision, info));
            info
        };
        let mut reply = info_response(info);
        reply["widgetId"] = self.id.into();
        reply["revision"] = revision.into();
        Ok(reply)
    }
}

fn info_response(info: MediaInfo) -> Value {
    let mut reply = json!({"status":"media_info", "audio":info.audio});
    if let Some((width, height)) = info.video {
        reply["width"] = width.into();
        reply["height"] = height.into();
    }
    reply
}

/// Only the regular GUI can lend bytes from an already authorized local
/// attachment. No filename, path or plugin-selected input crosses this pipe.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MediaInspect {
    format: MediaKind,
    bytes: usize,
    #[serde(default)]
    upload: bool,
}

impl MediaInspect {
    pub(super) fn run(
        self,
        channel: &Channel,
        sequence: u64,
        deadline: Instant,
    ) -> Result<Result<Value, CallError>, &'static str> {
        if !(1..=MAX_EXACT_BYTES).contains(&self.bytes) {
            return Ok(Err("media_unsupported".into()));
        }
        let mut channel_error = None;
        let info = inspect_with_header_limit(
            self.format,
            self.bytes,
            self.upload.then_some(ATTACHMENT_PART_BYTES),
            |offset, buffer| {
                if Instant::now() >= deadline - REQUEST_TIMEOUT / 2 {
                    return Err("media_inspection_timeout");
                }
                let request = json!({"status":"media_input", "sequence":sequence, "offset":offset});
                match channel.pull(request, buffer, deadline) {
                    Ok(true) => Ok(()),
                    Ok(false) => Err("media_input_unavailable"),
                    Err(error) => {
                        channel_error = Some(error);
                        Err(error)
                    }
                }
            },
        );
        if let Some(error) = channel_error {
            return Err(error);
        }
        Ok(info.map(info_response).map_err(CallError::from))
    }
}
