//! Assemble one bounded response without growing or copying its body repeatedly.

use crate::{DeadlineReport, ExecutionReport, ExecutorError, protocol, report::microseconds};
use std::{
    io::{ErrorKind, Read},
    time::Instant,
};
use zeroize::{Zeroize, Zeroizing};

const READ_BYTES: usize = 4096;

pub(super) struct ResponseFrame {
    // Small responses stay here through validation. Larger ones migrate once.
    first: Zeroizing<[u8; READ_BYTES]>,
    frame: Zeroizing<Vec<u8>>,
    received: usize,
    length: Option<usize>,
}

impl ResponseFrame {
    pub(super) fn new() -> Self {
        Self {
            first: Zeroizing::new([0; READ_BYTES]),
            frame: Zeroizing::new(Vec::new()),
            received: 0,
            length: None,
        }
    }

    /// None means interrupted/not ready; Some(0) is the independently required EOF.
    pub(super) fn read(
        &mut self,
        reader: &mut impl Read,
        started: Instant,
        report: &mut DeadlineReport,
        execution: &mut ExecutionReport,
    ) -> Result<Option<usize>, ExecutorError> {
        let mut trailing = Zeroizing::new([0; 1]);
        let target = match self.length {
            None => &mut self.first[self.received..],
            Some(length) if self.received < length => {
                // Preserve the existing bounded read/check cadence even when a
                // peer has already made an entire large body available.
                let end = self.received.saturating_add(READ_BYTES).min(length);
                if self.frame.is_empty() {
                    &mut self.first[self.received..end]
                } else {
                    &mut self.frame[self.received..end]
                }
            }
            Some(_) => &mut trailing[..],
        };
        let count = match reader.read(target) {
            Ok(count) => count,
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) =>
            {
                return Ok(None);
            }
            Err(error) if error.kind() == ErrorKind::ConnectionReset => {
                return Err(ExecutorError::WorkerExited);
            }
            Err(_) => return Err(ExecutorError::Transport),
        };
        if count == 0 {
            return Ok(Some(0));
        }
        // A rejected header still records its arrival time.
        execution
            .response_first_byte_us
            .get_or_insert_with(|| microseconds(started.elapsed()));
        if self.complete() {
            return Err(ExecutorError::Protocol);
        }
        self.received += count;
        if self.length.is_none() && self.received >= 4 {
            let header = self.first[..4]
                .try_into()
                .map_err(|_| ExecutorError::Protocol)?;
            let length = protocol::frame_length(header, protocol::MAX_FRAME_BYTES)? + 4;
            if self.received > length {
                return Err(ExecutorError::Protocol);
            }
            if length > self.first.len() {
                self.frame = Zeroizing::new(vec![0; length]);
                self.frame[..self.received].copy_from_slice(&self.first[..self.received]);
                self.first.zeroize();
            }
            self.length = Some(length);
        }
        report.response_received = self.received;
        report.response_frame_bytes = self.length;
        Ok(Some(count))
    }

    pub(super) fn complete(&self) -> bool {
        self.length == Some(self.received)
    }

    // A resource or interaction request is not the worker's terminal reply.
    pub(super) fn reset(&mut self, report: &mut DeadlineReport, execution: &mut ExecutionReport) {
        *self = Self::new();
        report.response_received = 0;
        report.response_frame_bytes = None;
        execution.response_first_byte_us = None;
    }

    pub(super) fn bytes(&self) -> &[u8] {
        // Unread initialized capacity never counts as a received response.
        if self.frame.is_empty() {
            &self.first[..self.received]
        } else {
            &self.frame[..self.received]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragmented_frames_use_inline_storage_up_to_its_capacity() {
        for length in [5, READ_BYTES, READ_BYTES + 1] {
            let mut wire = vec![0x7b; length];
            wire[..4].copy_from_slice(&((length - 4) as u32).to_be_bytes());
            let mut response = ResponseFrame::new();
            let mut report = DeadlineReport::before_prepare();
            let mut execution = ExecutionReport::default();
            let started = Instant::now();
            let mut read = |response: &mut ResponseFrame, mut bytes: &[u8]| {
                response.read(&mut bytes, started, &mut report, &mut execution)
            };
            for fragment in wire.chunks(3) {
                let count = fragment.len();
                assert_eq!(read(&mut response, fragment).unwrap(), Some(count));
            }
            assert_eq!(response.frame.capacity() == 0, length <= READ_BYTES);
            assert_eq!(read(&mut response, &[]).unwrap(), Some(0));
            assert_eq!(response.bytes(), wire);
            assert_eq!(read(&mut response, b"x"), Err(ExecutorError::Protocol));
            assert_eq!(report.response_frame_bytes, Some(length));
            assert!(execution.response_first_byte_us.is_some());
            response.reset(&mut report, &mut execution);
            assert!(response.bytes().is_empty());
            assert_eq!(report.response_received, 0);
            assert_eq!(report.response_frame_bytes, None);
            assert_eq!(execution.response_first_byte_us, None);
        }
    }
}
