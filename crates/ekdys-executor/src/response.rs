//! Assemble one bounded response without growing or copying its body repeatedly.

use crate::{ExecutorError, protocol};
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
    first_byte: Option<Instant>,
}

impl ResponseFrame {
    pub(super) fn new() -> Self {
        Self {
            first: Zeroizing::new([0; READ_BYTES]),
            frame: Zeroizing::new(Vec::new()),
            received: 0,
            length: None,
            first_byte: None,
        }
    }

    /// None means interrupted/not ready; Some(0) is the independently required EOF.
    pub(super) fn read(&mut self, reader: &mut impl Read) -> Result<Option<usize>, ExecutorError> {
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
        if self.first_byte.is_none() {
            // Observe the successful read before header checking/allocation,
            // including a first read whose header is subsequently rejected.
            self.first_byte = Some(Instant::now());
        }
        if self.length == Some(self.received) {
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
        Ok(Some(count))
    }

    pub(super) fn received(&self) -> usize {
        self.received
    }

    pub(super) fn length(&self) -> Option<usize> {
        self.length
    }

    pub(super) fn first_byte(&self) -> Option<Instant> {
        self.first_byte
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
            for mut fragment in wire.chunks(3) {
                let count = fragment.len();
                assert_eq!(response.read(&mut fragment).unwrap(), Some(count));
            }
            assert_eq!(response.frame.capacity() == 0, length <= READ_BYTES);
            assert_eq!(response.read(&mut std::io::empty()).unwrap(), Some(0));
            assert_eq!(response.bytes(), wire);
            assert_eq!(response.read(&mut &b"x"[..]), Err(ExecutorError::Protocol));
        }
    }
}
