//! Bounded HTTP/1.1 over verified TLS 1.3; no redirects or content decoding.

pub trait Control {
    fn deadline(&self) -> Instant;
    fn check(&self) -> Result<(), &'static str>;
    /// Fixed-length payload bytes, after HTTP framing and before final EOF validation.
    fn body_progress(&self, _received: usize, _total: usize) -> Result<(), &'static str> {
        Ok(())
    }
    fn before_request(&self) -> Result<(), &'static str> {
        self.check()
    }
    fn traffic(&self) -> Option<&crate::Traffic> {
        None
    }
}
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{CertificateDer, ServerName, pem::PemObject},
};
use std::{
    fmt::Write as _,
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpStream},
    sync::Arc,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const HEADER_LIMIT: usize = 8192;

pub fn configuration(bytes: &[u8], crls: Option<&[u8]>) -> Result<Arc<ClientConfig>, &'static str> {
    if bytes.is_empty() || bytes.len() > 65536 {
        return Err("https_roots_invalid");
    }
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_slice_iter(bytes) {
        roots
            .add(certificate.map_err(|_| "https_roots_invalid")?)
            .map_err(|_| "https_roots_invalid")?;
    }
    configuration_with_roots(roots, crls)
}

pub fn configuration_with_roots(
    roots: RootCertStore,
    crls: Option<&[u8]>,
) -> Result<Arc<ClientConfig>, &'static str> {
    if roots.is_empty() {
        return Err("https_roots_invalid");
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| "https_tls_failed")?;
    let mut config = if let Some(crls) = crls {
        use rustls::{client::WebPkiServerVerifier, pki_types::CertificateRevocationListDer};
        if crls.is_empty() || crls.len() > 32768 {
            return Err("https_revocation_invalid");
        }
        let lists = CertificateRevocationListDer::pem_slice_iter(crls)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| "https_revocation_invalid")?;
        if lists.is_empty() || lists.len() > 4 {
            return Err("https_revocation_invalid");
        }
        let verifier = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider)
            .with_crls(lists)
            .enforce_revocation_expiration()
            .build()
            .map_err(|_| "https_revocation_invalid")?;
        builder.with_webpki_verifier(verifier).with_no_client_auth()
    } else {
        builder.with_root_certificates(roots).with_no_client_auth()
    };
    config.resumption = rustls::client::Resumption::disabled();
    config.enable_early_data = false;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

struct Connection<'a> {
    socket: TcpStream,
    control: &'a dyn Control,
    read_timeout: Option<Duration>,
    write_timeout: Option<Duration>,
}

enum Direction {
    Read,
    Write,
}

impl Connection<'_> {
    fn transfer<T>(
        &mut self,
        direction: Direction,
        mut operation: impl FnMut(&mut TcpStream) -> io::Result<T>,
    ) -> io::Result<T> {
        loop {
            self.control.check().map_err(io::Error::other)?;
            let remaining = self
                .control
                .deadline()
                .checked_duration_since(Instant::now())
                .filter(|remaining| !remaining.is_zero())
                .ok_or_else(|| io::Error::other("https_deadline_exceeded"))?
                .min(Duration::from_millis(50));
            // This owner never changes socket options elsewhere. Cache only a
            // successful setting, and shorten it as the absolute end approaches.
            let cached = match direction {
                Direction::Read => &mut self.read_timeout,
                Direction::Write => &mut self.write_timeout,
            };
            if *cached != Some(remaining) {
                match direction {
                    Direction::Read => self.socket.set_read_timeout(Some(remaining))?,
                    Direction::Write => self.socket.set_write_timeout(Some(remaining))?,
                }
                *cached = Some(remaining);
            }
            match operation(&mut self.socket) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                result => return result,
            }
        }
    }
}

