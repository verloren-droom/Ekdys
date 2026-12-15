//! Optional local progress frames. A slow controller can miss intermediate
//! samples; a partially written frame must finish before another frame starts.
use ekdys_peer::FileProgress;
use std::io::{self, Write};

type Frame = [u8; 29];

pub(super) struct Output<W> {
    write: W,
    pending: Option<(Frame, usize)>,
    latest: Option<Frame>,
}

impl<W: Fn(&[u8]) -> io::Result<usize>> Output<W> {
    pub(super) fn new(write: W) -> Self {
        Self {
            write,
            pending: None,
            latest: None,
        }
    }

    pub(super) fn update(&mut self, value: FileProgress) {
        let mut frame = [0; 29];
        frame[..5].copy_from_slice(&[12, 0, 0, 0, 24]);
        frame[5..13].copy_from_slice(&value.total_bytes.to_be_bytes());
        frame[13..21].copy_from_slice(&value.reused_bytes.to_be_bytes());
        frame[21..].copy_from_slice(&value.transferred_bytes.to_be_bytes());
        if self
            .pending
            .as_ref()
            .is_some_and(|(_, written)| *written > 0)
        {
            self.latest = Some(frame);
        } else {
            self.pending = Some((frame, 0));
            self.latest = None;
        }
        while let Some((frame, written)) = &mut self.pending {
            match (self.write)(&frame[*written..]) {
                Ok(count) if count > 0 => *written += count,
                _ => break,
            }
            if *written < frame.len() {
                break;
            }
            self.pending = self.latest.take().map(|frame| (frame, 0));
        }
    }

    pub(super) fn finish(self, out: &mut impl Write) -> io::Result<()> {
        if let Some((frame, written)) = self.pending {
            out.write_all(&frame[written..])?;
        }
        if let Some(frame) = self.latest {
            out.write_all(&frame)?;
        }
        Ok(())
    }
}
