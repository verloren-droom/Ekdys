use super::*;
use mio::{Interest, Token};

#[derive(Default)]
pub(super) struct Registration {
    registered: bool,
    writing: bool,
    progressed: bool,
}
impl Registration {
    pub(super) fn progressed(&mut self) {
        self.progressed = true;
    }
}

pub(super) fn detach(listener: &Listener, pending: &mut Pending) -> Result<(), &'static str> {
    if pending.readiness.registered {
        let readiness = listener
            .readiness
            .lock()
            .map_err(|_| "peer_listen_failed")?;
        readiness
            .poll
            .registry()
            .deregister(pending.socket.as_mut().expect("pending socket"))
            .map_err(|_| "peer_listen_failed")?;
        pending.readiness.registered = false;
    }
    Ok(())
}

pub(super) fn wait(
    listener: &mut Listener,
    pending: &mut [Pending],
    accepting: bool,
    rearm_listener: bool,
    wakeup: Option<Instant>,
    control: &Control<'_>,
) -> Result<(), &'static str> {
    control.check()?;
    let readiness = listener
        .readiness
        .get_mut()
        .map_err(|_| "peer_listen_failed")?;
    readiness
        .set_listening(&mut listener.socket, accepting, rearm_listener)
        .map_err(|_| "peer_listen_failed")?;
    let mut deadline = wakeup.map_or(control.deadline(), |when| when.min(control.deadline()));
    for pending in pending {
        deadline = deadline.min(pending.deadline);
        let writing = pending
            .connection
            .as_ref()
            .expect("pending TLS")
            .wants_write();
        if pending.readiness.registered
            && !pending.readiness.progressed
            && pending.readiness.writing == writing
        {
            continue;
        }
        let interest = if writing {
            Interest::READABLE | Interest::WRITABLE
        } else {
            Interest::READABLE
        };
        let socket = pending.socket.as_mut().expect("pending socket");
        // Re-arm after each bounded TLS quantum, including synthetic WouldBlock.
        // Readiness only wakes the pool. Admission still inspects every owner.
        let result = if pending.readiness.registered {
            readiness
                .poll
                .registry()
                .reregister(socket, Token(1), interest)
        } else {
            readiness
                .poll
                .registry()
                .register(socket, Token(1), interest)
        };
        result.map_err(|_| "peer_listen_failed")?;
        pending.readiness.registered = true;
        pending.readiness.writing = writing;
        pending.readiness.progressed = false;
    }
    readiness.wait(deadline, control)
}
