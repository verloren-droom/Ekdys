//! Linux direct-child exit notification; Child retains all wait/kill authority.

use super::Child;
use crate::ExecutorError;
use nix::{
    errno::Errno,
    poll::{PollFd, PollFlags, ppoll},
    sys::{pidfd::pidfd_open, time::TimeSpec},
    unistd::Pid,
};
use std::{
    os::fd::{AsFd, OwnedFd},
    time::Duration,
};

pub(super) struct ExitReadiness(Option<OwnedFd>);

impl ExitReadiness {
    pub(super) fn new(child: &mut Child) -> Result<Self, ExecutorError> {
        if child
            .try_wait()
            .map_err(|_| ExecutorError::Transport)?
            .is_some()
        {
            return Ok(Self(None));
        }
        // The unreaped direct child retains its PID. This descriptor only
        // wakes the existing owner; it never authorizes delivery or signalling.
        pidfd_open(Pid::from_raw(child.id() as i32))
            .map(|descriptor| Self(Some(descriptor)))
            .map_err(|_| ExecutorError::Transport)
    }

    pub(super) fn wait(&self, timeout: Duration) -> Result<bool, ExecutorError> {
        let Some(descriptor) = &self.0 else {
            return Ok(false);
        };
        let mut events = [PollFd::new(descriptor.as_fd(), PollFlags::POLLIN)];
        match ppoll(&mut events, Some(TimeSpec::from(timeout)), None) {
            Ok(0) | Err(Errno::EINTR) => Ok(false),
            Ok(_) => {
                let flags = events[0].revents().ok_or(ExecutorError::Transport)?;
                if flags.intersects(PollFlags::POLLNVAL | PollFlags::POLLERR) {
                    return Err(ExecutorError::Transport);
                }
                // HUP is advisory too: only Child's original waitpid can
                // establish a valid exit status or report lost ownership.
                Ok(flags.intersects(PollFlags::POLLIN | PollFlags::POLLHUP))
            }
            Err(_) => Err(ExecutorError::Transport),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nix::fcntl::{FcntlArg, FdFlag, fcntl};
    use std::{
        process::{Command, Stdio},
        time::Instant,
    };

    struct OwnedChild(Child);
    impl Drop for OwnedChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn exit_wakes_the_waiter_without_reaping_and_preserves_normal_or_signal_status() {
        for signal in [false, true] {
            let mut process = Command::new("/bin/cat")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let input = process.stdin.take();
            let mut child = OwnedChild(process.into());
            let notification = ExitReadiness::new(&mut child.0).unwrap();
            let flags = fcntl(notification.0.as_ref().unwrap(), FcntlArg::F_GETFD).unwrap();
            assert!(FdFlag::from_bits_retain(flags).contains(FdFlag::FD_CLOEXEC));
            assert!(!notification.wait(Duration::ZERO).unwrap());
            assert!(child.0.try_wait().unwrap().is_none());
            if signal {
                child.0.kill().unwrap();
            }
            drop(input);
            let deadline = Instant::now() + Duration::from_secs(1);
            assert!(notification.wait(Duration::from_secs(1)).unwrap());
            assert!(
                Instant::now() < deadline,
                "exit readiness slept until timeout"
            );
            assert_eq!(child.0.wait().unwrap().success(), !signal);
            drop(notification);
            // A reaped child keeps the original cached status and needs no FD.
            let finished = ExitReadiness::new(&mut child.0).unwrap();
            assert!(finished.0.is_none());
            assert!(!finished.wait(Duration::from_secs(1)).unwrap());
            assert_eq!(child.0.try_wait().unwrap().unwrap().success(), !signal);
        }
    }

    #[test]
    fn invalid_process_descriptor_open_is_an_error_without_an_owned_descriptor() {
        assert!(pidfd_open(Pid::from_raw(-1)).is_err());
    }
}
