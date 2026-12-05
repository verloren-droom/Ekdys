//! Account-specific errors over the shared verified local byte channel.
use super::input_error;
use ekdys_executor::local_channel::LocalChannel;
use std::{
    io::{self, Read, Write},
    ops::{Deref, DerefMut},
    os::fd::BorrowedFd,
};
use zeroize::Zeroizing;

pub(super) struct Channel<'a>(LocalChannel<'a>);
impl<'a> Channel<'a> {
    pub(super) fn new(fd: BorrowedFd<'a>) -> Result<Self, &'static str> {
        Self::with_output(fd, fd)
    }
    pub(super) fn with_output(
        fd: BorrowedFd<'a>,
        output: BorrowedFd<'a>,
    ) -> Result<Self, &'static str> {
        LocalChannel::with_output(fd, output)
            .map(Self)
            .map_err(|code| match code {
                "local_channel_unsupported" => "account_channel_unsupported",
                "local_channel_io" => "account_channel_io",
                _ => "account_channel_required",
            })
    }
    pub(super) fn end_input(&mut self) -> Result<(), &'static str> {
        let mut extra = Zeroizing::new([0; 1]);
        if self.read(&mut *extra).map_err(input_error)? != 0 {
            return Err("account_input_invalid");
        }
        Ok(())
    }
}
impl<'a> Deref for Channel<'a> {
    type Target = LocalChannel<'a>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl DerefMut for Channel<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Read for Channel<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.0.read(out)
    }
}
impl Write for Channel<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
