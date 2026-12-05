//! A single owner drives TLS, WebSocket framing and original load deadlines.
//! WouldBlock retains the accepted frame; only flush resumes that write.

use super::*;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use nix::sys::{
    select::{FD_SETSIZE, FdSet, pselect},
    time::TimeSpec,
};
#[cfg(not(target_os = "linux"))]
use std::os::fd::AsRawFd;
use std::{
    io::{Read, Write},
    os::fd::AsFd,
};
use tungstenite::WebSocket;

const WRITE_BUFFER_BYTES: usize = 65_536;

pub(super) struct LoadIo {
    writing: Option<u64>,
    deadline: Option<Instant>,
    write_timeout: Duration,
    readiness: Readiness,
}

impl LoadIo {
    pub(super) fn new(client: &mut DataClient) -> io::Result<Self> {
        let socket = &client.socket.get_ref().sock;
        let write_timeout = socket.write_timeout()?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "load write timeout missing")
        })?;
        // Match the server's interactive transport policy. Otherwise TCP may
        // defer a later small TLS record while earlier bytes await an ACK.
        socket.set_nodelay(true)?;
        socket.set_nonblocking(true)?;
        configure(&mut client.socket);
        let readiness = Readiness::new()?;
        Ok(Self {
            writing: None,
            deadline: None,
            write_timeout,
            readiness,
        })
    }

    pub(super) fn is_blocked(&self) -> bool {
        self.deadline.is_some()
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub(super) fn abandon(&mut self) {
        self.writing = None;
        self.deadline = None;
    }

    /// Called after nonblocking input is exhausted. Writable interest is armed
    /// only for pending output; every wait retains the caller's original due.
    pub(super) fn wait_ready(
        &self,
        socket: &impl AsFd,
        writing: bool,
        deadline: Instant,
    ) -> io::Result<()> {
        self.readiness.wait(socket, writing, deadline)
    }

    /// A frame is submitted exactly once. Tungstenite retains its unwritten
    /// bytes on WouldBlock, including bytes not yet accepted by rustls.
    pub(super) fn send<S: Read + Write>(
        &mut self,
        socket: &mut WebSocket<S>,
        id: u64,
        message: Message,
    ) -> tungstenite::Result<Option<(u64, Instant)>> {
        assert!(!self.is_blocked(), "load frame submitted before flush");
        self.writing = Some(id);
        self.deadline = Some(Instant::now() + self.write_timeout);
        match socket.write(message) {
            Ok(()) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
        self.flush(socket)
    }

    /// The timestamp confirms that both framing and TLS output have drained.
    /// It never means that the server accepted or committed the operation.
    pub(super) fn flush<S: Read + Write>(
        &mut self,
        socket: &mut WebSocket<S>,
    ) -> tungstenite::Result<Option<(u64, Instant)>> {
        if self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "load write timeout").into());
        }
        match socket.flush() {
            Ok(()) => {
                self.deadline = None;
                Ok(self.writing.take().map(|id| (id, Instant::now())))
            }
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                // read() may have queued an automatic control reply since the
                // previous flush. It shares the same bounded output owner.
                self.deadline
                    .get_or_insert_with(|| Instant::now() + self.write_timeout);
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}

fn configure<S: Read + Write>(socket: &mut WebSocket<S>) {
    socket.set_config(|config| {
        config.write_buffer_size = 0;
        config.max_write_buffer_size = WRITE_BUFFER_BYTES;
    });
}

#[cfg(not(target_os = "macos"))]
struct Readiness;

#[cfg(not(target_os = "macos"))]
impl Readiness {
    fn new() -> io::Result<Self> {
        Ok(Self)
    }

