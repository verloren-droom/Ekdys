//! Unbuffered secret input through the platform's verified inherited channel.

use zeroize::Zeroizing;

#[cfg(unix)]
#[path = "pipe_input/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "pipe_input/windows.rs"]
mod platform;

type Reader<'a> = dyn FnMut(&mut [u8]) -> Result<usize, &'static str> + 'a;

enum ReadKind {
    Bounded,
    Frame,
}

fn fill(
    bytes: &mut [u8],
    mut read: impl FnMut(&mut [u8]) -> Result<usize, &'static str>,
) -> Result<usize, &'static str> {
    let mut size = 0;
    while size < bytes.len() {
        let count = read(&mut bytes[size..])?;
        if count == 0 {
            break;
        }
        size += count;
    }
    Ok(size)
}

/// Read to EOF into caller-owned storage with one spare byte to detect overflow.
pub fn read_bounded(
    bytes: &mut [u8],
    [unavailable, requires_pipe, invalid]: [&'static str; 3],
    minimum: usize,
) -> Result<usize, &'static str> {
    platform::with_reader(unavailable, requires_pipe, ReadKind::Bounded, |read, _| {
        let size = fill(bytes, read)?;
        if size < minimum || size == bytes.len() {
            return Err(invalid);
        }
        Ok(size)
    })
}

/// Read one fixed-size secret, optionally requiring that it ends the stream.
pub fn read_exact<const BYTES: usize>(
    [unavailable, requires_pipe, invalid]: [&'static str; 3],
    require_eof: bool,
) -> Result<Zeroizing<[u8; BYTES]>, &'static str> {
    platform::with_reader(
        unavailable,
        requires_pipe,
        ReadKind::Frame,
        |read, protected| {
            let mut bytes = Zeroizing::new([0; BYTES]);
            if fill(bytes.as_mut(), &mut *read)? != BYTES {
                // A protected supervisor channel closing early is a transport
                // failure. A standalone EOF terminates the submitted input.
                return Err(if protected { unavailable } else { invalid });
            }
            if require_eof {
                let mut extra = Zeroizing::new([0; 1]);
                if read(extra.as_mut())? != 0 {
                    return Err(invalid);
                }
            }
            Ok(bytes)
        },
    )
}
