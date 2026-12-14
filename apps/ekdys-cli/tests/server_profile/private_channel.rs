//! Private parent endpoints and bounded child cleanup for desktop CLI journeys.
use std::{
    io::{self, Read, Write},
    process::{Child, Output},
    thread,
    time::{Duration, Instant},
};

#[cfg(unix)]
pub(super) fn channel(
    command: &mut std::process::Command,
) -> (impl Write + Send + use<>, impl Read + Send + use<>) {
    use std::os::{fd::OwnedFd, unix::net::UnixStream};
    let (caller, child) = UnixStream::pair().unwrap();
    caller
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    caller
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    command
        .stdin(OwnedFd::from(child))
        .stdout(std::process::Stdio::piped());
    (caller.try_clone().unwrap(), caller)
}

#[cfg(windows)]
pub(super) fn channel(
    command: &mut std::process::Command,
) -> (impl Write + Send + use<>, impl Read + Send + use<>) {
    let (input, writer) = ekdys_private::inherited_pipes::input_pipe().unwrap();
    let (output, reader) = ekdys_private::inherited_pipes::output_pipe().unwrap();
    command.stdin(input).stdout(output);
    (writer, reader)
}

pub(super) fn finish(mut child: Child) -> Output {
    let deadline = Instant::now() + Duration::from_secs(10);
    let error = loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().unwrap(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(None) => break io::Error::from(io::ErrorKind::TimedOut),
            Err(error) => break error,
        }
    };
    let _ = child.kill();
    child.wait().unwrap();
    panic!("CLI child: {error}");
}
