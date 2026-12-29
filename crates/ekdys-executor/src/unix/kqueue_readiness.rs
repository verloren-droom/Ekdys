//! One invocation's socket and direct-child wakeups. No authority or reaping here.
use super::Child;
use crate::ExecutorError;
use nix::{
    errno::Errno,
    fcntl::{FcntlArg, FdFlag, fcntl},
    sys::{
        event::{EvFlags, EventFilter, FilterFlag, KEvent, Kqueue},
        time::TimeSpec,
    },
};
use std::{
    os::{fd::AsRawFd, unix::net::UnixStream},
    time::Duration,
};

pub(super) struct Readiness {
    queue: Kqueue,
    pid: usize,
    process_registered: bool,
    read: bool,
    write: bool,
    dirty: bool,
}
impl Readiness {
    // Darwin queues are not inherited across fork; other callers hold the
    // descriptor-setup admission. Every queue also verifies CLOEXEC.
    pub(super) fn new(child: &mut Child) -> Result<Self, ExecutorError> {
        Self::new_with_registration(child, |queue, event| {
            queue
                .kevent(
                    &[event],
                    &mut [],
                    Some(*TimeSpec::from(Duration::ZERO).as_ref()),
                )
                .map(|_| ())
        })
    }

    fn new_with_registration(
        child: &mut Child,
        register: impl FnOnce(&Kqueue, KEvent) -> Result<(), Errno>,
    ) -> Result<Self, ExecutorError> {
        let pid = child.id() as usize;
        let live = child
            .try_wait()
            .map_err(|_| ExecutorError::Transport)?
            .is_none();
        let mut queue = private_queue()?;
        let mut process_registered = false;
        if live {
            let event = KEvent::new(
                pid,
                EventFilter::EVFILT_PROC,
                EvFlags::EV_ADD | EvFlags::EV_ONESHOT,
                FilterFlag::NOTE_EXIT,
                0,
                0,
            );
            match register(&queue, event) {
                Ok(()) => process_registered = true,
                Err(Errno::ESRCH | Errno::EINTR) => {
                    // Interrupted registration may already have installed its
                    // event. Discard the whole queue, never retry the process.
                    drop(queue);
                    queue = private_queue()?;
                }
                Err(_) => return Err(ExecutorError::Transport),
            }
        }
        Ok(Self {
            queue,
            pid,
            process_registered,
            read: false,
            write: false,
            dirty: false,
        })
    }

    /// Level-triggered hints only. Keep EOF, exit status and final checks in the
    /// exchange owner. Disable obsolete interests once, without event churn on
    /// each one-ms control turn; a fractional final turn still observes the FD.
    pub(super) fn wait(
        &mut self,
        socket: Option<&UnixStream>,
        write: bool,
        read: bool,
        timeout: Duration,
    ) -> Result<bool, ExecutorError> {
        self.wait_with(
            socket,
            write,
            read,
            timeout,
            |queue, changes, events, timeout| {
                queue.kevent(changes, events, Some(*TimeSpec::from(timeout).as_ref()))
            },
        )
    }

    fn wait_with(
        &mut self,
        socket: Option<&UnixStream>,
        write: bool,
        read: bool,
        timeout: Duration,
        wait: impl FnOnce(&Kqueue, &[KEvent], &mut [KEvent], Duration) -> Result<usize, Errno>,
    ) -> Result<bool, ExecutorError> {
        let empty = KEvent::new(
            0,
            EventFilter::EVFILT_READ,
            EvFlags::empty(),
            FilterFlag::empty(),
            0,
            0,
        );
        let mut changes = [empty; 2];
        let mut count = 0;
        // Closing our socket automatically removes its filters. Never use
        // its old descriptor while waiting for the direct child to exit.
        let descriptor = socket.map(|s| s.as_raw_fd() as usize);
        if let Some(fd) = descriptor {
            for (previous, required, filter) in [
                (self.read, read, EventFilter::EVFILT_READ),
                (self.write, write, EventFilter::EVFILT_WRITE),
            ] {
                if self.dirty || previous != required {
                    changes[count] = KEvent::new(
                        fd,
                        filter,
                        if required {
                            EvFlags::EV_ADD | EvFlags::EV_ENABLE
                        } else {
                            EvFlags::EV_ADD | EvFlags::EV_DISABLE
                        },
                        FilterFlag::empty(),
                        0,
                        0,
                    );
                    count += 1;
                }
            }
        }
        let mut events = [empty; 3];
        // EINTR can occur after any subset of the changes. Reassert BOTH
        // current interests next turn, even if the owner observed EOF or
        // finished writing in the meantime; the last confirmed state is stale.
        self.dirty = true;
        let outcome = wait(&self.queue, &changes[..count], &mut events, timeout);
        let ready = match outcome {
            Ok(ready) => ready,
            Err(Errno::EINTR) => return Ok(false),
            Err(_) => return Err(ExecutorError::Transport),
        };
        self.dirty = false;
        self.read = read;
        self.write = write;
        for event in &events[..ready] {
            if event.flags().contains(EvFlags::EV_ERROR) {
                return Err(ExecutorError::Transport);
            }
            match event.filter() {
                Ok(EventFilter::EVFILT_PROC)
                    if self.process_registered
                        && event.ident() == self.pid
                        && event.fflags().contains(FilterFlag::NOTE_EXIT) =>
                {
                    self.process_registered = false;
                }
                Ok(EventFilter::EVFILT_READ) if read && Some(event.ident()) == descriptor => {}
                Ok(EventFilter::EVFILT_WRITE) if write && Some(event.ident()) == descriptor => {}
                _ => return Err(ExecutorError::Transport),
            }
        }
        Ok(ready != 0)
    }
}

fn private_queue() -> Result<Kqueue, ExecutorError> {
    let queue = Kqueue::new().map_err(|_| ExecutorError::Transport)?;
    fcntl(&queue, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC)).map_err(|_| ExecutorError::Transport)?;
    let flags = fcntl(&queue, FcntlArg::F_GETFD).map_err(|_| ExecutorError::Transport)?;
    if !FdFlag::from_bits_retain(flags).contains(FdFlag::FD_CLOEXEC) {
        return Err(ExecutorError::Transport);
    }
    Ok(queue)
}

#[cfg(test)]
mod tests;
