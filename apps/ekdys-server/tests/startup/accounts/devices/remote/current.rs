//! Real account processes must check the independently selected state service.
use super::*;
use ekdys_peer::{Control, Listener, Service, current::Selection};
use ekdys_server::current::Authority;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use std::{
    cell::Cell,
    net::Ipv4Addr,
    ops::{Deref, DerefMut},
    os::fd::AsFd,
    thread::JoinHandle,
};

pub(super) struct Supervisor {
    channel: BufReader<UnixStream>,
    _authority: Serving,
}
impl Supervisor {
    pub(super) fn new(channel: BufReader<UnixStream>, authority: Serving) -> Self {
        Self {
            channel,
            _authority: authority,
        }
    }

    pub(super) fn stop_authority(&mut self) {
        self._authority.stop();
    }
}
impl Deref for Supervisor {
    type Target = BufReader<UnixStream>;
    fn deref(&self) -> &Self::Target {
        &self.channel
    }
}
impl DerefMut for Supervisor {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.channel
    }
}
pub(super) struct Serving {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<(), &'static str>>>,
}
impl Drop for Serving {
    fn drop(&mut self) {
        self.stop();
    }
}
impl Serving {
    pub(super) fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let Some(thread) = self.thread.take() else {
            return;
        };
        let result = thread.join();
        if !std::thread::panicking() {
            assert!(
                matches!(result, Ok(Ok(()))),
                "current owner failed: {result:?}"
            );
        }
    }
}

pub(super) fn activate(
    channel: &mut BufReader<UnixStream>,
    selected: &serde_json::Value,
    expected: Selection,
    pki: &pki::Pki,
    stale: bool,
) -> Serving {
    activate_with_budget(
        channel,
        selected,
        expected,
        pki,
        stale,
        Service::MAX_ACCEPTED,
    )
}

pub(super) fn activate_with_budget(
    channel: &mut BufReader<UnixStream>,
    selected: &serde_json::Value,
    expected: Selection,
    pki: &pki::Pki,
    stale: bool,
    accepted: usize,
) -> Serving {
    let offer = line(channel);
    assert_eq!(offer["state"], "activation-required");
    assert_eq!(offer["recordHash"], selected["recordHash"]);
    assert_eq!(offer["currentRevision"], expected.revision);
    assert_eq!(offer["currentHash"], hex(&expected.hash));
    assert!(
        offer.get("address").is_none(),
        "no listener before activation"
    );
    let state = Selection {
        deployment: [0xaa; 32],
        instance: if stale {
            [19; 32]
        } else {
            decode_hex(offer["instance"].as_str().unwrap())
                .try_into()
                .unwrap()
        },
        revision: expected.revision,
        hash: expected.hash,
    };
    // The test controller owns this independent directory, key and expected
    // hash. Account-server startup never creates or activates this state itself.
    let directory = Directory::new();
    let mut owner = Authority::initialize(
        &directory.path(),
        state,
        Zeroizing::new([0x39; 32]),
        &|| Ok(()),
    )
    .unwrap();
    let listener = Listener::bind(
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
        &Control::new(Instant::now(), &|| false),
    )
    .unwrap();
    let address = listener.local_addr().unwrap();
    let pair = pki.pair(2, 1, ekdys_peer::current::SCOPE);
    let stop = Arc::new(AtomicBool::new(false));
    let cancelled = stop.clone();
    let lifetime = channel.get_ref().try_clone().unwrap();
    let thread = std::thread::spawn(move || {
        let poll_failed = Cell::new(false);
        let stopped = || {
            if cancelled.load(Ordering::Acquire) {
                return true;
            }
            // Lost-delivery clients can remain pending after their server has
            // exited. Stop this fixture with that server's channel lifetime,
            // without consuming its proposal/receipt bytes or renewing time.
            let mut descriptors = [PollFd::new(lifetime.as_fd(), PollFlags::POLLHUP)];
            if poll(&mut descriptors, PollTimeout::ZERO).is_err()
                || descriptors[0]
                    .revents()
                    .unwrap_or(PollFlags::empty())
                    .intersects(PollFlags::POLLERR | PollFlags::POLLNVAL)
            {
                poll_failed.set(true);
                return true;
            }
            descriptors[0]
                .revents()
                .unwrap_or(PollFlags::empty())
                .contains(PollFlags::POLLHUP)
        };
        let mut service = Service::deployment(
            listener,
            pair,
            Instant::now() + Duration::from_secs(120),
            &stopped,
            accepted,
        )?;
        let result = (|| {
            while !stopped() {
                let served = service
                    .respond_next(ekdys_peer::current::MAX_BYTES, |request, control| {
                        owner.respond(request, &|| control.check_release())
                    });
                if let Err(error) = served {
                    if stopped() {
                        break;
                    }
                    return Err(error);
                }
            }
            Ok(())
        })();
        let service_closed = service.close();
        let owner_closed = owner.close();
        drop(directory);
        if poll_failed.get() {
            return Err("synthetic_supervisor_poll_failed");
        }
        result.and(service_closed).and(owner_closed)
    });
    let serving = Serving {
        stop,
        thread: Some(thread),
    };
    let stream = channel.get_mut();
    stream.write_all(&address.ip().octets()).unwrap();
    stream.write_all(&address.port().to_be_bytes()).unwrap();
    stream.write_all(&decode_hex(&pki.pin(2))).unwrap();
    let name = b"peer.ekdys.test";
    stream
        .write_all(&(name.len() as u16).to_be_bytes())
        .unwrap();
    stream.write_all(name).unwrap();
    pairing(stream, pki, 1);
    serving
}