    fn wait(&self, socket: &impl AsFd, writing: bool, deadline: Instant) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        {
            use nix::{
                poll::{PollFd, PollFlags, ppoll},
                sys::time::TimeSpec,
            };
            // One owned descriptor needs neither select's fixed-size FD sets
            // nor its descriptor-number ceiling. Keep nanosecond timeouts and
            // derive every retry from the same original monotonic deadline.
            wait_until(deadline, |remaining| {
                let interests = PollFlags::POLLIN
                    | if writing {
                        PollFlags::POLLOUT
                    } else {
                        PollFlags::empty()
                    };
                let mut descriptors = [PollFd::new(socket.as_fd(), interests)];
                let ready = ppoll(&mut descriptors, Some(TimeSpec::from(remaining)), None)
                    .map_err(|error| io::Error::from_raw_os_error(error as i32))?;
                if descriptors[0]
                    .revents()
                    .is_some_and(|flags| flags.contains(PollFlags::POLLNVAL))
                {
                    return Err(io::Error::from_raw_os_error(nix::libc::EBADF));
                }
                Ok(ready != 0)
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let descriptor = socket.as_fd();
            if usize::try_from(descriptor.as_raw_fd()).map_or(true, |fd| fd >= FD_SETSIZE) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "load descriptor exceeds select capacity",
                ));
            }
            wait_until(deadline, |remaining| {
                let mut readable = FdSet::new();
                readable.insert(descriptor);
                let mut writable = FdSet::new();
                if writing {
                    writable.insert(descriptor);
                }
                let timeout = TimeSpec::from(remaining);
                pselect(
                    None,
                    Some(&mut readable),
                    Some(&mut writable),
                    None,
                    Some(&timeout),
                    None,
                )
                .map(|ready| ready != 0)
                .map_err(|error| io::Error::from_raw_os_error(error as i32))
            })
        }
    }
}

