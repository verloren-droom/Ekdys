//! Unix pipe admission and deadline-aware byte I/O.
use nix::{
    fcntl::{FcntlArg, OFlag, fcntl},
    poll::{PollFd, PollFlags, PollTimeout, poll},
    sys::stat::{SFlag, fstat},
};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::fd::AsFd,
    time::Instant,
};

pub(super) struct Pipes {
    input: File,
    output: File,
}

fn wait(fd: impl AsFd, writing: bool, deadline: Option<Instant>) -> Result<(), &'static str> {
    loop {
        let timeout = match deadline {
            Some(deadline) => {
                let remaining = deadline
                    .checked_duration_since(Instant::now())
                    .filter(|remaining| !remaining.is_zero())
                    .ok_or("gui_deadline_exceeded")?;
                let millis = remaining.as_millis()
                    + u128::from(!remaining.subsec_nanos().is_multiple_of(1_000_000));
                PollTimeout::try_from(millis).map_err(|_| "gui_deadline_exceeded")?
            }
            None => PollTimeout::NONE,
        };
        let mut fds = [PollFd::new(
            fd.as_fd(),
            if writing {
                PollFlags::POLLOUT
            } else {
                PollFlags::POLLIN
            },
        )];
        match poll(&mut fds, timeout) {
            Ok(0) => return Err("gui_deadline_exceeded"),
            Ok(_) => return Ok(()),
            Err(nix::errno::Errno::EINTR) => continue,
            Err(_) => return Err("gui_channel_failed"),
        }
    }
}

fn pipe_flags(file: &File, direction: OFlag) -> Result<OFlag, &'static str> {
    let stat = fstat(file).map_err(|_| "gui_private_pipes_required")?;
    if SFlag::from_bits_truncate(stat.st_mode) & SFlag::S_IFMT != SFlag::S_IFIFO {
        return Err("gui_private_pipes_required");
    }
    let flags =
        OFlag::from_bits_retain(fcntl(file, FcntlArg::F_GETFL).map_err(|_| "gui_channel_failed")?);
    if flags & OFlag::O_ACCMODE != direction {
        return Err("gui_private_pipes_required");
    }
    Ok(flags)
}