pub(crate) fn expected(directory: &Directory, selected: &serde_json::Value) -> Selection {
    // Select this synthetic fixture before launching the account process. Its
    // later startup message cannot choose the checker's expected commitment.
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + Duration::from_secs(15), &cancelled);
    let mut owner = UserDirectory::open(
        &directory.path(),
        &"a".repeat(64),
        selected["recordHash"].as_str().unwrap(),
        UserDirectoryKey::new(Zeroizing::new([7; 32])).unwrap(),
        &control,
    )
    .unwrap();
    let expected = owner.current_selection(&control).unwrap();
    owner.close().unwrap();
    expected
}

#[test]
fn actual_remote_startup_requires_activation_and_rejects_an_old_instance() {
    let directory = Directory::new();
    let selected = fixture(&directory);
    let original = fs::read(directory.path()).unwrap();
    let (child, mut channel) = server_start(&directory, &selected, "--serve-user");
    let offer = line(&mut channel);
    assert_eq!(offer["state"], "activation-required");
    assert!(offer.get("address").is_none());
    channel.get_mut().shutdown(Shutdown::Write).unwrap();
    end(child, false);
    assert_eq!(fs::read(directory.path()).unwrap(), original);

    let pki = pki::Pki::new();
    let expected = expected(&directory, &selected);
    let (child, mut channel) = server_start(&directory, &selected, "--serve-user");
    let authority = activate(&mut channel, &selected, expected, &pki, true);
    assert_eq!(end(child, false).stderr, b"current_rejected\n");
    let mut unexpected = Vec::new();
    channel.read_to_end(&mut unexpected).unwrap();
    assert!(
        unexpected.is_empty(),
        "rejected activation cannot publish a listener"
    );
    drop(authority);
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    // The independent checker remains mandatory after opening the listener.
    // Its loss cannot reuse the successful startup check or reach a password.
    let (child, mut supervisor, ready) = server_for(&directory, &selected, &pki, "--serve-user");
    assert!(ready["address"].as_str().is_some());
    supervisor.stop_authority();
    let identity = ekdys_peer::account::password::UserSelection::new(
        ready["instance"].as_str().unwrap(),
        &"a".repeat(64),
        selected["id"].as_str().unwrap(),
    )
    .unwrap();
    let result = pki
        .pair(0, 1, ekdys_peer::account::password::SCOPE)
        .converse(
            ready["address"].as_str().unwrap().parse().unwrap(),
            "peer.ekdys.test",
            &Control::new(Instant::now(), &|| false),
            |connection| {
                connection.send(&identity.to_bytes()?)?;
                connection.receive()
            },
        );
    assert!(result.is_err());
    assert_eq!(end(child, false).stderr, b"current_unavailable\n");
    drop(supervisor);
    // Fresh independent activation restores the legitimate entry.
    let (child, supervisor, ready) = server_for(&directory, &selected, &pki, "--serve-user");
    assert!(ready["address"].as_str().is_some());
    drop(supervisor);
    end(child, false);
    assert_eq!(fs::read(directory.path()).unwrap(), original);
}