#[cfg(target_os = "macos")]
use macos::Readiness;

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use nix::{
        fcntl::{FcntlArg, FdFlag, fcntl},
        sys::{
            event::{EvFlags, EventFilter, FilterFlag, KEvent, Kqueue},
            time::TimeSpec,
        },
    };
    use std::{cell::Cell, os::fd::RawFd};

    const TIMER: usize = 0;

    /// One event descriptor per client, retained through its bounded I/O loop.
    /// Its socket remains owned by that client; this owner only waits for it.
    pub(super) struct Readiness {
        queue: Kqueue,
        socket: Cell<Option<RawFd>>,
    }

    impl Readiness {
        pub(super) fn new() -> io::Result<Self> {
            let queue = Kqueue::new()?;
            fcntl(&queue, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC))?;
            let flags = fcntl(&queue, FcntlArg::F_GETFD)?;
            if !FdFlag::from_bits_retain(flags).contains(FdFlag::FD_CLOEXEC) {
                return Err(io::Error::other(
                    "load event descriptor remains inheritable",
                ));
            }
            Ok(Self {
                queue,
                socket: Cell::new(None),
            })
        }

        pub(super) fn wait(
            &self,
            socket: &impl AsFd,
            writing: bool,
            deadline: Instant,
        ) -> io::Result<()> {
            let descriptor = socket.as_fd().as_raw_fd();
            match self.socket.get() {
                None => self.socket.set(Some(descriptor)),
                Some(previous) if previous == descriptor => {}
                Some(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "load event owner belongs to another socket",
                    ));
                }
            }
            let descriptor = usize::try_from(descriptor)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid load socket"))?;
            wait_until(deadline, |remaining| {
                let timer_ns = isize::try_from(remaining.as_nanos()).map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "load deadline exceeds timer capacity",
                    )
                })?;
                let changes = [
                    KEvent::new(
                        descriptor,
                        EventFilter::EVFILT_READ,
                        EvFlags::EV_ADD | EvFlags::EV_ENABLE | EvFlags::EV_ONESHOT,
                        FilterFlag::empty(),
                        0,
                        0,
                    ),
                    KEvent::new(
                        descriptor,
                        EventFilter::EVFILT_WRITE,
                        EvFlags::EV_ADD
                            | if writing {
                                EvFlags::EV_ENABLE
                            } else {
                                EvFlags::EV_DISABLE
                            }
                            | EvFlags::EV_ONESHOT,
                        FilterFlag::empty(),
                        0,
                        0,
                    ),
                    KEvent::new(
                        TIMER,
                        EventFilter::EVFILT_TIMER,
                        EvFlags::EV_ADD | EvFlags::EV_ONESHOT,
                        // Apple sys/event.h: NOTE_CRITICAL performs minimal
                        // timer coalescing. Nix retains this SDK-defined bit.
                        FilterFlag::NOTE_NSECONDS
                            | FilterFlag::from_bits_retain(nix::libc::NOTE_CRITICAL),
                        timer_ns,
                        0,
                    ),
                ];
                let mut events = [KEvent::new(
                    TIMER,
                    EventFilter::EVFILT_TIMER,
                    EvFlags::empty(),
                    FilterFlag::empty(),
                    0,
                    0,
                ); 3];
                // The relative kernel timer is always derived from the same
                // monotonic Instant. EINTR or an early timer never refreshes
                // the absolute deadline or depends on the wall clock.
                let count = self.queue.kevent(
                    &changes,
                    &mut events,
                    Some(*TimeSpec::from(remaining).as_ref()),
                )?;
                socket_ready(&events[..count], descriptor, writing)
            })
        }
    }

    fn socket_ready(events: &[KEvent], descriptor: usize, writing: bool) -> io::Result<bool> {
        let mut ready = false;
        for event in events {
            if event.flags().contains(EvFlags::EV_ERROR) {
                let code = i32::try_from(event.data())
                    .ok()
                    .filter(|code| *code > 0)
                    .ok_or_else(|| io::Error::other("invalid load event error"))?;
                return Err(io::Error::from_raw_os_error(code));
            }
            match event.filter() {
                Ok(EventFilter::EVFILT_READ) if event.ident() == descriptor => ready = true,
                Ok(EventFilter::EVFILT_WRITE) if event.ident() == descriptor && writing => {
                    ready = true
                }
                Ok(EventFilter::EVFILT_TIMER) if event.ident() == TIMER => {}
                _ => return Err(io::Error::other("unexpected load readiness event")),
            }
        }
        Ok(ready)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::{
            io::{Read, Write},
            os::unix::net::UnixStream,
            thread,
        };

        #[test]
        fn one_client_reuses_private_event_owner_across_socket_and_deadline_wakes() {
            let (mut socket, mut peer) = UnixStream::pair().unwrap();
            let readiness = Readiness::new().unwrap();
            let descriptor = readiness.queue.as_fd().as_raw_fd();
            let flags = fcntl(&readiness.queue, FcntlArg::F_GETFD).unwrap();
            assert!(FdFlag::from_bits_retain(flags).contains(FdFlag::FD_CLOEXEC));

            // A write wake must not leave writable interest armed for the next
            // idle wait. Its original later timer is replaced by the new due.
            let later = Instant::now() + Duration::from_secs(1);
            readiness.wait(&socket, true, later).unwrap();
            assert!(
                Instant::now() < later,
                "write readiness did not wake before timer"
            );
            let due = Instant::now() + Duration::from_millis(5);
            readiness.wait(&socket, false, due).unwrap();
            assert!(Instant::now() >= due);
            assert_eq!(readiness.queue.as_fd().as_raw_fd(), descriptor);

            thread::scope(|scope| {
                let writer = scope.spawn(|| peer.write_all(b"x").unwrap());
                let later = Instant::now() + Duration::from_secs(1);
                readiness.wait(&socket, false, later).unwrap();
                writer.join().unwrap();
                assert!(
                    Instant::now() < later,
                    "read readiness did not wake before timer"
                );
                let mut byte = [0];
                socket.read_exact(&mut byte).unwrap();
                assert_eq!(&byte, b"x");
            });
            let due = Instant::now() + Duration::from_millis(5);
            readiness.wait(&socket, false, due).unwrap();
            assert!(Instant::now() >= due);
            assert_eq!(readiness.queue.as_fd().as_raw_fd(), descriptor);
            // Leave an earlier timer pending after a socket wake. The next
            // ADD must reset it rather than return that stale event as its due.
            let previous_due = Instant::now() + Duration::from_millis(10);
            readiness.wait(&socket, true, previous_due).unwrap();
            thread::sleep(previous_due.saturating_duration_since(Instant::now()));
            let due = Instant::now() + Duration::from_millis(5);
            readiness.wait(&socket, false, due).unwrap();
            assert!(Instant::now() >= due);
            drop(peer);
            let later = Instant::now() + Duration::from_secs(1);
            readiness.wait(&socket, false, later).unwrap();
            assert!(Instant::now() < later, "EOF did not wake before timer");
            assert_eq!(socket.read(&mut [0]).unwrap(), 0);
        }

        #[test]
        fn readiness_rejects_socket_transfer_and_kevent_errors_even_with_a_ready_event() {
            let (socket, _peer) = UnixStream::pair().unwrap();
            let (other, _other_peer) = UnixStream::pair().unwrap();
            let readiness = Readiness::new().unwrap();
            readiness
                .wait(&socket, true, Instant::now() + Duration::from_secs(1))
                .unwrap();
            assert_eq!(
                readiness
                    .wait(&other, true, Instant::now() + Duration::from_secs(1))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput
            );

            let descriptor = socket.as_fd().as_raw_fd() as usize;
            let ready = KEvent::new(
                descriptor,
                EventFilter::EVFILT_READ,
                EvFlags::empty(),
                FilterFlag::empty(),
                1,
                0,
            );
            let error = KEvent::new(
                TIMER,
                EventFilter::EVFILT_TIMER,
                EvFlags::EV_ERROR,
                FilterFlag::empty(),
                nix::libc::EINVAL as isize,
                0,
            );
            assert_eq!(
                socket_ready(&[ready, error], descriptor, false)
                    .unwrap_err()
                    .raw_os_error(),
                Some(nix::libc::EINVAL)
            );
        }
    }
}

