use super::*;
use crate::test_support::peer_pki::Pki;
use ekdys_core::{Capability, Consent, Host};
use ekdys_media::{MediaError, MediaRuntime};
use ekdys_peer::{
    Control, Listener,
    account::{media as protocol, password, password::UserSelection},
};
use ekdys_storage::{Compression, Context, Limits, SealedKey, Store};
mod plugin;
const PLUGIN: &str = "dev.ekdys.account-media";
const RECORD: &str = "media:synthetic";
fn host() -> Host {
    let manifest = package().manifest().clone();
    let mut host = Host::new().unwrap();
    host.install(manifest).unwrap();
    for capability in [
        Capability::MediaDecode,
        Capability::StorageRead,
        Capability::StorageWrite,
    ] {
        allow(&mut host, capability, Consent::Allow);
    }
    host.enable(PLUGIN).unwrap();
    host
}
fn allow(host: &mut Host, capability: Capability, consent: Consent) {
    host.decide(PLUGIN, capability, consent, Duration::from_secs(60))
        .unwrap();
}
fn store(directory: &Directory, host: &Host, user: &str) -> Store {
    let context = Context::new([7; 16], PLUGIN, user, Limits::new(4, 262144).unwrap()).unwrap();
    let root = Zeroizing::new([31; 32]);
    let sealed = SealedKey::generate(root.clone(), &context, 1).unwrap();
    let key = SealedKey::open(sealed.as_bytes(), &sealed.hash(), root, &context, 1).unwrap();
    let path = directory.0.join("store");
    DirBuilder::new().mode(0o700).create(&path).unwrap();
    Store::create(&path.join("media.enc"), key, context, host).unwrap()
}
fn write(store: &mut Store, host: &Host, expected: Option<u64>, input: &[u8]) -> u64 {
    store
        .begin_write(host, RECORD, expected, input, Compression::Disabled)
        .unwrap()
        .commit(host)
        .unwrap()
}
fn runtime() -> MediaRuntime {
    MediaRuntime {
        worker: "/media-worker".into(),
        backend: "/backend".into(),
        backend_sha256: parse_hex(
            "acc2221ca89bd85d2084d5087542c237d4f518e4e019a4673bab007096bd15c3",
        )
        .unwrap(),
    }
}
fn package() -> ekdys_package::Package {
    // Synthetic package identity is an explicit fixed test policy, not enrolled
    // from the package under test or added to the production reference policy.
    ekdys_package::Package::from_parts(r#"{"formatVersion":1,"id":"dev.ekdys.account-media","version":"0.1.1","publisher":"dev.ekdys","apiVersion":1,"target":"server","entry":"plugin.js","permissions":[{"capability":"host.media.decode","scope":"self","purpose":"Synthetic account media preview","required":false},{"capability":"host.storage.read","scope":"self","purpose":"Synthetic account media preview","required":false},{"capability":"host.storage.write","scope":"self","purpose":"Synthetic account media preview","required":false}]}"#, "export function init() { return null; }".into()).unwrap()
}

type ClientResult = Result<Result<protocol::Output, protocol::Failure>, &'static str>;
fn exchange(
    owner: &mut UserDirectory,
    selected: &UserSelection,
    store: &mut Store,
    host: &Host,
    password: &str,
    request: &protocol::Request,
    control: &MailControl<'_>,
) -> (Result<(), MediaError>, ClientResult) {
    exchange_route(
        owner,
        (selected, password),
        store,
        host,
        request,
        control,
        None,
    )
}
fn exchange_route(
    owner: &mut UserDirectory,
    credentials: (&UserSelection, &str),
    store: &mut Store,
    host: &Host,
    request: &protocol::Request,
    control: &MailControl<'_>,
    shared: Option<(
        &mut crate::accounts::AdministratorSession,
        &SharedMediaObject,
    )>,
) -> (Result<(), MediaError>, ClientResult) {
    let (selected, password) = credentials;
    let pki = Pki::new();
    let stopped = || false;
    let network = Control::new(Instant::now(), &stopped);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::scope(|threads| {
        let client = threads.spawn(|| {
            let stopped = || false;
            let network = Control::new(Instant::now(), &stopped);
            pki.pair(0, 1, protocol::SCOPE)
                .converse(address, "peer.ekdys.test", &network, |c| {
                    protocol::preview(c, selected, secret(password), request)
                })
        });
        let access = MediaAccess {
            runtime: &runtime(),
            store,
            host,
        };
        let result = match shared {
            Some((administrator, object)) => administrator.serve_shared_media_preview(
                &listener,
                pki.pair(1, 0, protocol::SCOPE),
                selected,
                SharedMediaAccess {
                    directory: owner,
                    object,
                    media: access,
                },
                &network,
                control,
            ),
            None => owner.serve_media_preview(
                &listener,
                pki.pair(1, 0, protocol::SCOPE),
                selected,
                access,
                &network,
                control,
            ),
        };
        (result, client.join().unwrap())
    })
}
#[test]
fn selected_account_media_rejects_namespace_revision_and_independent_permissions_then_recovers() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(&mut owner, &mut Mail::new(), "media@example.test", &control);
    let selected = owner.select_user(&id, &control).unwrap();
    let mut host = host();
    let mut store = store(&directory, &host, &id);
    write(&mut store, &host, None, b"synthetic-private-media");
    for (record, revision, code) in [
        ("missing", 1, "media_record_missing"),
        (RECORD, 2, "media_record_revision_conflict"),
    ] {
        let (server, client) = exchange(
            &mut owner,
            &selected,
            &mut store,
            &host,
            &password,
            &protocol::Request::new(record, revision, protocol::Profile::Rgba).unwrap(),
            &control,
        );
        assert_eq!(server.unwrap_err().code, code);
        let failure = client.unwrap().err().unwrap();
        assert_eq!(failure.code, code);
        assert!(!format!("{failure:?}").contains("synthetic-private-media"));
    }
    let request = protocol::Request::new(RECORD, 1, protocol::Profile::Rgba).unwrap();
    for capability in [Capability::MediaDecode, Capability::StorageRead] {
        allow(&mut host, capability, Consent::Deny);
        let (server, client) = exchange(
            &mut owner, &selected, &mut store, &host, &password, &request, &control,
        );
        assert_eq!(server.unwrap_err().code, "permission_denied");
        assert_eq!(client.unwrap().err().unwrap().code, "permission_denied");
        allow(&mut host, capability, Consent::Allow);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let (server, client) = exchange(
            &mut owner, &selected, &mut store, &host, &password, &request, &control,
        );
        assert_eq!(server.unwrap_err().code, "media_platform_unqualified");
        assert_eq!(
            client.unwrap().err().unwrap().code,
            "media_platform_unqualified"
        );
    }
    let wrong = owner.select_user(&id, &control).unwrap();
    let other = Directory::new();
    let mut other_store = self::store(&other, &host, "user:22222222222222222222222222222222");
    let stopped = || false;
    let network = Control::new(Instant::now(), &stopped);
    let pki = Pki::new();
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
    assert_eq!(
        owner
            .serve_media_preview(
                &listener,
                pki.pair(1, 0, protocol::SCOPE),
                &wrong,
                MediaAccess {
                    runtime: &runtime(),
                    store: &mut other_store,
                    host: &host
                },
                &network,
                &control
            )
            .unwrap_err()
            .code,
        "account_media_namespace_denied"
    );
    assert_eq!(
        owner
            .serve_media_preview(
                &listener,
                pki.pair(1, 0, ekdys_peer::account::password::SCOPE),
                &selected,
                MediaAccess {
                    runtime: &runtime(),
                    store: &mut store,
                    host: &host
                },
                &network,
                &control
            )
            .unwrap_err()
            .code,
        "peer_scope_mismatch"
    );
    let (server, client) = exchange(
        &mut owner,
        &selected,
        &mut store,
        &host,
        &"0".repeat(64),
        &request,
        &control,
    );
    assert_eq!(server.unwrap_err().code, "account_unauthorized");
    assert!(client.is_err());
    let mut session = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    owner
        .with_session(&mut session, &control, |_, current| current())
        .unwrap();
    session.logout();
    other_store.close().unwrap();
    store.close().unwrap();
    owner.close().unwrap();
}

