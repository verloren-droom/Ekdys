//! The listener's private owner of all accepted connection threads.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    thread::JoinHandle,
};

pub(super) struct ConnectionThreads<'a> {
    shutdown: &'a AtomicBool,
    threads: Vec<JoinHandle<()>>,
}

impl<'a> ConnectionThreads<'a> {
    pub(super) fn new(shutdown: &'a AtomicBool) -> Self {
        Self {
            shutdown,
            threads: Vec::new(),
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.threads.len()
    }

    pub(super) fn push(&mut self, thread: JoinHandle<()>) {
        self.threads.push(thread);
    }

    pub(super) fn reap_finished(&mut self) -> Result<(), &'static str> {
        let mut i = 0;
        while i < self.threads.len() {
            if self.threads[i].is_finished() {
                if self.threads.swap_remove(i).join().is_err() {
                    self.shutdown.store(true, Ordering::Release);
                    return Err("network_owner_failed");
                }
            } else {
                i += 1;
            }
        }
        Ok(())
    }

    pub(super) fn finish(&mut self) -> Result<(), &'static str> {
        self.shutdown.store(true, Ordering::Release);
        let mut failed = false;
        for thread in self.threads.drain(..) {
            failed |= thread.join().is_err();
        }
        if failed {
            Err("network_owner_failed")
        } else {
            Ok(())
        }
    }
}

impl Drop for ConnectionThreads<'_> {
    fn drop(&mut self) {
        // Preserve listener unwinding while reclaiming every registered thread.
        // Normal shutdown reports failures through the explicit finish call.
        let _ = self.finish();
    }
}

#[cfg(test)]
mod tests;