impl Pipes {
    pub(super) fn stdio() -> Result<Self, &'static str> {
        // File performs unbuffered I/O. Stdin's internal read-ahead buffer could
        // consume a body while polling the descriptor later waits for new data.
        let input = io::stdin()
            .as_fd()
            .try_clone_to_owned()
            .map(File::from)
            .map_err(|_| "gui_channel_failed")?;
        let output = io::stdout()
            .as_fd()
            .try_clone_to_owned()
            .map(File::from)
            .map_err(|_| "gui_channel_failed")?;
        Self::from_files(input, output)
    }

    fn from_files(input: File, output: File) -> Result<Self, &'static str> {
        let input_flags = pipe_flags(&input, OFlag::O_RDONLY)?;
        let output_flags = pipe_flags(&output, OFlag::O_WRONLY)?;
        for (file, flags) in [(&input, input_flags), (&output, output_flags)] {
            fcntl(file, FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK))
                .map_err(|_| "gui_channel_failed")?;
        }
        Ok(Self { input, output })
    }

    pub(super) fn read_prefix(
        &self,
        prefix: &mut [u8; 4],
        deadline: Option<Instant>,
    ) -> Result<usize, &'static str> {
        loop {
            wait(&self.input, false, deadline)?;
            match (&self.input).read(prefix) {
                Ok(count) => return Ok(count),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(_) => return Err("gui_channel_failed"),
            }
        }
    }

    pub(super) fn read(
        &self,
        bytes: &mut [u8],
        deadline: Option<Instant>,
    ) -> Result<bool, &'static str> {
        if deadline.is_none() && !bytes.is_empty() {
            wait(&self.input, false, None)?;
        }
        let mut read = 0;
        while read < bytes.len() {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Err("gui_deadline_exceeded");
            }
            match (&self.input).read(&mut bytes[read..]) {
                Ok(0) if read == 0 => return Ok(false),
                Ok(0) => return Err("gui_frame_truncated"),
                Ok(count) => read += count,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    wait(&self.input, false, deadline)?;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err("gui_channel_failed"),
            }
        }
        Ok(true)
    }

    /// Installation must abort before publication if the local owner closes.
    pub(super) fn input_is_idle(&self) -> bool {
        let mut fds = [PollFd::new(self.input.as_fd(), PollFlags::POLLIN)];
        matches!(poll(&mut fds, PollTimeout::ZERO), Ok(0))
    }

    pub(super) fn write(&self, bytes: &[u8], deadline: Instant) -> Result<(), &'static str> {
        let mut written = 0;
        while written < bytes.len() {
            if Instant::now() >= deadline {
                return Err("gui_deadline_exceeded");
            }
            match (&self.output).write(&bytes[written..]) {
                Ok(0) => return Err("gui_channel_failed"),
                Ok(count) => written += count,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    wait(&self.output, true, Some(deadline))?;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err("gui_channel_failed"),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nix::unistd::pipe;
    use std::time::Duration;

    fn pair() -> (Pipes, File, File) {
        let (input, parent_input) = pipe().unwrap();
        let (parent_output, output) = pipe().unwrap();
        let pipes = Pipes::from_files(File::from(input), File::from(output)).unwrap();
        (pipes, File::from(parent_input), File::from(parent_output))
    }

    #[test]
    fn input_and_output_must_have_the_expected_direction() {
        let (input, _) = pipe().unwrap();
        let (output, _) = pipe().unwrap();
        assert!(matches!(
            Pipes::from_files(File::from(input), File::from(output)),
            Err("gui_private_pipes_required")
        ));
        assert!(matches!(
            Pipes::from_files(
                File::open(std::env::current_exe().unwrap()).unwrap(),
                File::from(pipe().unwrap().1),
            ),
            Err("gui_private_pipes_required")
        ));
    }

    #[test]
    fn ready_input_output_and_disconnect_use_the_owned_endpoints() {
        let (pipes, mut input, mut output) = pair();
        assert!(pipes.input_is_idle());
        input.write_all(b"ready").unwrap();
        assert!(!pipes.input_is_idle());
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut bytes = [0; 5];
        assert!(pipes.read(&mut bytes, Some(deadline)).unwrap());
        assert_eq!(&bytes, b"ready");
        assert!(pipes.input_is_idle());
        pipes.write(&bytes, deadline).unwrap();
        output.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"ready");
        drop(input);
        assert!(!pipes.input_is_idle());
        assert!(!pipes.read(&mut bytes[..1], None).unwrap());
        drop(output);
        assert_eq!(pipes.write(b"x", deadline), Err("gui_channel_failed"));
    }

    #[test]
    fn an_idle_expiry_cannot_drop_or_restart_a_partial_prefix() {
        let (pipes, mut input, _output) = pair();
        let mut prefix = [0; 4];
        assert_eq!(
            pipes.read_prefix(&mut prefix, Some(Instant::now())),
            Err("gui_deadline_exceeded")
        );
        input.write_all(&[0, 0]).unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        assert_eq!(pipes.read_prefix(&mut prefix, Some(deadline)), Ok(2));
        input.write_all(&[1, 3, 9]).unwrap();
        assert_eq!(pipes.read(&mut prefix[2..], Some(deadline)), Ok(true));
        assert_eq!(u32::from_be_bytes(prefix), 259);
        let mut next = [0];
        assert_eq!(pipes.read(&mut next, Some(deadline)), Ok(true));
        assert_eq!(next, [9]);
    }

    #[test]
    fn partial_input_keeps_the_original_deadline() {
        let (pipes, mut input, _output) = pair();
        let writer = std::thread::spawn(move || {
            for _ in 0..20 {
                if input.write_all(b"x").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let mut bytes = [0; 32];
        let deadline = Instant::now() + Duration::from_millis(40);
        assert_eq!(
            pipes.read(&mut bytes, Some(deadline)),
            Err("gui_deadline_exceeded")
        );
        assert!(Instant::now() >= deadline);
        drop(pipes);
        writer.join().unwrap();
    }

    #[test]
    fn truncated_input_and_expired_deadlines_never_deliver_partial_data() {
        let (pipes, mut input, _output) = pair();
        input.write_all(b"x").unwrap();
        drop(input);
        let mut bytes = [0; 2];
        assert_eq!(
            pipes.read(&mut bytes, Some(Instant::now() + Duration::from_secs(1))),
            Err("gui_frame_truncated")
        );
        let expired = Instant::now() - Duration::from_millis(1);
        assert_eq!(
            pipes.read(&mut bytes, Some(expired)),
            Err("gui_deadline_exceeded")
        );
        assert_eq!(pipes.write(b"x", expired), Err("gui_deadline_exceeded"));
    }

    #[test]
    fn output_backpressure_expires_and_the_pipe_recovers_after_drain() {
        let (pipes, _input, mut output) = pair();
        let mut filled = 0;
        loop {
            match (&pipes.output).write(&[0; 4096]) {
                Ok(count) => {
                    assert!(count > 0);
                    filled += count;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                result => panic!("could not fill synthetic pipe: {result:?}"),
            }
        }
        let deadline = Instant::now() + Duration::from_millis(20);
        assert_eq!(pipes.write(b"x", deadline), Err("gui_deadline_exceeded"));
        assert!(Instant::now() >= deadline);
        let mut bytes = vec![0; filled];
        output.read_exact(&mut bytes).unwrap();
        pipes
            .write(b"x", Instant::now() + Duration::from_secs(1))
            .unwrap();
        let mut byte = [0];
        output.read_exact(&mut byte).unwrap();
        assert_eq!(&byte, b"x");
    }
}