#[test]
fn changed_account_source_discards_authenticated_request_and_requires_explicit_new_owner() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "source@example.test",
        &control,
    );
    let hash = owner.selection().unwrap().record_hash().to_owned();
    let selected = owner.select_user(&id, &control).unwrap();
    let host = host();
    let mut store = store(&directory, &host, &id);
    let request = protocol::Request::new("missing", 1, protocol::Profile::Rgba).unwrap();
    let changed = AtomicBool::new(false);
    let preserved = directory.0.join("preserved.enc");
    let stopped = || false;
    let network = Control::new(Instant::now(), &stopped);
    let pki = Pki::new();
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::scope(|threads| {
        let client = threads.spawn(|| {
            let stopped = || false;
            let network = Control::new(Instant::now(), &stopped);
            pki.pair(0, 1, protocol::SCOPE)
                .converse(address, "peer.ekdys.test", &network, |c| {
                    c.send(&selected.to_bytes()?)?;
                    password::check_challenge(&c.receive()?, &selected, &c.account_binding()?)?;
                    c.send(password.as_bytes())?;
                    assert_eq!(&*c.receive()?, &password::identity(&selected)?);
                    fs::rename(directory.path(), &preserved).unwrap();
                    fs::copy(&preserved, directory.path()).unwrap();
                    changed.store(true, Ordering::Release);
                    c.send(&request.bytes())?;
                    c.receive()
                })
        });
        let failure = owner
            .serve_media_preview(
                &listener,
                pki.pair(1, 0, protocol::SCOPE),
                &selected,
                MediaAccess {
                    runtime: &runtime(),
                    store: &mut store,
                    host: &host,
                },
                &network,
                &control,
            )
            .unwrap_err();
        assert_eq!(failure.code, "user_directory_retired");
        assert_eq!(failure.prior.unwrap().code, "account_source_changed");
        let receipt = client.join().unwrap().unwrap();
        assert_eq!(receipt[0], 0);
        let failure: protocol::Failure = serde_json::from_slice(&receipt[1..]).unwrap();
        assert_eq!(failure.code, "account_source_changed");
    });
    assert!(changed.load(Ordering::Acquire));
    assert_eq!(owner.selection().err(), Some("user_directory_retired"));
    owner.close().unwrap();
    fs::rename(preserved, directory.path()).unwrap();
    let mut reopened = directory.open(&hash, &control);
    let new_selection = reopened.select_user(&id, &control).unwrap();
    assert!(new_selection != selected);
    let (server, client) = exchange(
        &mut reopened,
        &new_selection,
        &mut store,
        &host,
        &password,
        &request,
        &control,
    );
    assert_eq!(server.unwrap_err().code, "media_record_missing");
    assert_eq!(client.unwrap().err().unwrap().code, "media_record_missing");
    store.close().unwrap();
    reopened.close().unwrap();
}

