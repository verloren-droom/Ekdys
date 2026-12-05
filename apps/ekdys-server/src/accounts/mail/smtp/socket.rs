//! The SMTP connection owns both socket timeout caches and the original control.
use super::super::MailControl;
use std::{
    io::{self, Read, Write},
    net::TcpStream,
    time::{Duration, Instant},
};

pub(super) struct Socket<'a, 'b> {
    pub(super) tcp: TcpStream,
    control: &'a MailControl<'b>,
    read_timeout: Option<Duration>,
    write_timeout: Option<Duration>,
}
impl<'a, 'b> Socket<'a, 'b> {
    pub(super) fn new(tcp: TcpStream, control: &'a MailControl<'b>) -> Self {
        Self {
            tcp,
            control,
            read_timeout: None,
            write_timeout: None,
        }
    }
    fn transfer<T>(
        &mut self,
        write: bool,
        mut operation: impl FnMut(&mut TcpStream) -> io::Result<T>,
    ) -> io::Result<T> {
        loop {
            self.control
                .check()
                .map_err(|_| io::Error::other("mail_control_ended"))?;
            let timeout = self
                .control
                .deadline()
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
                .ok_or(io::ErrorKind::TimedOut)?
                .min(Duration::from_millis(50));
            let cached = if write {
                &mut self.write_timeout
            } else {
                &mut self.read_timeout
            };
            if *cached != Some(timeout) {
                if write {
                    self.tcp.set_write_timeout(Some(timeout))?;
                } else {
                    self.tcp.set_read_timeout(Some(timeout))?;
                }
                *cached = Some(timeout);
            }
            match operation(&mut self.tcp) {
                Err(error)
                    if matches!(
                        error.kind(),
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
impl Read for Socket<'_, '_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.transfer(false, |s| s.read(out))
    }
}
impl Write for Socket<'_, '_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.transfer(true, |s| s.write(bytes))
    }
    fn flush(&mut self) -> io::Result<()> {
        self.control
            .check()
            .map_err(|_| io::Error::other("mail_control_ended"))
    }
}
