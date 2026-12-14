//! The supervisor owns one direct server child and its bounded private streams.
use crate::process_name::Role as ProcessRole;
use ekdys_executor::with_launch;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use std::{
    ffi::OsString,
    io::{Read, Write},
    net::Shutdown,
    os::fd::{AsFd, OwnedFd},
    os::unix::net::UnixStream,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

mod resources;
use resources::Resources;

// Only the supervisor endpoint is nonblocking. The child owns its standard stream.
fn child_stream() -> std::io::Result<(UnixStream, Stdio)> {
    let (parent, child) = UnixStream::pair()?;
    parent.set_nonblocking(true)?;
    Ok((parent, Stdio::from(OwnedFd::from(child))))
}

pub(super) struct Process {
    pub(super) accounts: Option<ekdys_server::accounts::users::UserInspection>,
    child: Option<Child>,
    input: Option<UnixStream>,
    output: UnixStream,
    diagnostic: UnixStream,
    buffered: Zeroizing<Vec<u8>>,
    eof: bool,
    resources: Resources,
    registration_instance: Option<[u8; 32]>,
}

pub(super) struct StopReceipts {
    pub(super) account: Option<serde_json::Value>,
    pub(super) control: Option<serde_json::Value>,
}
impl Process {
    pub fn spawn(
        args: &[OsString],
        deadline: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        let executable = std::env::current_exe().map_err(|_| "management_spawn_failed")?;
        Self::spawn_at(&executable, args, deadline, check)
    }

    pub fn spawn_at(
        executable: &Path,
        args: &[OsString],
        deadline: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        check()?;
        let live = || {
            if Instant::now() < deadline {
                Ok(())
            } else {
                Err("management_deadline")
            }
        };
        // Network/current checks must stay outside the descriptor launch gate.
        // A new child receives no secret input until the post-launch check.
        let mut owner = with_launch(Some(deadline), live, "management_spawn_failed", || {
            let (input, reader) = child_stream().map_err(|_| "management_spawn_failed")?;
            let (output, writer) = child_stream().map_err(|_| "management_spawn_failed")?;
            let (diagnostic, errors) = child_stream().map_err(|_| "management_spawn_failed")?;
            let mut command = Command::new(executable);
            ProcessRole::mark_child(&mut command);
            command
                .args(args)
                .stdin(reader)
                .stdout(writer)
                .stderr(errors);
            live()?;
            let child = command.spawn().map_err(|_| "management_spawn_failed")?;
            drop(command);
            Ok(Self {
                accounts: None,
                child: Some(child),
                input: Some(input),
                output,
                diagnostic,
                buffered: Zeroizing::new(Vec::new()),
                eof: false,
                resources: Resources::new(),
                registration_instance: None,
            })
        })?;
        if let Err(error) = live().and_then(|()| check()) {
            owner.cleanup()?;
            return Err(error);
        }
        ProcessRole::Manager.set();
        Ok(owner)
    }

    fn check(
        &mut self,
        deadline: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        check()?;
        if Instant::now() >= deadline {
            return Err("management_deadline");
        }
        // Child diagnostics are never forwarded as an arbitrary remote result.
        let mut byte = Zeroizing::new([0; 1]);
        match self.diagnostic.read(&mut *byte) {
            Ok(0) => (),
            Ok(_) => return Err("management_service_failed"),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) => {}
            Err(_) => return Err("management_process_io"),
        }
        Ok(())
    }
    pub fn write(
        &mut self,
        mut bytes: &[u8],
        deadline: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        if bytes.len() > ekdys_server::current::files::MAX_MANIFEST_BYTES {
            return Err("management_input_limit");
        }
        while !bytes.is_empty() {
            self.check(deadline, check)?;
            let input = self.input.as_mut().ok_or("management_service_stopped")?;
            match input.write(bytes) {
                Ok(0) => return Err("management_process_io"),
                Ok(count) => bytes = &bytes[count..],
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    wait(input, PollFlags::POLLOUT, deadline)?
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => (),
                Err(_) => return Err("management_process_io"),
            }
        }
        self.check(deadline, check)
    }
    pub fn line(
        &mut self,
        deadline: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Option<Zeroizing<String>>, &'static str> {
        loop {
            self.check(deadline, check)?;
            if let Some(end) = self.buffered.iter().position(|b| *b == b'\n') {
                let line = std::str::from_utf8(&self.buffered[..end])
                    .map_err(|_| "management_output_invalid")?;
                let result = Zeroizing::new(line.to_owned());
                use zeroize::Zeroize;
                self.buffered[..=end].zeroize();
                self.buffered.drain(..=end);
                return Ok(Some(result));
            }
            if self.eof {
                return if self.buffered.is_empty() {
                    Ok(None)
                } else {
                    Err("management_output_invalid")
                };
            }
            let mut bytes = Zeroizing::new([0; 1024]);
            match self.output.read(&mut *bytes) {
                Ok(0) => self.eof = true,
                Ok(count) => {
                    if self.buffered.len() + count
                        > ekdys_server::current::files::MAX_MANIFEST_BYTES + 1024
                    {
                        return Err("management_output_limit");
                    }
                    self.buffered.extend_from_slice(&bytes[..count]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    wait(&self.output, PollFlags::POLLIN, deadline)?
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => (),
                Err(_) => return Err("management_process_io"),
            }
        }
    }
    pub fn running(&mut self) -> Result<(), &'static str> {
        match self
            .child
            .as_mut()
            .ok_or("management_service_stopped")?
            .try_wait()
        {
            Ok(None) => Ok(()),
            _ => Err("management_service_failed"),
        }
    }
    pub fn resources(&mut self, deadline: Instant) -> Option<resources::Usage> {
        // This is the owned child. Its PID cannot be reused before it is reaped.
        self.resources.sample(self.child.as_ref()?.id(), deadline)
    }
    pub fn expect_account_directory(&mut self, instance: [u8; 32]) {
        self.registration_instance = Some(instance);
    }

    pub fn stop(
        &mut self,
        deadline: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<StopReceipts, &'static str> {
        self.write(b"quit\n", deadline, check).map_err(|error| {
            if self.registration_instance.is_some() && error == "management_service_failed" {
                "account_directory_selection_unknown"
            } else {
                error
            }
        })?;
        self.input.take();
        let account = self
            .registration_instance
            .map(|instance| {
                let unknown = "account_directory_selection_unknown";
                let raw = self
                    .line(deadline, check)
                    .map_err(|_| unknown)?
                    .ok_or(unknown)?;
                let value = ekdys_core::parse_json(&raw).map_err(|_| unknown)?;
                let digest = |field: &str| {
                    value[field]
                        .as_str()
                        .and_then(ekdys_core::encoding::parse_hex::<32>)
                };
                if value.as_object().is_none_or(|fields| fields.len() != 4)
                    || value["state"] != "account-directory"
                    || digest("instance") != Some(instance)
                    || digest("recordHash").is_none_or(|hash| hash == [0; 32])
                    || !value["revision"].is_u64()
                {
                    return Err(unknown);
                }
                Ok(value)
            })
            .transpose()?;
        let control = self
            .line(deadline, check)?
            .map(|raw| {
                let value =
                    ekdys_core::parse_json(&raw).map_err(|_| "management_output_invalid")?;
                if value["state"] != "current-files" || self.line(deadline, check)?.is_some() {
                    return Err("management_output_invalid");
                }
                Ok(value)
            })
            .transpose()?;
        if account.is_some() && control.is_none() {
            return Err("account_directory_selection_unknown");
        }
        self.finish(deadline, check)?;
        Ok(StopReceipts { account, control })
    }
    pub fn finish(
        &mut self,
        deadline: Instant,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        loop {
            self.check(deadline, check)?;
            let status = self
                .child
                .as_mut()
                .ok_or("management_service_stopped")?
                .try_wait()
                .map_err(|_| "management_process_io")?;
            if let Some(status) = status {
                self.child.take();
                ProcessRole::Standalone.set();
                return if status.success() {
                    Ok(())
                } else {
                    Err("management_service_failed")
                };
            }
            // EOF is continuously readable; do not poll that descriptor here.
            poll(&mut [], PollTimeout::from(5u8)).map_err(|_| "management_process_io")?;
        }
    }
    pub fn end_input(&self) -> Result<(), &'static str> {
        // The child revalidates its peer before each publication input stage.
        // Deliver EOF without disconnecting the peer before the receipt.
        self.input
            .as_ref()
            .ok_or("management_service_stopped")?
            .shutdown(Shutdown::Write)
            .map_err(|_| "management_process_io")
    }
    pub fn cleanup(&mut self) -> Result<(), &'static str> {
        self.input.take();
        let Some(child) = self.child.as_mut() else {
            return Ok(());
        };
        match child.try_wait() {
            Ok(Some(_)) => (),
            _ => match child.kill() {
                Ok(()) => {
                    child.wait().map_err(|_| "management_cleanup_failed")?;
                }
                Err(_) => {
                    if !matches!(child.try_wait(), Ok(Some(_))) {
                        return Err("management_cleanup_failed");
                    }
                }
            },
        }
        self.child.take();
        ProcessRole::Standalone.set();
        Ok(())
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}
fn wait(fd: &impl AsFd, events: PollFlags, deadline: Instant) -> Result<(), &'static str> {
    let timeout = deadline
        .saturating_duration_since(Instant::now())
        .min(Duration::from_millis(25));
    let timeout =
        PollTimeout::try_from(timeout.as_millis().max(1)).map_err(|_| "management_deadline")?;
    match poll(&mut [PollFd::new(fd.as_fd(), events)], timeout) {
        Ok(_) | Err(nix::errno::Errno::EINTR) => Ok(()),
        Err(_) => Err("management_process_io"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ekdys_executor::local_channel::LocalChannel;

    #[test]
    fn publication_eof_keeps_the_peer_verifiable_until_the_receipt() {
        let (writer, reader) = UnixStream::pair().unwrap();
        let (output, diagnostic) = UnixStream::pair().unwrap();
        let mut process = Process {
            accounts: None,
            child: None,
            input: Some(writer),
            output,
            diagnostic,
            buffered: Zeroizing::new(Vec::new()),
            eof: false,
            resources: Resources::new(),
            registration_instance: None,
        };
        process
            .input
            .as_mut()
            .unwrap()
            .write_all(b"record")
            .unwrap();
        process.end_input().unwrap();

        // The child can begin either input stage after the supervisor sent EOF.
        let mut first = [0; 2];
        LocalChannel::new(reader.as_fd())
            .unwrap()
            .read_exact(&mut first)
            .unwrap();
        assert_eq!(&first, b"re");
        let mut remaining = Vec::new();
        LocalChannel::new(reader.as_fd())
            .unwrap()
            .read_to_end(&mut remaining)
            .unwrap();
        assert_eq!(remaining, b"cord");
    }
}
