use super::Listener;
use crate::{Control, socket};
use nix::poll::PollFlags;
use std::{io, os::fd::AsFd};

pub(super) fn wait(listener: &Listener, control: &Control<'_>) -> Result<(), &'static str> {
    socket::wait(listener.socket.as_fd(), PollFlags::POLLIN, control).map_err(|error| {
        control.check().err().unwrap_or(match error.kind() {
            io::ErrorKind::TimedOut => "peer_deadline_exceeded",
            _ => "peer_listen_failed",
        })
    })
}
