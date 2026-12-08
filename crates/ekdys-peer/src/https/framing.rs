//! Decode one bounded HTTP response, including the final EOF, before handing off its body.

use super::{Control, Mode, Response};
use std::{
    io::{self, Read},
    ops::Range,
};
use zeroize::Zeroizing;

pub(super) const HEADER_LIMIT: usize = 8192;

pub(super) fn read_response(
    stream: &mut impl Read,
    max: usize,
    control: &dyn Control,
) -> Result<Vec<u8>, &'static str> {
    match read_response_mode(stream, max, control, Mode::Strict)? {
        Response::Body(bytes) => Ok(bytes),
        _ => Err("https_http_rejected"),
    }
}
pub(super) fn read_response_mode(
    stream: &mut impl Read,
    max: usize,
    control: &dyn Control,
    mode: Mode,
) -> Result<Response, &'static str> {
    let (mut body, location) = read_framed(
        stream,
        max,
        control,
        mode != Mode::Strict,
        mode == Mode::GithubAsset,
        |status| {
            if status == 200 {
                Ok(())
            } else {
                Err("https_http_rejected")
            }
        },
    )?;
    Ok(match location {
        Some(location) => Response::Redirect(location),
        None => Response::Body(std::mem::take(&mut *body)),
    })
}

/// Read bounded fixed-length or chunked HTTP/1.1. The caller interprets HTTP status.
/// Redirects are never followed and encoded bodies are refused.
pub fn read_body(
    stream: &mut impl Read,
    max: usize,
    control: &dyn Control,
    status: impl FnOnce(u16) -> Result<(), &'static str>,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    read_framed(stream, max, control, true, false, status).map(|(body, _)| body)
}

type FramedBody = (Zeroizing<Vec<u8>>, Option<String>);

fn read_framed(
    stream: &mut impl Read,
    max: usize,
    control: &dyn Control,
    allow_chunks: bool,
    allow_redirect: bool,
    status: impl FnOnce(u16) -> Result<(), &'static str>,
) -> Result<FramedBody, &'static str> {
    // Reuse this clearing allocation for chunk framing. Fixed-length bodies
    // go straight to the destination after the last header read's suffix.
    let mut header = Zeroizing::new([0; HEADER_LIMIT]);
    let mut used: usize = 0;
    let header_end = loop {
        control.check()?;
        let limit = (HEADER_LIMIT - used).min(1024);
        let count = stream
            .read(&mut header[used..used + limit])
            .map_err(|_| "https_download_failed")?;
        if count == 0 {
            return Err("https_http_invalid");
        }
        let start = used.saturating_sub(3);
        used += count;
        if let Some(end) = header[start..used]
            .windows(4)
            .position(|v| v == b"\r\n\r\n")
            .map(|n| start + n + 4)
        {
            break end;
        }
        if used == HEADER_LIMIT {
            return Err("https_http_invalid");
        }
    };
    let (length, location) = framing(
        &header[..header_end],
        max,
        allow_chunks,
        allow_redirect,
        status,
    )?;
    let mut input = BodyReader {
        stream,
        buffer: header.as_mut_slice(),
        pending: header_end..used,
    };
    let body = if let Some(length) = length {
        let mut bytes = Zeroizing::new(vec![0; length]);
        let mut offset = 0;
        let mut reported = 0;
        let progress_step = length.div_ceil(8).max(8 * 1024);
        while offset < length {
            control.check()?;
            let count = input
                .read(&mut bytes[offset..])
                .map_err(|_| "https_download_failed")?;
            if count == 0 {
                return Err("https_http_invalid");
            }
            offset += count;
            if offset == length || offset - reported >= progress_step {
                control.body_progress(offset, length)?;
                reported = offset;
            }
        }
        bytes
    } else {
        chunked(
            &mut input,
            if location.is_some() {
                8192.min(max)
            } else {
                max
            },
            control,
        )?
    };
    control.check()?;
    if input
        .read(&mut [0; 1])
        .map_err(|_| "https_download_failed")?
        != 0
    {
        return Err("https_http_invalid");
    }
    control.check()?;
    Ok((body, location))
}
fn framing(
    header: &[u8],
    max: usize,
    allow_chunks: bool,
    allow_redirect: bool,
    status: impl FnOnce(u16) -> Result<(), &'static str>,
) -> Result<(Option<usize>, Option<String>), &'static str> {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut response = httparse::Response::new(&mut headers);
    if response.parse(header).map_err(|_| "https_http_invalid")?
        != httparse::Status::Complete(header.len())
        || response.version != Some(1)
    {
        return Err("https_http_rejected");
    }
    let code = response.code.ok_or("https_http_invalid")?;
    let redirect = code == 302 && allow_redirect;
    if !redirect {
        status(code)?;
    }
    let mut length = None;
    let mut chunks = false;
    let mut location = None;
    for header in response.headers.iter() {
        if header.name.eq_ignore_ascii_case("content-encoding") && header.value != b"identity" {
            return Err("https_encoding_rejected");
        }
        if header.name.eq_ignore_ascii_case("transfer-encoding") {
            if !allow_chunks || chunks || header.value != b"chunked" {
                return Err("https_encoding_rejected");
            }
            chunks = true;
        }
        if header.name.eq_ignore_ascii_case("content-length") {
            if length.is_some()
                || header.value.is_empty()
                || !header.value.iter().all(u8::is_ascii_digit)
            {
                return Err("https_http_invalid");
            }
            length = Some(
                std::str::from_utf8(header.value)
                    .ok()
                    .and_then(|v| v.parse::<usize>().ok())
                    .filter(|v| *v <= if redirect { 8192.min(max) } else { max })
                    .ok_or("https_download_too_large")?,
            );
        }
        if header.name.eq_ignore_ascii_case("location") && redirect {
            if location.is_some() || header.value.len() > 4096 {
                return Err("https_http_invalid");
            }
            location = Some(
                std::str::from_utf8(header.value)
                    .map_err(|_| "https_http_invalid")?
                    .to_string(),
            );
        }
    }
    if chunks && length.is_some() || !chunks && length.is_none() || redirect && location.is_none() {
        return Err("https_http_invalid");
    }
    Ok((length, location))
}
// Body bytes can go directly to their destination. Chunk delimiters are small
// and frequent, so read ahead into the existing header buffer for those only.
struct BodyReader<'a, R> {
    stream: &'a mut R,
    buffer: &'a mut [u8],
    pending: Range<usize>,
}

