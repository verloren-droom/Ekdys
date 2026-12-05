//! Bounded SMTP dialogue; provider text never escapes this owner.
use super::{MailControl, MailMessage, SmtpCredentials, SmtpMode, SubmissionError, socket::Socket};
use data_encoding::BASE64;
use ekdys_peer::account::registration::{MAX_BODY_BYTES, MAX_SUBJECT_BYTES};
use rustls::{ClientConnection, StreamOwned};
use std::{
    fmt::Write as _,
    io::{self, Read, Write},
    net::Shutdown,
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::{Zeroize, Zeroizing};

type Stream<'a, 'b> = StreamOwned<ClientConnection, Socket<'a, 'b>>;

fn encoded(bytes: &[u8]) -> Zeroizing<String> {
    let mut result = Zeroizing::new(String::with_capacity(BASE64.encode_len(bytes.len()) + 2));
    BASE64.encode_append(bytes, &mut result);
    result
}

// UTC only, bounded to RFC four-digit years; no locale/FFI/subprocess.
fn date() -> io::Result<String> {
    date_at(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_secs(),
    )
}
pub(super) fn date_at(seconds: u64) -> io::Result<String> {
    if seconds > 253_402_300_799 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let days = seconds / 86400;
    let weekdays = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    let weekday = weekdays[(days % 7) as usize];
    let mut remaining = days;
    let mut year = 1970u32;
    let leap =
        |year: u32| year.is_multiple_of(400) || year.is_multiple_of(4) && !year.is_multiple_of(100);
    loop {
        let length = if leap(year) { 366 } else { 365 };
        if remaining < length {
            break;
        }
        remaining -= length;
        year += 1;
    }
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let lengths = [
        31,
        if leap(year) { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 0;
    while remaining >= lengths[month] {
        remaining -= lengths[month];
        month += 1;
    }
    Ok(format!(
        "{weekday}, {:02} {} {year} {:02}:{:02}:{:02} +0000",
        remaining + 1,
        months[month],
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60
    ))
}

fn message(
    credentials: &SmtpCredentials,
    message: &MailMessage<'_>,
) -> io::Result<Zeroizing<String>> {
    // Reserve before appending secrets. SMTP headers stay owned by this encoder.
    if message.text().len() > MAX_BODY_BYTES || message.subject().len() > MAX_SUBJECT_BYTES {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let body = encoded(message.text().as_bytes());
    let mut wire = Zeroizing::new(String::with_capacity(2048));
    write!(
        &mut *wire,
        "Date: {}\r\nFrom: <{}>\r\nTo: <{}>\r\nSubject: ",
        date()?,
        credentials.mailbox.as_str(),
        message.recipient(),
    )
    .map_err(io::Error::other)?;
    let mut subject = message.subject();
    while !subject.is_empty() {
        // 42 UTF-8 bytes fit an RFC 2047 word and keep the first line at most 78 bytes.
        let (part, remaining) = subject.split_at(subject.floor_char_boundary(42));
        write!(
            &mut *wire,
            "=?UTF-8?B?{}?=",
            encoded(part.as_bytes()).as_str()
        )
        .map_err(io::Error::other)?;
        subject = remaining;
        if !subject.is_empty() {
            wire.push_str("\r\n ");
        }
    }
    wire.push_str("\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=UTF-8\r\nContent-Transfer-Encoding: base64\r\n\r\n");
    for line in body.as_bytes().chunks(76) {
        wire.push_str(std::str::from_utf8(line).expect("base64 is ASCII"));
        wire.push_str("\r\n");
    }
    wire.push_str(".\r\n");
    Ok(wire)
}

struct Reply {
    code: u16,
    login: bool,
    xoauth2: bool,
    start_tls: bool,
}

struct Dialogue<T> {
    stream: T,
    input: Zeroizing<[u8; 1024]>,
    start: usize,
    end: usize,
    uncertain: bool,
}
impl<T: Read + Write> Dialogue<T> {
    fn new(stream: T) -> Self {
        Self {
            stream,
            input: Zeroizing::new([0; 1024]),
            start: 0,
            end: 0,
            uncertain: false,
        }
    }

    fn byte(&mut self) -> io::Result<u8> {
        if self.start == self.end {
            self.input.zeroize();
            self.end = self.stream.read(&mut self.input[..])?;
            self.start = 0;
            if self.end == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        let byte = self.input[self.start];
        self.start += 1;
        Ok(byte)
    }
    fn reply(&mut self) -> io::Result<Reply> {
        let mut expected = None;
        let mut features = Reply {
            code: 0,
            login: false,
            xoauth2: false,
            start_tls: false,
        };
        let mut total = 0;
        for _ in 0..32 {
            let mut line = Zeroizing::new([0; 512]);
            let mut used = 0;
            loop {
                if used == line.len() {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                line[used] = self.byte()?;
                used += 1;
                if line[used - 1] == b'\n' {
                    break;
                }
            }
            total += used;
            if total > 8192 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if used < 6
                || &line[used - 2..used] != b"\r\n"
                || !line[..3].iter().all(u8::is_ascii_digit)
                || !line[4..used - 2].iter().all(|b| (0x20..=0x7e).contains(b))
                || !matches!(line[3], b'-' | b' ')
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let code = u16::from(line[0] - b'0') * 100
                + u16::from(line[1] - b'0') * 10
                + u16::from(line[2] - b'0');
            if !(200..600).contains(&code) || expected.is_some_and(|old| old != code) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            expected = Some(code);
            let mut fields = line[4..used - 2]
                .split(|b| *b == b' ')
                .filter(|part| !part.is_empty());
            if let Some(feature) = fields.next() {
                if feature.eq_ignore_ascii_case(b"AUTH") {
                    for mechanism in fields {
                        features.login |= mechanism.eq_ignore_ascii_case(b"LOGIN");
                        features.xoauth2 |= mechanism.eq_ignore_ascii_case(b"XOAUTH2");
                    }
                } else if feature.eq_ignore_ascii_case(b"STARTTLS") && fields.next().is_none() {
                    features.start_tls = true;
                }
            }
            if line[3] == b' ' {
                features.code = code;
                return Ok(features);
            }
        }
        Err(io::ErrorKind::InvalidData.into())
    }
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stream.write_all(bytes)?;
        self.stream.flush()
    }
    fn expect(&mut self, code: u16) -> io::Result<()> {
        if self.reply()?.code != code {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }
    fn command(&mut self, bytes: &[u8], code: u16) -> io::Result<()> {
        self.write(bytes)?;
        self.expect(code)
    }
    fn secret(&mut self, bytes: &[u8], code: u16) -> io::Result<()> {
        let mut value = encoded(bytes);
        value.push_str("\r\n");
        self.command(value.as_bytes(), code)
    }
    fn hello(&mut self) -> io::Result<Reply> {
        self.write(b"EHLO ekdys.invalid\r\n")?;
        let reply = self.reply()?;
        if reply.code != 250 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(reply)
    }

    fn authenticate(
        &mut self,
        mode: SmtpMode,
        credentials: &SmtpCredentials,
        current: &dyn Fn() -> Result<(), &'static str>,
    ) -> io::Result<()> {
        let capabilities = self.hello()?;
        current().map_err(|_| io::ErrorKind::Interrupted)?;
        match mode {
            SmtpMode::ImplicitTlsLogin if capabilities.login => {
                self.command(b"AUTH LOGIN\r\n", 334)?;
                self.secret(credentials.mailbox.as_str().as_bytes(), 334)?;
                self.secret(credentials.authorization.as_bytes(), 235)
            }
            SmtpMode::StartTlsOAuth2 if capabilities.xoauth2 => {
                let mailbox = credentials.mailbox.as_str();
                let token = credentials.authorization.as_str();
                let mut sasl =
                    Zeroizing::new(String::with_capacity(20 + mailbox.len() + token.len()));
                write!(&mut *sasl, "user={mailbox}\x01auth=Bearer {token}\x01\x01")
                    .map_err(io::Error::other)?;
                let prefix = "AUTH XOAUTH2 ";
                let mut command = Zeroizing::new(String::with_capacity(
                    prefix.len() + BASE64.encode_len(sasl.len()) + 2,
                ));
                command.push_str(prefix);
                BASE64.encode_append(sasl.as_bytes(), &mut command);
                command.push_str("\r\n");
                self.command(command.as_bytes(), 235)
            }
            _ => Err(io::ErrorKind::PermissionDenied.into()),
        }
    }

    fn send(
        &mut self,
        mode: SmtpMode,
        credentials: &SmtpCredentials,
        mail: Option<&MailMessage<'_>>,
        control: &MailControl<'_>,
        current: &dyn Fn() -> Result<(), &'static str>,
    ) -> io::Result<()> {
        if matches!(mode, SmtpMode::ImplicitTlsLogin) {
            self.expect(220)?;
        }
        control.check().map_err(|_| io::ErrorKind::Interrupted)?;
        self.authenticate(mode, credentials, current)?;
        control.check().map_err(|_| io::ErrorKind::Interrupted)?;
        let mut command = Zeroizing::new(String::with_capacity(300));
        write!(
            &mut *command,
            "MAIL FROM:<{}>\r\n",
            credentials.mailbox.as_str()
        )
        .map_err(io::Error::other)?;
        self.command(command.as_bytes(), 250)?;
        let Some(mail) = mail else {
            return self.command(b"RSET\r\n", 250);
        };
        let wire = message(credentials, mail)?;
        command.zeroize();
        write!(&mut *command, "RCPT TO:<{}>\r\n", mail.recipient()).map_err(io::Error::other)?;
        self.command(command.as_bytes(), 250)?;
        self.command(b"DATA\r\n", 354)?;
        control.check().map_err(|_| io::ErrorKind::Interrupted)?;
        self.uncertain = true;
        self.write(wire.as_bytes())?;
        match self.reply()?.code {
            250 => Ok(()),
            400..=599 => {
                self.uncertain = false;
                Err(io::ErrorKind::PermissionDenied.into())
            }
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

pub(super) fn start_tls(socket: &mut Socket<'_, '_>) -> io::Result<()> {
    let mut dialogue = Dialogue::new(socket);
    dialogue.expect(220)?;
    if !dialogue.hello()?.start_tls || dialogue.start != dialogue.end {
        return Err(io::ErrorKind::InvalidData.into());
    }
    dialogue.command(b"STARTTLS\r\n", 220)?;
    if dialogue.start != dialogue.end {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

pub(super) fn deliver(
    stream: Stream<'_, '_>,
    mode: SmtpMode,
    credentials: &SmtpCredentials,
    message: Option<MailMessage<'_>>,
    control: &MailControl<'_>,
    current: &dyn Fn() -> Result<(), &'static str>,
) -> Result<(), SubmissionError> {
    let mut dialogue = Dialogue::new(stream);
    let result = dialogue.send(mode, credentials, message.as_ref(), control, current);
    // End the owned TCP session on every outcome; no detached I/O remains.
    let closed = dialogue.stream.sock.tcp.shutdown(Shutdown::Both);
    let closed = closed.is_ok()
        || closed
            .as_ref()
            .is_err_and(|error| error.kind() == io::ErrorKind::NotConnected);
    match result {
        Ok(()) if closed => Ok(()),
        _ if dialogue.uncertain => Err(SubmissionError::Unknown),
        _ => Err(SubmissionError::NotSubmitted),
    }
}
