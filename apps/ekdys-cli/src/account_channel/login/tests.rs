use super::*;
use crate::account_channel::FrontendFrames;

struct Input<'a> {
    started: Instant,
    deadlines: Vec<Instant>,
    bytes: &'a [u8],
    timeout: bool,
}

impl io::Read for Input<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if std::mem::take(&mut self.timeout) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.bytes.read(buffer)
    }
}

impl io::Write for Input<'_> {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        panic!("local maintenance must not write to the frontend")
    }

    fn flush(&mut self) -> io::Result<()> {
        panic!("no output pending")
    }
}

impl Transport for Input<'_> {
    fn started(&self) -> Instant {
        self.started
    }

    fn deadline(&self) -> Instant {
        *self.deadlines.last().unwrap()
    }

    fn set_deadline(&mut self, at: Instant) {
        self.deadlines.push(at);
    }

    fn peer_is_idle(&self) -> bool {
        true
    }
}

#[test]
fn an_early_wake_releases_the_transport_and_preserves_the_heartbeat_and_frame() {
    let binding = "ab".repeat(32);
    let mut wire = Vec::new();
    let frontend = FrontendFrames::begin(&binding, &mut wire).unwrap();
    frontend
        .send(&mut wire, Zeroizing::new(b"next".to_vec()))
        .unwrap();
    let mut bytes = wire.as_slice();
    let cipher = LocalCipher::new(read_root(&mut bytes).unwrap(), &binding).unwrap();
    let mut input = Input {
        started: Instant::now(),
        deadlines: vec![],
        bytes,
        timeout: true,
    };
    let lifetime = live::Lifetime::new(input.started());
    let channel: RefCell<&mut dyn Transport> = RefCell::new(&mut input);
    let mut wakes = 0;
    let frame = request_live(
        &channel,
        &cipher,
        &lifetime,
        &mut Workspace::default(),
        |_, _, heartbeat| {
            wakes += 1;
            assert!(!heartbeat);
            assert!(channel.borrow().peer_is_idle());
            assert_eq!(channel.borrow().deadline(), lifetime.deadline());
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(wakes, 1);
    assert_eq!(&*frame, b"next");
    assert!(input.bytes.is_empty());
    assert_eq!(input.deadlines[0], input.deadlines[2]);
    assert_eq!(input.deadline(), lifetime.deadline());
}