impl<R: Read> BodyReader<'_, R> {
    fn drain(&mut self, out: &mut [u8]) -> usize {
        let count = self.pending.len().min(out.len());
        let end = self.pending.start + count;
        out[..count].copy_from_slice(&self.buffer[self.pending.start..end]);
        self.pending.start = end;
        count
    }

    fn read_metadata(
        &mut self,
        mut out: &mut [u8],
        control: &dyn Control,
    ) -> Result<(), &'static str> {
        while !out.is_empty() {
            if self.pending.is_empty() {
                control.check()?;
                let count = match self.stream.read(self.buffer) {
                    Ok(count) => count,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => return Err("https_http_invalid"),
                };
                if count == 0 {
                    return Err("https_http_invalid");
                }
                self.pending = 0..count;
            }
            let count = self.drain(out);
            out = &mut out[count..];
        }
        Ok(())
    }
}

impl<R: Read> Read for BodyReader<'_, R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pending.is_empty() {
            self.stream.read(out)
        } else {
            Ok(self.drain(out))
        }
    }
}

fn chunked(
    input: &mut BodyReader<'_, impl Read>,
    max: usize,
    control: &dyn Control,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let mut bytes = Zeroizing::new(Vec::new());
    for _ in 0..4096 {
        control.check()?;
        let mut line = [0; 19];
        let mut used = 0;
        let size = loop {
            if used == line.len() {
                return Err("https_http_invalid");
            }
            input.read_metadata(&mut line[used..=used], control)?;
            used += 1;
            if line[..used].ends_with(b"\r\n") {
                break &line[..used - 2];
            }
        };
        if size.is_empty() || !size.iter().all(u8::is_ascii_hexdigit) {
            return Err("https_http_invalid");
        }
        let size = usize::from_str_radix(
            std::str::from_utf8(size).map_err(|_| "https_http_invalid")?,
            16,
        )
        .map_err(|_| "https_download_too_large")?;
        if size == 0 {
            let mut end = [0; 2];
            input.read_metadata(&mut end, control)?;
            if end != *b"\r\n" {
                return Err("https_http_invalid");
            }
            return Ok(bytes);
        }
        let total = bytes
            .len()
            .checked_add(size)
            .filter(|s| *s <= max)
            .ok_or("https_download_too_large")?;
        let start = bytes.len();
        // Growing Vec in place can release an allocation containing earlier plaintext.
        if total > bytes.capacity() {
            let capacity = total.max(bytes.capacity().saturating_mul(2)).min(max);
            let mut next = Zeroizing::new(Vec::with_capacity(capacity));
            next.extend_from_slice(&bytes);
            bytes = next;
        }
        bytes.resize(total, 0);
        let mut received = start;
        while received < total {
            control.check()?;
            let count = input
                .read(&mut bytes[received..])
                .map_err(|_| "https_download_failed")?;
            if count == 0 {
                return Err("https_http_invalid");
            }
            received += count;
        }
        let mut end = [0; 2];
        input.read_metadata(&mut end, control)?;
        if end != *b"\r\n" {
            return Err("https_http_invalid");
        }
    }
    Err("https_download_too_large")
}
