use super::Transport;
use ekdys_executor::local_channel::LocalChannel;
use std::time::Instant;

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
