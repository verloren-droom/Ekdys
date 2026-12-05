//! Optional, bounded media previews. Only a trusted Rust consumer can supply
//! an authenticated in-memory object and independently selected executable.
use ekdys_core::{Capability, Host};
use std::{
    ffi::OsString,
    fmt,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

static BUSY: AtomicBool = AtomicBool::new(false);
struct Busy;
impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}
use zeroize::Zeroizing;

#[cfg(all(feature = "sqlcipher", unix))]
mod records;
#[cfg(all(feature = "sqlcipher", unix))]
pub use records::RecordSelection;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod sandbox;

pub const MAX_INPUT: usize = 65_536;
pub const MAX_OUTPUT: usize = 32_768;
#[derive(Clone, Copy)]
pub enum Preview {
    RgbaFrame,
    MonoPcm,
}
impl Preview {
    fn argument(self) -> &'static str {
        match self {
            Self::RgbaFrame => "rgba",
            Self::MonoPcm => "pcm",
        }
    }
}
#[derive(Debug)]
pub struct MediaError {
    pub code: &'static str,
    pub stage: &'static str,
    pub errno: Option<i32>,
    pub exit_status: Option<i32>,
    pub diagnostic_sha256: Option<String>,
    /// Allowlisted helper diagnostic only; backend output cannot add new text.
    pub helper_code: Option<&'static str>,
    pub prior: Option<Box<MediaError>>,
}
impl MediaError {
    pub fn new(code: &'static str, stage: &'static str) -> Self {
        Self {
            code,
            stage,
            errno: None,
            exit_status: None,
            diagnostic_sha256: None,
            helper_code: None,
            prior: None,
        }
    }
    #[cfg(target_os = "linux")]
    fn io(code: &'static str, stage: &'static str, error: std::io::Error) -> Self {
        Self {
            errno: error.raw_os_error(),
            ..Self::new(code, stage)
        }
    }
}
impl fmt::Display for MediaError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            output,
            "{} stage={} errno={:?} exit_status={:?} diagnostic_sha256={:?} helper_code={:?}",
            self.code,
            self.stage,
            self.errno,
            self.exit_status,
            self.diagnostic_sha256,
            self.helper_code
        )?;
        if let Some(prior) = &self.prior {
            write!(output, " prior=({prior})")?;
        }
        Ok(())
    }
}
impl std::error::Error for MediaError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.prior.as_ref().map(|e| e.as_ref() as _)
    }
}

/// Independent trusted installation selection. Never construct this from a
/// plugin request, PATH lookup, or a backend's self-reported hash.
pub struct MediaRuntime {
    pub worker: PathBuf,
    pub backend: PathBuf,
    pub backend_sha256: [u8; 32],
}
pub struct DecodeControl<'a> {
    pub deadline: Instant,
    /// Existing caller authority/operation control; invoked during I/O and again
    /// after explicit child cleanup. Errors retain the caller's stable code.
    pub current: &'a dyn Fn() -> Result<(), &'static str>,
}
impl MediaRuntime {
    pub fn preview(
        &self,
        host: &Host,
        plugin: &str,
        input: &[u8],
        preview: Preview,
        control: &DecodeControl<'_>,
    ) -> Result<Zeroizing<Vec<u8>>, MediaError> {
        let deadline = control
            .deadline
            .min(Instant::now() + Duration::from_secs(15));
        let ticket = host
            .begin_call(plugin, Capability::MediaDecode)
            .map_err(|e| MediaError::new(e.code(), "authorize"))?;
        let current = || {
            if Instant::now() >= deadline {
                return Err("media_deadline_exceeded");
            }
            (control.current)()?;
            host.validate_call(plugin, &ticket, Capability::MediaDecode)
                .map_err(|e| e.code())
        };
        current().map_err(|e| MediaError::new(e, "authorize"))?;
        if input.is_empty() || input.len() > MAX_INPUT {
            return Err(MediaError::new("media_input_limit", "validate"));
        }
        BUSY.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| MediaError::new("media_busy", "admit"))?;
        let _busy = Busy;
        #[cfg(target_os = "linux")]
        let result = linux::decode(self, input, preview, deadline, &current);
        #[cfg(not(target_os = "linux"))]
        let result: Result<Zeroizing<Vec<u8>>, MediaError> = {
            let _ = (preview.argument(), &self.worker);
            Err(MediaError::new("media_platform_unqualified", "platform"))
        };
        let bytes = result?;
        current().map_err(|e| MediaError::new(e, "deliver"))?;
        host.finish_call(plugin, ticket, Capability::MediaDecode)
            .map_err(|e| MediaError::new(e.code(), "deliver"))?;
        Ok(bytes)
    }
}

/// Internal helper entry. No media input is read before Linux isolation.
pub fn worker(arguments: Vec<OsString>) -> Result<(), MediaError> {
    #[cfg(target_os = "linux")]
    {
        linux::worker(arguments)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = arguments;
        Err(MediaError::new("media_platform_unqualified", "platform"))
    }
}

#[cfg(test)]
mod tests;