impl Read for Connection<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let size = self.transfer(Direction::Read, |socket| socket.read(bytes))?;
        if let Some(traffic) = self.control.traffic() {
            traffic.transferred(false, size);
        }
        Ok(size)
    }
}
impl Write for Connection<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let size = self.transfer(Direction::Write, |socket| socket.write(bytes))?;
        if let Some(traffic) = self.control.traffic() {
            traffic.transferred(true, size);
        }
        Ok(size)
    }
    fn flush(&mut self) -> io::Result<()> {
        // TcpStream has no userspace output buffer. rustls owns TLS flushing;
        // its actual writes still pass through the controlled transfer above.
        self.control.check().map_err(io::Error::other)
    }
}

pub struct Request<'a> {
    pub host: &'a str,
    pub authority: &'a str,
    pub address: Ipv4Addr,
    pub port: u16,
    pub path: &'a str,
    pub max: usize,
    pub expected: Option<&'a [u8; 32]>,
}
/// Existing application callers retain strict fixed-length, no-redirect responses.
pub fn get(
    request: Request<'_>,
    config: &Arc<ClientConfig>,
    control: &dyn Control,
) -> Result<Vec<u8>, &'static str> {
    match transfer(request, config, control, Mode::Strict)? {
        Response::Body(bytes) => Ok(bytes),
        _ => Err("https_http_rejected"),
    }
}
/// Send a bounded JSON body to an already selected TLS peer. The caller owns
/// the route, application headers, JSON and interpretation of HTTP status.
pub fn post_json(
    request: Request<'_>,
    headers: &[(&str, &str)],
    body: &[u8],
    config: &Arc<ClientConfig>,
    control: &dyn Control,
    status: fn(u16) -> Result<(), &'static str>,
) -> Result<Vec<u8>, &'static str> {
    if body.is_empty() || body.len() > 32768 || request.max > 32768 {
        return Err("https_request_invalid");
    }
    let head = json_request_head(&request, headers, Some(body.len()))?;
    let mut stream = verified_stream(
        request.host,
        SocketAddrV4::new(request.address, request.port),
        request.expected,
        config,
        control,
    )?;
    control.before_request()?;
    stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.write_all(body))
        .and_then(|()| stream.flush())
        .map_err(|_| "https_delivery_unknown")?;
    drop(head);

    let mut rejected = None;
    let response = read_body(&mut stream, request.max, control, |code| {
        let result = status(code);
        rejected = result.err();
        result
    });
    response.map_err(|_| rejected.unwrap_or("https_delivery_unknown"))
}

/// Read a bounded JSON document over the same authenticated transport as POST.
/// The caller supplies authentication headers and an already selected peer.
pub fn get_json(
    request: Request<'_>,
    headers: &[(&str, &str)],
    config: &Arc<ClientConfig>,
    control: &dyn Control,
    status: fn(u16) -> Result<(), &'static str>,
) -> Result<Vec<u8>, &'static str> {
    let head = json_request_head(&request, headers, None)?;
    let mut stream = verified_stream(
        request.host,
        SocketAddrV4::new(request.address, request.port),
        request.expected,
        config,
        control,
    )?;
    control.before_request()?;
    let sent = stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.flush());
    drop(head);
    control.check()?;
    sent.map_err(|_| "https_download_failed")?;
    read_body(&mut stream, request.max, control, status)
}

fn json_request_head(
    request: &Request<'_>,
    headers: &[(&str, &str)],
    length: Option<usize>,
) -> Result<Zeroizing<String>, &'static str> {
    let Request {
        host,
        authority,
        port,
        path,
        max,
        ..
    } = *request;
    if !valid_target(authority, path)
        || path.contains(['?', '#', '\\'])
        || !(authority == host && port == 443
            || authority
                .strip_prefix(host)
                .and_then(|suffix| suffix.strip_prefix(':'))
                .is_some_and(|suffix| suffix.parse::<u16>() == Ok(port)))
        || !(1..=ekdys_core::MAX_JSON_BYTES).contains(&max)
        || !valid_json_headers(headers)
    {
        return Err("https_request_invalid");
    }
    let method = if length.is_some() { "POST" } else { "GET" };
    let mut head = Zeroizing::new(format!(
        "{method} {path} HTTP/1.1\r\nHost: {authority}\r\nAccept: application/json\r\nAccept-Encoding: identity\r\nConnection: close\r\n"
    ));
    if let Some(length) = length {
        write!(
            head,
            "Content-Type: application/json\r\nContent-Length: {length}\r\n"
        )
        .map_err(|_| "https_request_invalid")?;
    }
    head.reserve(
        headers
            .iter()
            .map(|(name, value)| name.len() + value.len() + 4)
            .sum::<usize>()
            + 2,
    );
    for (name, value) in headers {
        write!(head, "{name}: {value}\r\n").map_err(|_| "https_request_invalid")?;
    }
    head.push_str("\r\n");
    Ok(head)
}

