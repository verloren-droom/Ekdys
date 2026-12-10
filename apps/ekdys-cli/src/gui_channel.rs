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
    ) -> Result<Option<(String, Instant)>, &'static str> {
        gui_frames::receive(
            timeout,
            large_result,
            |prefix| self.0.read_prefix(prefix),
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

    pub(crate) fn input_is_idle(&self) -> bool {
        self.0.input_is_idle()
    }

    pub(crate) fn send(&self, value: &Value, deadline: Instant) -> Result<(), &'static str> {
        let frame = gui_frames::encode(value)?;
        self.0.write(&frame, deadline)
    }
}
