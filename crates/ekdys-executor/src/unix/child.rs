//! Own exactly one direct child, including its cached terminal wait status.

use nix::{
    errno::Errno,
    sys::wait::{WaitPidFlag, WaitStatus, waitpid},
    unistd::Pid,
};
use std::io;

#[derive(Debug, Clone, Copy)]
pub(super) struct Status(WaitStatus);

impl Status {
    pub(super) fn code(self) -> Option<i32> {
        match self.0 {
            WaitStatus::Exited(_, code) => Some(code),
            _ => None,
        }
    }

    pub(super) fn success(self) -> bool {
        self.code() == Some(0)
    }
}

pub(super) struct Child {
    pid: Pid,
    terminal: Option<WaitStatus>,
    // ECHILD removes ownership. Never signal this numeric PID afterward.
    owned: bool,
}

#[cfg(any(
    not(any(
        target_os = "macos",
        all(target_os = "linux", any(target_env = "gnu", target_env = "musl"))
    )),
    test
))]
impl From<std::process::Child> for Child {
    fn from(child: std::process::Child) -> Self {
        Self::standard(child)
    }
}

impl Child {
    #[cfg(any(
        not(any(
            target_os = "macos",
            all(target_os = "linux", any(target_env = "gnu", target_env = "musl"))
        )),
        test
    ))]
    pub(super) fn standard(child: std::process::Child) -> Self {
        let pid = Pid::from_raw(child.id() as i32);
        // std Child's Drop neither waits nor kills. Transfer the only wait/kill
        // authority before exposing the shared Unix owner to any caller.
        drop(child);
        Self::direct(pid)
    }

    pub(super) fn direct(pid: Pid) -> Self {
        Self {
            pid,
            terminal: None,
            owned: true,
        }
    }

    #[cfg(any(
        test,
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "netbsd",
        target_os = "openbsd"
    ))]
    pub(super) fn id(&self) -> u32 {
        self.pid.as_raw() as u32
    }

    pub(super) fn try_wait(&mut self) -> io::Result<Option<Status>> {
        self.wait_status(true)
    }

    pub(super) fn wait(&mut self) -> io::Result<Status> {
        self.wait_status(false)?
            .ok_or_else(|| io::Error::other("nonterminal child wait"))
    }

    fn wait_status(&mut self, nonblocking: bool) -> io::Result<Option<Status>> {
        if let Some(status) = self.terminal {
            return Ok(Some(Status(status)));
        }
        if !self.owned {
            return Err(io::Error::from_raw_os_error(Errno::ECHILD as i32));
        }
        loop {
            match waitpid(self.pid, nonblocking.then_some(WaitPidFlag::WNOHANG)) {
                Ok(status @ (WaitStatus::Exited(_, _) | WaitStatus::Signaled(_, _, _))) => {
                    self.terminal = Some(status);
                    self.owned = false;
                    return Ok(Some(Status(status)));
                }
                Ok(WaitStatus::StillAlive) => return Ok(None),
                Ok(_) if nonblocking => return Ok(None),
                Ok(_) | Err(Errno::EINTR) => continue,
                Err(error) => {
                    if error == Errno::ECHILD {
                        self.owned = false;
                    }
                    return Err(io::Error::from_raw_os_error(error as i32));
                }
            }
        }
    }

    pub(super) fn kill(&mut self) -> io::Result<()> {
        use nix::sys::signal::{Signal, kill};
        if self.terminal.is_some() {
            return Ok(());
        }
        if !self.owned {
            return Err(io::Error::from_raw_os_error(Errno::ECHILD as i32));
        }
        kill(self.pid, Signal::SIGKILL).map_err(|error| io::Error::from_raw_os_error(error as i32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nix::{
        errno::Errno,
        sys::{signal::Signal, wait::WaitStatus},
        unistd::Pid,
    };
    use std::process::{Command, Stdio};

    #[test]
    fn externally_reaped_child_cannot_be_signalled_again() {
        let child = Command::new(if cfg!(target_os = "macos") {
            "/usr/bin/true"
        } else {
            "/bin/true"
        })
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
        let pid = Pid::from_raw(child.id() as i32);
        let mut owner = Child::standard(child);
        assert_eq!(owner.id(), pid.as_raw() as u32);
        assert!(matches!(
            waitpid(pid, None).unwrap(),
            WaitStatus::Exited(_, 0)
        ));
        assert_eq!(
            owner.try_wait().unwrap_err().raw_os_error(),
            Some(Errno::ECHILD as i32)
        );
        assert_eq!(
            owner.kill().unwrap_err().raw_os_error(),
            Some(Errno::ECHILD as i32)
        );
        assert_eq!(
            owner.wait().unwrap_err().raw_os_error(),
            Some(Errno::ECHILD as i32)
        );
        assert_eq!(owner.id(), pid.as_raw() as u32);
    }

    #[test]
    fn terminal_status_is_cached_and_lost_ownership_cannot_signal_a_pid() {
        for signalled in [false, true] {
            let mut command = Command::new("/bin/sleep");
            command.arg(if signalled { "10" } else { "0" });
            let child = command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let pid = Pid::from_raw(child.id() as i32);
            // std Child's Drop does not reap or signal. Transfer sole wait/kill
            // ownership before exercising the production direct-PID owner.
            drop(child);
            let mut child = Child::direct(pid);
            if signalled {
                child.kill().unwrap();
            }
            for status in [
                child.wait().unwrap(),
                child.try_wait().unwrap().unwrap(),
                child.wait().unwrap(),
            ] {
                if signalled {
                    assert!(
                        matches!(status, Status(WaitStatus::Signaled(observed, Signal::SIGKILL, _)) if observed == pid)
                    );
                    assert!(!status.success());
                    assert_eq!(status.code(), None);
                } else {
                    assert!(status.success());
                    assert_eq!(status.code(), Some(0));
                }
            }
            // A cached terminal owner never sends a signal, even after reaping.
            child.kill().unwrap();
            let mut lost = Child::direct(pid);
            assert_eq!(
                lost.try_wait().unwrap_err().raw_os_error(),
                Some(Errno::ECHILD as i32)
            );
            assert_eq!(
                lost.kill().unwrap_err().raw_os_error(),
                Some(Errno::ECHILD as i32)
            );
            assert_eq!(
                lost.wait().unwrap_err().raw_os_error(),
                Some(Errno::ECHILD as i32)
            );
        }
    }
}