fn valid_json_headers(headers: &[(&str, &str)]) -> bool {
    const RESERVED: &[&str] = &[
        "host",
        "connection",
        "content-type",
        "content-length",
        "content-encoding",
        "transfer-encoding",
        "accept",
        "accept-encoding",
        "expect",
        "upgrade",
        "trailer",
        "te",
        "proxy-authorization",
        "proxy-connection",
    ];
    headers.len() <= 8
        && headers.iter().enumerate().all(|(index, (name, value))| {
            !name.is_empty()
                && name.len() <= 64
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                && !value.is_empty()
                && value.len() <= 2048
                && value.bytes().all(|byte| (b' '..=b'~').contains(&byte))
                && !RESERVED
                    .iter()
                    .any(|reserved| name.eq_ignore_ascii_case(reserved))
                && !headers[..index]
                    .iter()
                    .any(|(previous, _)| name.eq_ignore_ascii_case(previous))
        })
}

fn valid_target(authority: &str, path: &str) -> bool {
    !authority.is_empty()
        && authority
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-:".contains(&byte))
        && path.starts_with('/')
        && !path
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte == b' ')
}

/// Only the GitHub release adapter opts into bounded chunk framing and a returned redirect.
pub fn github(
    request: Request<'_>,
    config: &Arc<ClientConfig>,
    control: &dyn Control,
    asset: bool,
) -> Result<Response, &'static str> {
    transfer(
        request,
        config,
        control,
        if asset {
            Mode::GithubAsset
        } else {
            Mode::GithubMetadata
        },
    )
}
pub enum Response {
    Body(Vec<u8>),
    Redirect(String),
}
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Strict,
    GithubMetadata,
    GithubAsset,
}
fn transfer(
    request: Request<'_>,
    config: &Arc<ClientConfig>,
    control: &dyn Control,
    mode: Mode,
) -> Result<Response, &'static str> {
    let Request {
        host,
        authority,
        address,
        port,
        path,
        max,
        expected,
    } = request;
    if !valid_target(authority, path) {
        return Err("https_request_invalid");
    }
    let result = (|| {
        let mut stream = verified_stream(
            host,
            SocketAddrV4::new(address, port),
            expected,
            config,
            control,
        )?;
        control.before_request()?;
        let accept = match mode {
            Mode::Strict => "",
            Mode::GithubMetadata => "Accept: application/vnd.github+json\r\n",
            Mode::GithubAsset => "Accept: application/octet-stream\r\n",
        };
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {authority}\r\nUser-Agent: Ekdys/{}\r\n{accept}Accept-Encoding: identity\r\nConnection: close\r\n\r\n",
            env!("CARGO_PKG_VERSION")
        );
        stream
            .write_all(request.as_bytes())
            .and_then(|()| stream.flush())
            .map_err(|_| "https_tls_failed")?;
        read_response_mode(&mut stream, max, control, mode)
    })();
    // Preserve cancellation and the original deadline as observable outcomes.
    control.check()?;
    result
}

