//! An exact record in the original Store; never a file, URL or caller-supplied
//! plugin identity. Storage and media retain separate original Host tickets.
use super::*;
use ekdys_storage::{Store, valid_identifier};

pub struct RecordSelection<'a> {
    id: &'a str,
    revision: u64,
}
impl<'a> RecordSelection<'a> {
    pub fn new(id: &'a str, revision: u64) -> Result<Self, MediaError> {
        if !valid_identifier(id) || revision == 0 || revision > i64::MAX as u64 {
            return Err(MediaError::new(
                "media_record_selection_invalid",
                "record_select",
            ));
        }
        Ok(Self { id, revision })
    }
}

impl MediaRuntime {
    /// Trusted Rust consumer only. The caller must bind the account/object ACL
    /// into `control.current`; a Store namespace is not a user authorization.
    pub fn preview_record(
        &self,
        store: &mut Store,
        host: &Host,
        selected: &RecordSelection<'_>,
        preview: Preview,
        control: &DecodeControl<'_>,
    ) -> Result<Zeroizing<Vec<u8>>, MediaError> {
        let deadline = control
            .deadline
            .min(Instant::now() + Duration::from_secs(15));
        let plugin = store.context().plugin().to_owned();
        let ticket = host
            .begin_call(&plugin, Capability::MediaDecode)
            .map_err(|e| MediaError::new(e.code(), "authorize"))?;
        let current = || {
            if Instant::now() >= deadline {
                return Err("media_deadline_exceeded");
            }
            (control.current)()?;
            host.validate_call(&plugin, &ticket, Capability::MediaDecode)
                .map_err(|e| e.code())
        };
        current().map_err(|code| MediaError::new(code, "authorize"))?;
        let pending = store
            .begin_read(host, selected.id)
            .map_err(|code| MediaError::new(code, "record_read"))?;
        let mut decoded = None;
        let finished = pending.with_record(host, |record| {
            decoded = Some((|| {
                let record = record
                    .ok_or_else(|| MediaError::new("media_record_missing", "record_select"))?;
                if record.revision != selected.revision {
                    return Err(MediaError::new(
                        "media_record_revision_conflict",
                        "record_select",
                    ));
                }
                current().map_err(|code| MediaError::new(code, "authorize"))?;
                self.preview(
                    host,
                    &plugin,
                    &record.value,
                    preview,
                    &DecodeControl {
                        deadline,
                        current: &current,
                    },
                )
            })());
        });
        if let Err(code) = finished {
            let mut error = MediaError::new(code, "record_finish");
            if let Some(Err(prior)) = decoded {
                error.prior = Some(Box::new(prior));
            }
            return Err(error);
        }
        let bytes = decoded
            .ok_or_else(|| MediaError::new("media_record_result_missing", "record_finish"))??;
        current().map_err(|code| MediaError::new(code, "deliver"))?;
        host.finish_call(&plugin, ticket, Capability::MediaDecode)
            .map_err(|e| MediaError::new(e.code(), "deliver"))?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests;