fn wait_until(
    deadline: Instant,
    mut wait: impl FnMut(Duration) -> io::Result<bool>,
) -> io::Result<()> {
    loop {
        let Some(remaining) = deadline
            .checked_duration_since(Instant::now())
            .filter(|remaining| !remaining.is_zero())
        else {
            return Ok(());
        };
        match wait(remaining) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Cursor, os::unix::net::UnixStream};
    use tungstenite::protocol::Role;

    #[derive(Default)]
    struct PartialTransport {
        allowance: usize,
        bytes: Vec<u8>,
        failure: Option<io::ErrorKind>,
    }

    impl Read for PartialTransport {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::WouldBlock.into())
        }
    }

    impl Write for PartialTransport {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if let Some(error) = self.failure {
                return Err(error.into());
            }
            let count = self.allowance.min(bytes.len());
            if count == 0 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            self.bytes.extend_from_slice(&bytes[..count]);
            self.allowance -= count;
            Ok(count)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn blocked_writer() -> (LoadIo, WebSocket<PartialTransport>) {
        let mut socket = WebSocket::from_raw_socket(
            PartialTransport {
                allowance: 3,
                ..PartialTransport::default()
            },
            Role::Client,
            None,
        );
        configure(&mut socket);
        (
            LoadIo {
                writing: None,
                deadline: None,
                write_timeout: Duration::from_secs(2),
                readiness: Readiness::new().unwrap(),
            },
            socket,
        )
    }

    #[test]
    fn partial_websocket_write_flushes_one_frame_without_replay() {
        let (mut output, mut socket) = blocked_writer();
        let message = Message::Text("synthetic partial-write business request".into());
        assert!(
            output
                .send(&mut socket, 7, message.clone())
                .unwrap()
                .is_none()
        );
        assert_eq!(socket.get_ref().bytes.len(), 3);
        let original_deadline = output.deadline();
        assert!(output.flush(&mut socket).unwrap().is_none());
        assert_eq!(output.deadline(), original_deadline);
        socket.get_mut().allowance = 2;
        assert!(output.flush(&mut socket).unwrap().is_none());
        assert_eq!(socket.get_ref().bytes.len(), 5);
        socket.get_mut().allowance = usize::MAX;
        assert_eq!(output.flush(&mut socket).unwrap().unwrap().0, 7);
        assert!(!output.is_blocked());
        assert!(output.flush(&mut socket).unwrap().is_none());
        let bytes = socket.get_ref().bytes.clone();
        let mut peer = WebSocket::from_raw_socket(Cursor::new(bytes.clone()), Role::Server, None);
        assert_eq!(peer.read().unwrap(), message);
        assert_eq!(peer.get_ref().position(), bytes.len() as u64);
        assert!(matches!(
            peer.read(),
            Err(tungstenite::Error::Protocol(
                tungstenite::error::ProtocolError::ResetWithoutClosingHandshake
            ))
        ));
    }

    #[test]
    fn partial_websocket_write_preserves_failure_and_original_timeout() {
        let (mut output, mut socket) = blocked_writer();
        output
            .send(&mut socket, 9, Message::Text("synthetic request".into()))
            .unwrap();
        socket.get_mut().failure = Some(io::ErrorKind::ConnectionReset);
        assert!(matches!(output.flush(&mut socket),
            Err(tungstenite::Error::Io(error)) if error.kind() == io::ErrorKind::ConnectionReset));
        assert_eq!(output.writing, Some(9));
        assert_eq!(socket.get_ref().bytes.len(), 3);
        socket.get_mut().failure = None;
        socket.get_mut().allowance = usize::MAX;
        output.deadline = Some(Instant::now());
        assert!(matches!(output.flush(&mut socket),
            Err(tungstenite::Error::Io(error)) if error.kind() == io::ErrorKind::TimedOut));
        assert_eq!(socket.get_ref().bytes.len(), 3);
    }

    #[test]
    fn interrupted_websocket_write_before_and_after_header_resumes_without_replay() {
        for prefix in [0, 7] {
            let (mut output, mut socket) = blocked_writer();
            socket.get_mut().allowance = prefix;
            if prefix == 0 {
                socket.get_mut().failure = Some(io::ErrorKind::Interrupted);
            }
            let message = Message::Text("synthetic interrupted business request".into());
            assert!(
                output
                    .send(&mut socket, 13, message.clone())
                    .unwrap()
                    .is_none()
            );
            let original_deadline = output.deadline();
            assert_eq!(socket.get_ref().bytes.len(), prefix);
            socket.get_mut().failure = Some(io::ErrorKind::Interrupted);
            assert!(output.flush(&mut socket).unwrap().is_none());
            assert_eq!(output.deadline(), original_deadline);
            assert_eq!(socket.get_ref().bytes.len(), prefix);
            socket.get_mut().failure = None;
            socket.get_mut().allowance = usize::MAX;
            assert_eq!(output.flush(&mut socket).unwrap().unwrap().0, 13);
            assert!(!output.is_blocked());
            let mut peer = WebSocket::from_raw_socket(
                Cursor::new(socket.get_ref().bytes.clone()),
                Role::Server,
                None,
            );
            assert_eq!(peer.read().unwrap(), message);
            assert!(matches!(
                peer.read(),
                Err(tungstenite::Error::Protocol(
                    tungstenite::error::ProtocolError::ResetWithoutClosingHandshake
                ))
            ));
        }
    }

    #[test]
    fn oversized_load_frame_is_rejected_without_output_or_replay() {
        let (mut output, mut socket) = blocked_writer();
        assert!(matches!(
            output.send(
                &mut socket,
                11,
                Message::Text("x".repeat(WRITE_BUFFER_BYTES).into())
            ),
            Err(tungstenite::Error::WriteBufferFull(_))
        ));
        assert!(socket.get_ref().bytes.is_empty());
    }

    #[test]
    fn idle_readiness_waits_for_original_deadline_instead_of_writable_socket() {
        let (socket, _peer) = UnixStream::pair().unwrap();
        let readiness = Readiness::new().unwrap();
        let deadline = Instant::now() + Duration::from_millis(5);
        readiness.wait(&socket, false, deadline).unwrap();
        assert!(Instant::now() >= deadline);
        readiness
            .wait(&socket, true, Instant::now() + Duration::from_secs(1))
            .unwrap();
    }

    #[test]
    fn readiness_observes_eof_before_the_original_later_deadline() {
        let (mut socket, peer) = UnixStream::pair().unwrap();
        let readiness = Readiness::new().unwrap();
        drop(peer);
        let deadline = Instant::now() + Duration::from_secs(1);
        readiness.wait(&socket, false, deadline).unwrap();
        assert!(Instant::now() < deadline, "EOF waited for the timer");
        assert_eq!(socket.read(&mut [0; 1]).unwrap(), 0);
    }

    #[test]
    fn readiness_interrupts_preserve_deadline_and_failures_are_visible() {
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut previous = Duration::MAX;
        let mut calls = 0;
        wait_until(deadline, |remaining| {
            assert!(remaining <= previous);
            previous = remaining;
            calls += 1;
            if calls == 1 {
                Err(io::ErrorKind::Interrupted.into())
            } else {
                Ok(true)
            }
        })
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(
            wait_until(deadline, |_| Err(io::ErrorKind::BrokenPipe.into()))
                .unwrap_err()
                .kind(),
            io::ErrorKind::BrokenPipe
        );
        wait_until(Instant::now(), |_| panic!("expired deadline must not wait")).unwrap();
    }
}