#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
#[test]
#[ignore = "actual encrypted account-owned media over admitted loopback TLS and Linux isolation"]
fn actual_linux_account_media_pixels_pcm_rejection_and_recovery() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "actual-media@example.test",
        &control,
    );
    let selected = owner.select_user(&id, &control).unwrap();
    let mut host = host();
    let mut store = store(&directory, &host, &id);
    let mut revision = None;
    for (file, profile) in [
        ("png.bin", protocol::Profile::Rgba),
        ("flac.bin", protocol::Profile::Pcm),
    ] {
        let input = fs::read(PathBuf::from("/fixtures").join(file)).unwrap();
        let next = write(&mut store, &host, revision, &input);
        revision = Some(next);
        let (server, client) = exchange(
            &mut owner,
            &selected,
            &mut store,
            &host,
            &password,
            &protocol::Request::new(RECORD, next, profile).unwrap(),
            &control,
        );
        server.unwrap();
        let result = client
            .unwrap()
            .unwrap_or_else(|e| panic!("{e:?}"))
            .into_bytes();
        assert_eq!(
            &*result,
            &fs::read(PathBuf::from("/expected").join(file)).unwrap()
        );
    }
    let selected_record =
        protocol::Request::new(RECORD, revision.unwrap(), protocol::Profile::Pcm).unwrap();
    allow(&mut host, Capability::MediaDecode, Consent::Deny);
    let (server, client) = exchange(
        &mut owner,
        &selected,
        &mut store,
        &host,
        &password,
        &selected_record,
        &control,
    );
    assert_eq!(server.unwrap_err().code, "permission_denied");
    assert_eq!(client.unwrap().err().unwrap().code, "permission_denied");
    allow(&mut host, Capability::MediaDecode, Consent::Allow);
    let (server, client) = exchange(
        &mut owner,
        &selected,
        &mut store,
        &host,
        &password,
        &selected_record,
        &control,
    );
    server.unwrap();
    assert!(
        !client
            .unwrap()
            .unwrap_or_else(|e| panic!("{e:?}"))
            .into_bytes()
            .is_empty()
    );
    assert_eq!(
        store
            .begin_read(&host, RECORD)
            .unwrap()
            .finish(&host)
            .unwrap()
            .unwrap()
            .revision,
        revision.unwrap()
    );
    store.close().unwrap();
    owner.close().unwrap();
    assert!(
        !fs::read(directory.0.join("store/media.enc"))
            .unwrap()
            .starts_with(b"SQLite format 3")
    );
}

mod permissions;
