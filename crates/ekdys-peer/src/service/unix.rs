use super::*;
use nix::{
    errno::Errno,
    poll::{PollFd, PollFlags, PollTimeout, poll},
};
use std::os::fd::AsFd;

#[derive(Default)]
pub(super) struct Registration {}
impl Registration {
    pub(super) fn progressed(&mut self) {}
}

pub(super) fn detach(_listener: &Listener, _pending: &mut Pending) -> Result<(), &'static str> {
    Ok(())
}

pub(super) fn wait(
    listener: &mut Listener,
    pending: &mut [Pending],
    accepting: bool,
    _rearm_listener: bool,
    wakeup: Option<Instant>,
    control: &Control<'_>,
) -> Result<(), &'static str> {
    control.check()?;
    // The fixed admission pool needs no allocation on an idle or handshake turn.
    let mut descriptors = std::array::from_fn::<_, { Service::MAX_PENDING + 1 }, _>(|_| {
        PollFd::new(listener.socket.as_fd(), PollFlags::empty())
    });
    let mut count = 0;
    if accepting {
        descriptors[count] = PollFd::new(listener.socket.as_fd(), PollFlags::POLLIN);
        count += 1;
    }
    let mut deadline = wakeup.map_or(control.deadline(), |when| when.min(control.deadline()));
    for pending in pending {
        deadline = deadline.min(pending.deadline);
        let connection = pending.connection.as_ref().expect("pending TLS");
        let events = PollFlags::POLLIN
            | if connection.wants_write() {
                PollFlags::POLLOUT
            } else {
                PollFlags::empty()
            };
        descriptors[count] = PollFd::new(
            pending.socket.as_ref().expect("pending socket").as_fd(),
            events,
        );
        count += 1;
    }
    let remaining = deadline
        .saturating_duration_since(Instant::now())
        .min(tcp::CANCEL_REVIEW_INTERVAL);
    let timeout =
        PollTimeout::try_from(remaining.as_millis().max(1)).map_err(|_| "peer_listen_failed")?;
    let descriptors = &mut descriptors[..count];
    let result = poll(descriptors, timeout);
    control.check()?;
    if descriptors
        .iter()
        .any(|p| p.revents().is_some_and(|f| f.contains(PollFlags::POLLNVAL)))
    {
        return Err("peer_listen_failed");
    }
    match result {
        Ok(_) | Err(Errno::EINTR) => Ok(()),
        Err(_) => Err("peer_listen_failed"),
    }
}
