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
    stream: &mut dyn Read,
    max: usize,
    control: &dyn Control,
    mode: Mode,
) -> Result<Response, &'static str> {
    read_get(stream, max, control, mode, |body| {
        Ok(std::mem::take(&mut *body.collect()?))
    })
}

pub(super) fn read_get<T>(
    stream: &mut dyn Read,
    max: usize,
    control: &dyn Control,
    mode: Mode,
    receive: impl FnOnce(&mut Body<'_>) -> Result<T, &'static str>,
) -> Result<Response<T>, &'static str> {
    read_framed(
        stream,
        max,
        control,
        mode,
        |status| (status == 200).then_some(()).ok_or("https_http_rejected"),
        receive,
    )
}

/// Read bounded fixed-length or chunked HTTP/1.1. The caller interprets HTTP status.
/// Redirects are never followed and encoded bodies are refused.
pub fn read_body(
    stream: &mut impl Read,
    max: usize,
    control: &dyn Control,
    status: impl FnOnce(u16) -> Result<(), &'static str>,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    match read_framed(stream, max, control, Mode::Json, status, |body| {
        body.collect()
    })? {
        Response::Body(bytes) => Ok(bytes),
        Response::Redirect(_) => Err("https_http_rejected"),
    }
}

fn read_framed<T>(
    stream: &mut dyn Read,
    max: usize,
    control: &dyn Control,
    mode: Mode,
    status: impl FnOnce(u16) -> Result<(), &'static str>,
    receive: impl FnOnce(&mut Body<'_>) -> Result<T, &'static str>,
) -> Result<Response<T>, &'static str> {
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
        mode != Mode::Strict,
        mode == Mode::GithubAsset,
        status,
    )?;
    let mut body = Body {
        input: BodyReader {
            stream,
            buffer: header.as_mut_slice(),
            pending: header_end..used,
        },
        length,
        remaining: length.unwrap_or(0),
        received: 0,
        download: location.is_none() && matches!(mode, Mode::Strict | Mode::GithubAsset),
        finished: false,
        max: if location.is_some() {
            max.min(8192)
        } else {
            max
        },
        control,
    };
    let result = match location {
        Some(location) => {
            body.collect()?;
            Response::Redirect(location)
        }
        None => Response::Body(receive(&mut body)?),
    };
    control.check()?;
    if body.next_part()? != 0
        || body
            .input
            .read(&mut [0; 1])
            .map_err(|_| "https_download_failed")?
            != 0
    {
        return Err("https_http_invalid");
    }
    control.check()?;
    Ok(result)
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
struct BodyReader<'a> {
    stream: &'a mut dyn Read,
    buffer: &'a mut [u8],
    pending: Range<usize>,
}

impl BodyReader<'_> {
    fn drain(&mut self, out: &mut [u8]) -> usize {
        let count = self.pending.len().min(out.len());
        let end = self.pending.start + count;
        out[..count].copy_from_slice(&self.buffer[self.pending.start..end]);
        self.pending.start = end;
        count
    }

    fn crlf(&mut self, control: &dyn Control) -> Result<(), &'static str> {
        let mut end = [0; 2];
        self.read_metadata(&mut end, control)?;
        (end == *b"\r\n").then_some(()).ok_or("https_http_invalid")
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

impl Read for BodyReader<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pending.is_empty() {
            self.stream.read(out)
        } else {
            Ok(self.drain(out))
        }
    }
}

/// A framed TLS response. Callers can fill bounded storage blocks without
/// allocating the advertised length. The response is returned only after EOF.
pub struct Body<'a> {
    input: BodyReader<'a>,
    length: Option<usize>,
    remaining: usize,
    received: usize,
    download: bool,
    finished: bool,
    max: usize,
    control: &'a dyn Control,
}

impl Body<'_> {
    pub fn length(&self) -> Option<usize> {
        self.length
    }

    pub fn read_exact(&mut self, mut output: &mut [u8]) -> Result<(), &'static str> {
        while !output.is_empty() {
            self.control.check()?;
            let part = self.next_part()?.min(output.len());
            if part == 0 {
                return Err("https_http_invalid");
            }
            let count = self
                .input
                .read(&mut output[..part])
                .map_err(|_| "https_download_failed")?;
            if count == 0 {
                return Err("https_http_invalid");
            }
            self.remaining -= count;
            self.received += count;
            output = &mut output[count..];
            if self.download {
                self.control.body_progress(self.received, self.length)?;
            }
        }
        Ok(())
    }

    fn collect(&mut self) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        let mut bytes = Zeroizing::new(Vec::new());
        // Every non-terminal part consumes at least one byte of the caller's
        // budget. Transport fragmentation does not change the accepted body.
        loop {
            let count = self.next_part()?;
            if count == 0 {
                return Ok(bytes);
            }
            let start = bytes.len();
            let total = start + count;
            // Reallocating a private body must not release uncleared plaintext.
            if total > bytes.capacity() {
                let capacity = total.max(bytes.capacity().saturating_mul(2)).min(self.max);
                let mut next = Zeroizing::new(Vec::with_capacity(capacity));
                next.extend_from_slice(&bytes);
                bytes = next;
            }
            bytes.resize(total, 0);
            self.read_exact(&mut bytes[start..])?;
        }
    }

    fn next_part(&mut self) -> Result<usize, &'static str> {
        if self.remaining != 0 || self.length.is_some() || self.finished {
            return Ok(self.remaining);
        }
        let input = &mut self.input;
        let control = self.control;
        control.check()?;
        if self.received != 0 {
            input.crlf(control)?;
        }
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
            input.crlf(control)?;
            self.finished = true;
        } else if size > self.max - self.received {
            return Err("https_download_too_large");
        }
        self.remaining = size;
        Ok(size)
    }
}
