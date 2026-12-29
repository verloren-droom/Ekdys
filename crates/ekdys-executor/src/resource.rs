//! Synchronous, read-only ranges on the invocation's existing private channel.

use crate::ExecutorError;
use ekdys_core::PluginProgram;
use std::io::{Read, Write};
#[cfg(any(unix, windows))]
use zeroize::Zeroizing;

const READ: u8 = 3;
const HEADER: usize = 17;
/// Batch adjacent authenticated blocks into one bounded transport request.
/// Small ranges still transfer only the bytes the caller asked for.
pub const RESOURCE_TRANSFER_BYTES: usize = 4 * ekdys_core::RESOURCE_BLOCK_BYTES;

/// Called only from the worker. Each response is exactly the requested block.
pub fn read_resource(
    mut input: impl Read,
    mut output: impl Write,
    index: usize,
    mut offset: usize,
    data: &mut [u8],
) -> Result<(), ExecutorError> {
    let index = u32::try_from(index).map_err(|_| ExecutorError::Protocol)?;
    let mut frame = [0; 4 + HEADER];
    frame[..4].copy_from_slice(&(HEADER as u32).to_be_bytes());
    frame[4] = READ;
    frame[5..9].copy_from_slice(&index.to_be_bytes());
    for chunk in data.chunks_mut(RESOURCE_TRANSFER_BYTES) {
        frame[9..17].copy_from_slice(&(offset as u64).to_be_bytes());
        frame[17..].copy_from_slice(&(chunk.len() as u32).to_be_bytes());
        output
            .write_all(&frame)
            .and_then(|()| output.flush())
            .map_err(|_| ExecutorError::Transport)?;
        input
            .read_exact(chunk)
            .map_err(|_| ExecutorError::Transport)?;
        offset = offset
            .checked_add(chunk.len())
            .ok_or(ExecutorError::Protocol)?;
    }
    Ok(())
}

/// All transports use this same range check before touching the owned snapshot.
#[cfg(any(unix, windows))]
pub(crate) fn reply(
    program: PluginProgram<'_>,
    frame: &[u8],
) -> Option<Result<Zeroizing<Vec<u8>>, ExecutorError>> {
    (frame.get(4) == Some(&READ)).then(|| read_range(program, frame))
}

#[cfg(any(unix, windows))]
fn read_range(
    program: PluginProgram<'_>,
    frame: &[u8],
) -> Result<Zeroizing<Vec<u8>>, ExecutorError> {
    if frame.len() != HEADER + 4 {
        return Err(ExecutorError::Protocol);
    }
    let index = u32::from_be_bytes(frame[5..9].try_into().unwrap()) as usize;
    let offset = u64::from_be_bytes(frame[9..17].try_into().unwrap());
    let offset = usize::try_from(offset).map_err(|_| ExecutorError::Protocol)?;
    let count = u32::from_be_bytes(frame[17..].try_into().unwrap()) as usize;
    let entry = program
        .resources
        .get(index)
        .ok_or(ExecutorError::Protocol)?;
    if !(1..=RESOURCE_TRANSFER_BYTES).contains(&count)
        || offset > entry.bytes
        || count > entry.bytes - offset
    {
        return Err(ExecutorError::Protocol);
    }
    // encode_request has already checked the sum of all resource lengths.
    let start = program.resources[..index]
        .iter()
        .map(|item| item.bytes)
        .sum::<usize>();
    let mut bytes = Zeroizing::new(vec![0; count]);
    program
        .reader
        .ok_or(ExecutorError::Protocol)?
        .read_exact_at(start + offset, &mut bytes)
        .map_err(ExecutorError::Resource)?;
    Ok(bytes)
}
