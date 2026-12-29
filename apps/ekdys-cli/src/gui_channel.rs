//! GUI frame I/O over platform-owned pipe endpoints.

#[cfg(unix)]
#[path = "gui_channel/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "gui_channel/windows.rs"]
mod platform;

use crate::gui_frames;
use serde_json::Value;
use std::time::{Duration, Instant};

pub(crate) struct Channel(platform::Pipes);

impl Channel {
    pub(crate) fn stdio() -> Result<Self, &'static str> {
        platform::Pipes::stdio().map(Self)
    }

    pub(crate) fn read(
        &self,
        bytes: &mut [u8],
        deadline: Option<Instant>,
    ) -> Result<bool, &'static str> {
        self.0.read(bytes, deadline)
    }

    pub(crate) fn read_exact(
        &self,
        bytes: &mut [u8],
        deadline: Instant,
    ) -> Result<(), &'static str> {
        if !self.read(bytes, Some(deadline))? {
            return Err("gui_frame_truncated");
        }
        Ok(())
    }

    pub(crate) fn receive(
        &self,
        timeout: Duration,
        large_result: bool,
        mut idle_deadline: impl FnMut() -> Option<Instant>,
    ) -> Result<Option<(String, Instant)>, &'static str> {
        gui_frames::receive(
            timeout,
            large_result,
            |prefix| loop {
                let deadline = idle_deadline();
                match self.0.read_prefix(prefix, deadline) {
                    Err("gui_deadline_exceeded") if deadline.is_some() => continue,
                    result => break result,
                }
            },
            |buffer, deadline| self.read(buffer, Some(deadline)),
        )
    }

    pub(crate) fn read_text(
        &self,
        length: usize,
        deadline: Instant,
    ) -> Result<String, &'static str> {
        String::from_utf8(self.read_bytes(length, deadline)?).map_err(|_| "gui_frame_invalid")
    }

    pub(crate) fn read_bytes(
        &self,
        length: usize,
        deadline: Instant,
    ) -> Result<Vec<u8>, &'static str> {
        let mut bytes = vec![0; length];
        self.read_exact(&mut bytes, deadline)?;
        Ok(bytes)
    }

    /// A zero length declines this request and keeps the next frame aligned.
    /// Any other length mismatch is fatal to the transport.
    pub(crate) fn pull(
        &self,
        mut request: Value,
        buffer: &mut [u8],
        deadline: Instant,
    ) -> Result<bool, &'static str> {
        request["bytes"] = buffer.len().into();
        self.send(&request, deadline)?;
        let mut prefix = [0; 4];
        self.read_exact(&mut prefix, deadline)?;
        match u32::from_be_bytes(prefix) as usize {
            0 => Ok(false),
            n if n == buffer.len() => {
                self.read_exact(buffer, deadline)?;
                Ok(true)
            }
            _ => Err("gui_frame_invalid"),
        }
    }

    /// Pull only after the host has admitted the length and prepared storage.
    /// One bounded reply is consumed in full before passing bytes to the
    /// receiver, so early rejection leaves the next frame aligned.
    pub(crate) fn receive_body<T>(
        &self,
        sequence: u64,
        length: usize,
        accept: impl FnOnce(
            &mut dyn FnMut(&mut [u8]) -> Result<(), &'static str>,
        ) -> Result<T, &'static str>,
    ) -> Result<Result<T, &'static str>, &'static str> {
        let mut remaining = length;
        let mut buffer = Vec::new();
        let mut cursor = 0;
        let mut channel_error = None;
        let result = accept(&mut |mut chunk| {
            if chunk.len() > remaining {
                return Err("package_resources_invalid");
            }
            while !chunk.is_empty() {
                if cursor == buffer.len() {
                    let count = remaining.min(ekdys_executor::RESOURCE_TRANSFER_BYTES);
                    let deadline = Instant::now() + crate::packages::ACQUISITION_TIMEOUT;
                    buffer.resize(count, 0);
                    match self.pull(
                        serde_json::json!({"status":"plugin_input", "sequence":sequence}),
                        &mut buffer,
                        deadline,
                    ) {
                        Ok(true) => cursor = 0,
                        Ok(false) => return Err("package_unreadable"),
                        Err(error) => {
                            channel_error = Some(error);
                            return Err(error);
                        }
                    }
                }
                let size = (buffer.len() - cursor).min(chunk.len());
                chunk[..size].copy_from_slice(&buffer[cursor..cursor + size]);
                cursor += size;
                remaining -= size;
                chunk = &mut chunk[size..];
            }
            Ok(())
        });
        if let Some(error) = channel_error {
            return Err(error);
        }
        Ok(result.and_then(|value| {
            (remaining == 0)
                .then_some(value)
                .ok_or("package_resources_invalid")
        }))
    }

    pub(crate) fn input_is_idle(&self) -> bool {
        self.0.input_is_idle()
    }

    pub(crate) fn send(&self, value: &Value, deadline: Instant) -> Result<(), &'static str> {
        let frame = gui_frames::encode(value)?;
        self.0.write(&frame, deadline)
    }
}