/// Open a TLS stream with authenticated peer identity and the caller's I/O deadline.
fn verified_stream<'a>(
    host: &str,
    address: SocketAddrV4,
    expected: Option<&[u8; 32]>,
    config: &Arc<ClientConfig>,
    control: &'a dyn Control,
) -> Result<impl Read + Write + 'a, &'static str> {
    control.check()?;
    let socket = crate::tcp::connect(
        address,
        control.deadline(),
        &|| control.check(),
        "https_connect_failed",
    )?;
    let name = ServerName::try_from(host.to_owned()).map_err(|_| "https_tls_failed")?;
    let client = ClientConnection::new(config.clone(), name).map_err(|_| "https_tls_failed")?;
    let mut stream = StreamOwned::new(
        client,
        Connection {
            socket,
            control,
            read_timeout: None,
            write_timeout: None,
        },
    );
    // Complete chain/name/revocation authentication before sending HTTP.
    while stream.conn.is_handshaking() {
        control.check()?;
        stream
            .conn
            .complete_io(&mut stream.sock)
            .map_err(|_| "https_tls_failed")?;
    }
    if let Some(expected) = expected {
        let certificate = stream
            .conn
            .peer_certificates()
            .and_then(|chain| chain.first())
            .ok_or("https_tls_failed")?;
        if ring::digest::digest(&ring::digest::SHA256, certificate.as_ref()).as_ref() != expected {
            return Err("https_certificate_mismatch");
        }
    }
    Ok(stream)
}

fn read_response(
    stream: &mut impl Read,
    max: usize,
    control: &dyn Control,
) -> Result<Vec<u8>, &'static str> {
    match read_response_mode(stream, max, control, Mode::Strict)? {
        Response::Body(bytes) => Ok(bytes),
        _ => Err("https_http_rejected"),
    }
}
fn read_response_mode(
    stream: &mut impl Read,
    max: usize,
    control: &dyn Control,
    mode: Mode,
) -> Result<Response, &'static str> {
    read_framed(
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
    )
}

/// Read bounded fixed-length or chunked HTTP/1.1. The caller interprets HTTP status.
/// Redirects are never followed and encoded bodies are refused.
pub fn read_body(
    stream: &mut impl Read,
    max: usize,
    control: &dyn Control,
    status: impl FnOnce(u16) -> Result<(), &'static str>,
) -> Result<Vec<u8>, &'static str> {
    match read_framed(stream, max, control, true, false, status)? {
        Response::Body(bytes) => Ok(bytes),
        Response::Redirect(_) => Err("https_http_rejected"),
    }
}

fn read_framed(
    stream: &mut impl Read,
    max: usize,
    control: &dyn Control,
    allow_chunks: bool,
    allow_redirect: bool,
    status: impl FnOnce(u16) -> Result<(), &'static str>,
) -> Result<Response, &'static str> {
    // A fixed header budget also bounds prefetch. Once checked, the body goes
    // directly into its final allocation; only the last header read's suffix
    // (fewer than 1024 bytes) needs copying.
    let mut header = [0; HEADER_LIMIT];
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
    let mut input = io::Cursor::new(&header[header_end..used]).chain(stream);
    let body = if let Some(length) = length {
        let mut bytes = vec![0; length];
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
    Ok(if let Some(location) = location {
        Response::Redirect(location)
    } else {
        Response::Body(body)
    })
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
fn chunked(
    input: &mut impl Read,
    max: usize,
    control: &dyn Control,
) -> Result<Vec<u8>, &'static str> {
    let mut bytes = Vec::new();
    for _ in 0..4096 {
        control.check()?;
        let mut line = Vec::with_capacity(18);
        loop {
            let mut byte = [0];
            input
                .read_exact(&mut byte)
                .map_err(|_| "https_http_invalid")?;
            line.push(byte[0]);
            if line.ends_with(b"\r\n") {
                break;
            }
            if line.len() > 18 {
                return Err("https_http_invalid");
            }
        }
        let size = &line[..line.len() - 2];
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
            input
                .read_exact(&mut end)
                .map_err(|_| "https_http_invalid")?;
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
        input
            .read_exact(&mut end)
            .map_err(|_| "https_http_invalid")?;
        if end != *b"\r\n" {
            return Err("https_http_invalid");
        }
    }
    Err("https_download_too_large")
}

#[doc(hidden)]
pub fn response_for_test(
    bytes: &[u8],
    max: usize,
    control: &dyn Control,
) -> Result<Vec<u8>, &'static str> {
    read_response(&mut io::Cursor::new(bytes), max, control)
}

#[cfg(test)]
mod tests;
