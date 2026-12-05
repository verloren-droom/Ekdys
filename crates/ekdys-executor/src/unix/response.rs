//! Assemble one bounded response without growing or copying its body repeatedly.

use crate::{ExecutorError, protocol};
use std::{
    io::{ErrorKind, Read},
    time::Instant,
};
use zeroize::{Zeroize, Zeroizing};

const READ_BYTES: usize = 4096;

pub(super) struct ResponseFrame {
    // Only used before a complete header and when checking for trailing bytes.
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
        let target = match self.length {
            None => &mut self.first[self.received..],
            Some(length) if self.received < length => {
                // Preserve the existing bounded read/check cadence even when a
                // peer has already made an entire large body available.
                let end = self.received.saturating_add(READ_BYTES).min(length);
                &mut self.frame[self.received..end]
            }
            Some(_) => &mut self.first[..1],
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
            // Validate the declared bound before this sole body allocation.
            // Initialize only this frame, then receive into it directly. The
            // first read can include body bytes, copied once before clearing.
            self.frame = Zeroizing::new(vec![0; length]);
            self.frame[..self.received].copy_from_slice(&self.first[..self.received]);
            self.first.zeroize();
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
        if self.length.is_some() {
            &self.frame[..self.received]
        } else {
            &self.first[..self.received]
        }
    }
}
