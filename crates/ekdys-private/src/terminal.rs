//! Foreground controlling-terminal I/O. Never read a secret from stdin or write
//! one to stdout/stderr. The terminal owner must independently save deliveries.
pub mod summary;

use nix::{
    errno::Errno,
    sys::termios::{self, InputFlags, LocalFlags, SetArg, SpecialCharacterIndices, Termios},
    sys::{
        select::{FD_SETSIZE, FdSet, select},
        time::{TimeVal, TimeValLike},
    },
    unistd::{getpgrp, read, tcgetpgrp, write},
};
use std::{
    fs::{File, OpenOptions},
    os::{
        fd::{AsFd, AsRawFd},
        unix::fs::OpenOptionsExt,
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub struct Console {
    file: File,
    original: Termios,
    private: Termios,
    restored: bool,
    started: Instant,
    deadline: Instant,
}
impl Console {
    pub fn open(budget: Duration) -> Result<Self, &'static str> {
        let started = Instant::now();
        let deadline = started
            .checked_add(budget)
            .filter(|_| !budget.is_zero())
            .ok_or("terminal_deadline")?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK | nix::libc::O_CLOEXEC)
            .open("/dev/tty")
            .map_err(|_| "private_terminal_required")?;
        Self::from_file(file, started, deadline)
    }
    fn from_file(file: File, started: Instant, deadline: Instant) -> Result<Self, &'static str> {
        if file.as_raw_fd() < 0 || file.as_raw_fd() as usize >= FD_SETSIZE {
            return Err("terminal_io");
        }
        if tcgetpgrp(&file).ok() != Some(getpgrp()) {
            return Err("terminal_foreground_required");
        }
        // Flushing queued input also clears Darwin's transient PENDIN bit.
        // Snapshot the modes after that flush so we never try to restore
        // pending reprocessing for input we intentionally discarded.
        termios::tcflush(&file, termios::FlushArg::TCIFLUSH).map_err(|_| "terminal_io")?;
        let original = termios::tcgetattr(&file).map_err(|_| "terminal_io")?;
        let mut private = original.clone();
        private.local_flags.remove(
            LocalFlags::ECHO
                | LocalFlags::ECHONL
                | LocalFlags::ICANON
                | LocalFlags::ISIG
                | LocalFlags::IEXTEN,
        );
        private
            .input_flags
            .remove(InputFlags::IXON | InputFlags::ICRNL | InputFlags::INLCR | InputFlags::IGNCR);
        private.control_chars[SpecialCharacterIndices::VMIN as usize] = 1;
        private.control_chars[SpecialCharacterIndices::VTIME as usize] = 0;
        let mut console = Self {
            file,
            original,
            private: private.clone(),
            restored: false,
            started,
            deadline,
        };
        // Construct the restoration guard before changing the mode. Read back
        // the actual state; a refused/no-op change must not accept a secret.
        termios::tcsetattr(&console.file, SetArg::TCSANOW, &private).map_err(|_| "terminal_io")?;
        let observed = termios::tcgetattr(&console.file).map_err(|_| "terminal_io")?;
        if !same_mode(&observed, &private) {
            let _ = console.restore();
            return Err("terminal_io");
        }
        // nix synchronizes its internal libc representation during tcsetattr;
        // retain the read-back state, rather than a clone made before that sync.
        console.private = observed;
        Ok(console)
    }
    pub fn started(&self) -> Instant {
        self.started
    }
    pub fn deadline(&self) -> Instant {
        self.deadline
    }
    pub fn check(&self) -> Result<(), &'static str> {
        if Instant::now() >= self.deadline {
            return Err("terminal_deadline");
        }
        if !same_mode(
            &termios::tcgetattr(&self.file).map_err(|_| "terminal_io")?,
            &self.private,
        ) {
            return Err("terminal_mode_changed");
        }
        if tcgetpgrp(&self.file).ok() != Some(getpgrp()) {
            return Err("terminal_foreground_required");
        }
        Ok(())
    }
    fn wait_until(&self, event: WaitEvent, deadline: Instant) -> Result<(), &'static str> {
        let deadline = deadline.min(self.deadline);
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
                .ok_or("terminal_deadline")?;
            self.check()?;
            // Darwin's /dev/tty alias returns POLLNVAL to poll despite valid
            // terminal I/O. select supports this descriptor on Darwin/Linux.
            let mut fds = FdSet::new();
            fds.insert(self.file.as_fd());
            let millis = i64::try_from(remaining.as_millis().saturating_add(1))
                .map_err(|_| "terminal_deadline")?;
            let mut timeout = TimeVal::milliseconds(millis);
            let result = if event == WaitEvent::Read {
                select(None, Some(&mut fds), None, None, Some(&mut timeout))
            } else {
                select(None, None, Some(&mut fds), None, Some(&mut timeout))
            };
            match result {
                Err(Errno::EINTR) | Ok(0) => continue,
                Err(_) => return Err("terminal_io"),
                Ok(_) => {
                    if Instant::now() >= deadline {
                        return Err("terminal_deadline");
                    }
                    return self.check();
                }
            }
        }
    }
    pub fn show(&self, bytes: &[u8]) -> Result<(), &'static str> {
        self.show_until(bytes, self.deadline)
    }
    /// Preserve the caller's tighter operation budget during output backpressure.
    pub fn show_until(&self, bytes: &[u8], deadline: Instant) -> Result<(), &'static str> {
        let deadline = deadline.min(self.deadline);
        if Instant::now() >= deadline {
            return Err("terminal_deadline");
        }
        let mut remaining = bytes;
        while !remaining.is_empty() {
            self.wait_until(WaitEvent::Write, deadline)?;
            match write(&self.file, remaining) {
                Err(Errno::EINTR | Errno::EAGAIN) => continue,
                Err(_) | Ok(0) => return Err("terminal_io"),
                Ok(n) => remaining = &remaining[n..],
            }
        }
        self.check()?;
        if Instant::now() >= deadline {
            Err("terminal_deadline")
        } else {
            Ok(())
        }
    }
    pub fn line(&self, prompt: &str, limit: usize) -> Result<Zeroizing<String>, &'static str> {
        self.line_until(prompt, limit, self.deadline)
    }
    pub fn line_until(
        &self,
        prompt: &str,
        limit: usize,
        deadline: Instant,
    ) -> Result<Zeroizing<String>, &'static str> {
        self.read_line(prompt, limit, deadline, false)
    }

    /// Read a bounded UTF-8 document from the same foreground private terminal.
    pub fn utf8_line(&self, prompt: &str, limit: usize) -> Result<Zeroizing<String>, &'static str> {
        self.read_line(prompt, limit, self.deadline, true)
    }

    fn read_line(
        &self,
        prompt: &str,
        limit: usize,
        deadline: Instant,
        unicode: bool,
    ) -> Result<Zeroizing<String>, &'static str> {
        if Instant::now() >= deadline.min(self.deadline) {
            return Err("terminal_deadline");
        }
        self.check()?;
        // Queued/pasted answers cannot silently authorize the next question.
        termios::tcflush(&self.file, termios::FlushArg::TCIFLUSH).map_err(|_| "terminal_io")?;
        self.show_until(prompt.as_bytes(), deadline)?;
        let mut line = Zeroizing::new(Vec::with_capacity(limit));
        let mut byte = Zeroizing::new([0]);
        loop {
            self.wait_until(WaitEvent::Read, deadline)?;
            match read(&self.file, &mut *byte) {
                Err(Errno::EINTR | Errno::EAGAIN) => continue,
                Err(_) | Ok(0) => return Err("terminal_io"),
                Ok(_) => {}
            }
            match byte[0] {
                3 | 4 | 26 => return Err("terminal_cancelled"),
                b'\n' | b'\r' => {
                    self.show_until(b"\n", deadline)?;
                    return String::from_utf8(std::mem::take(&mut *line))
                        .map(Zeroizing::new)
                        .map_err(|error| {
                            drop(Zeroizing::new(error.into_bytes()));
                            "terminal_input_invalid"
                        });
                }
                8 | 127 => {
                    // Wipe a complete character, including a partially entered UTF-8 sequence.
                    while let Some(last) = line.last_mut() {
                        let continuation = *last & 0xc0 == 0x80;
                        *last = 0;
                        line.pop();
                        if !continuation {
                            break;
                        }
                    }
                }
                b if (b.is_ascii_graphic() || b == b' ' || (unicode && b >= 0x80))
                    && line.len() < limit =>
                {
                    line.push(b)
                }
                _ => return Err("terminal_input_invalid"),
            }
        }
    }
    pub fn confirm(&self, prompt: &str, expected: &str) -> Result<(), &'static str> {
        if self.line(prompt, expected.len())?.as_str() != expected {
            return Err("terminal_confirmation");
        }
        Ok(())
    }
    pub fn restore(&mut self) -> Result<(), &'static str> {
        if !self.restored {
            // TCSAFLUSH also drains output, which can indefinitely block on a
            // stalled terminal consumer. Restore immediately; discard only
            // queued input, never depend on consumer progress for cleanup.
            let flushed = termios::tcflush(&self.file, termios::FlushArg::TCIFLUSH)
                .map_err(|_| "terminal_restore_flush_failed_operation_unknown");
            termios::tcsetattr(&self.file, SetArg::TCSANOW, &self.original)
                .map_err(|_| "terminal_restore_set_failed_operation_unknown")?;
            // Darwin sets PENDIN when returning to canonical mode, even with
            // an empty raw queue. Flush AFTER the mode transition as well:
            // clear pending input/reprocessing, then verify every mode field.
            termios::tcflush(&self.file, termios::FlushArg::TCIFLUSH)
                .map_err(|_| "terminal_restore_flush_failed_operation_unknown")?;
            if !same_mode(
                &termios::tcgetattr(&self.file)
                    .map_err(|_| "terminal_restore_read_failed_operation_unknown")?,
                &self.original,
            ) {
                return Err("terminal_restore_mode_failed_operation_unknown");
            }
            self.restored = true;
            flushed?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WaitEvent {
    Read,
    Write,
}

// Compare the actual API fields, including speeds and the Linux discipline.
// nix also stores a synchronized libc snapshot internally: its derived equality
// includes that cache, whose pre/post tcsetattr representation can differ even
// when the kernel exposes precisely the same terminal mode.
fn same_mode(left: &Termios, right: &Termios) -> bool {
    let common = left.input_flags == right.input_flags
        && left.output_flags == right.output_flags
        && left.control_flags == right.control_flags
        && left.local_flags == right.local_flags
        && left.control_chars == right.control_chars
        && termios::cfgetispeed(left) == termios::cfgetispeed(right)
        && termios::cfgetospeed(left) == termios::cfgetospeed(right);
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "haiku"))]
    {
        common && left.line_discipline == right.line_discipline
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "haiku")))]
    {
        common
    }
}
impl Drop for Console {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expired_child_budget_rejects_before_terminal_io_without_refreshing_parent() {
        let pair = nix::pty::openpty(None, None).unwrap();
        let file = File::from(pair.slave);
        let original = termios::tcgetattr(&file).unwrap();
        let started = Instant::now();
        let parent = started + Duration::from_secs(30);
        // No tty mode was changed, and no controlling-terminal privileges are
        // needed: expiration must be checked before any read/write/mode check.
        let console = Console {
            file,
            original: original.clone(),
            private: original,
            restored: true,
            started,
            deadline: parent,
        };
        assert_eq!(
            console.show_until(b"must not be delivered", started),
            Err("terminal_deadline")
        );
        assert_eq!(console.show_until(b"", started), Err("terminal_deadline"));
        assert_eq!(
            console.line_until("must not be prompted", 8, started).err(),
            Some("terminal_deadline")
        );
        assert_eq!(console.deadline(), parent);
        use nix::fcntl::{FcntlArg, OFlag, fcntl};
        fcntl(&pair.master, FcntlArg::F_SETFL(OFlag::O_NONBLOCK)).unwrap();
        let mut byte = [0; 1];
        assert_eq!(read(&pair.master, &mut byte), Err(Errno::EAGAIN));
    }
}
