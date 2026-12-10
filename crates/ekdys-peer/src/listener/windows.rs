use super::Listener;
use crate::{Control, tcp};
use mio::{Events, Interest, Poll, Token};
use std::{io, time::Instant};

/// One queue per listener, reused for standalone accepts and the admission pool.
pub(crate) struct Readiness {
    pub(crate) poll: Poll,
    events: Events,
    listening: bool,
}
impl Readiness {
    pub(super) fn new(socket: &mut tcp::Listener) -> io::Result<Self> {
        let poll = Poll::new()?;
        poll.registry()
            .register(socket, Token(0), Interest::READABLE)?;
        Ok(Self {
            poll,
            events: Events::with_capacity(crate::Service::MAX_PENDING + 1),
            listening: true,
        })
    }

    pub(crate) fn set_listening(
        &mut self,
        socket: &mut tcp::Listener,
        enabled: bool,
        rearm: bool,
    ) -> io::Result<()> {
        if self.listening != enabled {
            if enabled {
                self.poll
                    .registry()
                    .register(socket, Token(0), Interest::READABLE)?;
            } else {
                self.poll.registry().deregister(socket)?;
            }
            self.listening = enabled;
        } else if enabled && rearm {
            self.poll
                .registry()
                .reregister(socket, Token(0), Interest::READABLE)?;
        }
        Ok(())
    }

    pub(crate) fn wait(
        &mut self,
        deadline: Instant,
        control: &Control<'_>,
    ) -> Result<(), &'static str> {
        control.check()?;
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .min(tcp::CANCEL_REVIEW_INTERVAL);
        let result = self.poll.poll(&mut self.events, Some(timeout));
        control.check()?;
        match result {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(()),
            Err(_) => Err("peer_listen_failed"),
        }
    }
}

pub(super) fn wait(listener: &Listener, control: &Control<'_>) -> Result<(), &'static str> {
    listener
        .readiness
        .lock()
        .map_err(|_| "peer_listen_failed")?
        .wait(control.deadline(), control)
}
