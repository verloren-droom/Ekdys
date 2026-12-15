use ekdys_cli::account_channel::Transport;
use ekdys_private::inherited_pipes::InheritedPipes;
use std::{
    io::{self, Read, Write},
    time::{Duration, Instant},
};

pub(in crate::terminal) struct LocalChannel<'a> {
    pipes: &'a InheritedPipes,
    pub(in crate::terminal) started: Instant,
    pub(in crate::terminal) deadline: Instant,
}

pub(in crate::terminal) fn with_channel<T>(
    _: bool,
    run: impl FnOnce(&mut LocalChannel<'_>) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let started = Instant::now();
    let pipes = InheritedPipes::stdio_private().map_err(|_| "local_channel_required")?;
    run(&mut LocalChannel {
        pipes: &pipes,
        started,
        deadline: started + Duration::from_secs(15),
    })
}

impl<'a> LocalChannel<'a> {
    pub(in crate::terminal) fn progress_writer(
        &self,
        deadline: Instant,
    ) -> impl Fn(&[u8]) -> io::Result<usize> + use<'a> {
        let pipes = self.pipes;
        move |bytes| {
            if !pipes.output_has_space(bytes.len()) {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            pipes.write(bytes, deadline)
        }
    }

    pub(in crate::terminal) fn idle_observer(&self) -> impl Fn() -> bool + use<'a> {
        let pipes = self.pipes;
        move || pipes.input_is_idle()
    }

    pub(in crate::terminal) fn peer_is_idle(&self) -> bool {
        self.pipes.input_is_idle()
    }
}

impl Transport for LocalChannel<'_> {
    fn started(&self) -> Instant {
        self.started
    }

    fn deadline(&self) -> Instant {
        self.deadline
    }

    fn set_deadline(&mut self, deadline: Instant) {
        self.deadline = deadline;
    }

    fn peer_is_idle(&self) -> bool {
        self.peer_is_idle()
    }
}

impl Read for LocalChannel<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        self.pipes.read(bytes, Some(self.deadline))
    }
}

impl Write for LocalChannel<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        self.pipes.write(bytes, self.deadline)
    }

    fn flush(&mut self) -> io::Result<()> {
        if Instant::now() >= self.deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }
}
