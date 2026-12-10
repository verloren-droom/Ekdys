//! Translate Win32 overlapped pipe outcomes into the shared GUI frame contract.
use ekdys_private::inherited_pipes::InheritedPipes;
use std::{io, time::Instant};

pub(super) struct Pipes(InheritedPipes);

impl Pipes {
    pub(super) fn stdio() -> Result<Self, &'static str> {
        InheritedPipes::stdio().map(Self).map_err(|error| {
            if error.kind() == io::ErrorKind::InvalidInput {
                "gui_private_pipes_required"
            } else {
                "gui_channel_failed"
            }
        })
    }

    pub(super) fn read_prefix(&self, prefix: &mut [u8; 4]) -> Result<usize, &'static str> {
        self.0.read(prefix, None).map_err(io_error)
    }

    pub(super) fn read(
        &self,
        bytes: &mut [u8],
        deadline: Option<Instant>,
    ) -> Result<bool, &'static str> {
        let mut read = 0;
        while read < bytes.len() {
            match self
                .0
                .read(&mut bytes[read..], deadline)
                .map_err(io_error)?
            {
                0 if read == 0 => return Ok(false),
                0 => return Err("gui_frame_truncated"),
                count => read += count,
            }
        }
        Ok(true)
    }

    pub(super) fn write(&self, bytes: &[u8], deadline: Instant) -> Result<(), &'static str> {
        let mut written = 0;
        while written < bytes.len() {
            let count = self
                .0
                .write(&bytes[written..], deadline)
                .map_err(io_error)?;
            if count == 0 {
                return Err("gui_channel_failed");
            }
            written += count;
        }
        Ok(())
    }

    pub(super) fn input_is_idle(&self) -> bool {
        self.0.input_is_idle()
    }
}

fn io_error(error: io::Error) -> &'static str {
    if error.kind() == io::ErrorKind::TimedOut {
        "gui_deadline_exceeded"
    } else {
        "gui_channel_failed"
    }
}
