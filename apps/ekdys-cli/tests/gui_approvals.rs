#![cfg(unix)]
//! Protected local approvals through the same CLI process used by the client.
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    os::{
        fd::OwnedFd,
        unix::{
            fs::{DirBuilderExt, OpenOptionsExt, symlink},
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    time::Duration,
};

#[path = "../../../tests/support/peer_pki.rs"]
mod pki;

struct Gui {
    child: Child,
    offers: std::sync::mpsc::Receiver<[u8; 32]>,
    confirm: std::sync::mpsc::Sender<[u8; 32]>,
    supervisor: Option<std::thread::JoinHandle<()>>,
    input: ChildStdin,
    output: ChildStdout,
    session: Value,
    sequence: u64,
}

fn spawn(library: &Path, expected: &[u8; 32]) -> Gui {
    let (mut keeper, inherited) = UnixStream::pair().unwrap();
    keeper
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    keeper
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ekdys-cli"))
        .arg("gui")
        .arg(library)
        .arg("--protected-approvals")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::from(OwnedFd::from(inherited)))
        .spawn()
        .unwrap();
    let input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let (offer, offers) = std::sync::mpsc::channel();
    let (confirm, confirmations) = std::sync::mpsc::channel::<[u8; 32]>();
    let mut expected = *expected;
    let supervisor = std::thread::spawn(move || {
        let mut command = [0];
        while keeper.read_exact(&mut command).is_ok() {
            match command[0] {
                0 => {
                    for field in [&[9; 32], &[7; 32], &expected] {
                        keeper.write_all(field).unwrap();
                    }
                }
                1 => {
                    let mut candidate = [0; 32];
                    keeper.read_exact(&mut candidate).unwrap();
                    offer.send(candidate).unwrap();
                    let accepted = confirmations.recv_timeout(Duration::from_secs(3)).unwrap();
                    if accepted == candidate {
                        expected = candidate;
                    }
                    keeper.write_all(&accepted).unwrap();
                }
                2 => {
                    let mut committed = [0; 32];
                    keeper.read_exact(&mut committed).unwrap();
                    assert_eq!(committed, expected);
                }
                // On rejection the CLI may report a short error code before exiting.
                _ => break,
            }
        }
    });
    Gui {
        child,
        offers,
        confirm,
        supervisor: Some(supervisor),
        input,
        output,
        session: Value::Null,
        sequence: 0,
    }
}

impl Gui {
    fn receive(&mut self) -> Value {
        let mut length = [0; 4];
        if let Err(error) = self.output.read_exact(&mut length) {
            panic!("CLI frame missing at request {}: {error}", self.sequence);
        }
        let length = u32::from_be_bytes(length) as usize;
        assert!((1..=32768).contains(&length));
        let mut body = vec![0; length];
        self.output.read_exact(&mut body).unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    fn start(&mut self) {
        let hello = self.receive();
        assert_eq!(
            hello["capabilities"],
            json!(["widget.echo", "plugin.library", "plugin.approvals"])
        );
        self.session = hello["session"].clone();
    }

    fn send(&mut self, mut fields: Value) {
        self.sequence += 1;
        fields["sequence"] = self.sequence.into();
        fields["session"] = self.session.clone();
        let request = fields.to_string();
        self.input
            .write_all(&(request.len() as u32).to_be_bytes())
            .unwrap();
        self.input.write_all(request.as_bytes()).unwrap();
    }

    fn request(&mut self, fields: Value) -> Value {
        self.send(fields);
        self.receive()
    }

    fn commit(&mut self) -> [u8; 32] {
        let candidate = self.offers.recv_timeout(Duration::from_secs(3)).unwrap();
        self.confirm.send(candidate).unwrap();
        candidate
    }

    fn install_fixture(&mut self) -> String {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/plugins/widget-js");
        let selected = self
            .request(json!({"operation":"plugin_select_local", "path":fixture, "archive":false}));
        assert_eq!(selected["status"], "plugin_selection");
        assert_eq!(
            self.request(
                json!({"operation":"plugin_install_selection","selection":selected["sequence"]})
            )["status"],
            "plugin_changed",
        );
        self.request(json!({"operation":"plugin_list"}))["plugins"][0]["sha256"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn finish(mut self) {
        assert_eq!(
            self.request(json!({"operation":"shutdown"}))["status"],
            "closed"
        );
        assert!(self.child.wait().unwrap().success());
    }
}

impl Drop for Gui {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.supervisor.take().unwrap().join().unwrap();
    }
}

#[test]
fn remembered_approval_survives_restart_and_revocation_rejects_old_ciphertext() {
    let pki = pki::Pki::new();
    let library = pki.record_path("library");
    let record = library.join("permissions/decisions.enc");
    let mut gui = spawn(&library, &[0; 32]);
    gui.start();
    let digest = gui.install_fixture();
    let enable = json!({"operation":"plugin_enable", "sha256":digest});
    let request = gui.request(enable.clone());
    assert_eq!(request["status"], "consent");
    assert!(request.get("granted").is_none());
    assert_eq!(request["canRemember"], true);
    gui.send(json!({
        "operation":"consent", "widgetId":request["widgetId"],
        "selected":["host.echo"], "remember":true,
    }));
    let allowed = gui.commit();
    assert_eq!(gui.receive()["status"], "view");
    gui.finish();
    let before = fs::read(&record).unwrap();
    assert!(!before.windows(9).any(|bytes| bytes == b"host.echo"));
    let no_keeper = Command::new(env!("CARGO_BIN_EXE_ekdys-cli"))
        .arg("gui")
        .arg(&library)
        .stdin(Stdio::piped())
        .output()
        .unwrap();
    assert!(!no_keeper.status.success());
    let mut refusal = no_keeper.stdout.as_slice();
    let length = u32::from_be_bytes(refusal[..4].try_into().unwrap()) as usize;
    refusal = &refusal[4..];
    assert_eq!(refusal.len(), length);
    assert_eq!(
        serde_json::from_slice::<Value>(refusal).unwrap(),
        json!({"status":"error", "code":"gui_permission_state_unavailable"})
    );
    assert_eq!(no_keeper.stderr, b"gui_permission_state_unavailable\n");

    let mut gui = spawn(&library, &allowed);
    gui.start();
    let view = gui.request(enable.clone());
    assert_eq!(view["status"], "view");
    assert_eq!(view["remembered"], true);
    gui.send(json!({"operation":"plugin_revoke", "sha256":digest}));
    let revoked = gui.commit();
    assert_ne!(allowed, revoked);
    assert_eq!(gui.receive()["status"], "plugin_changed");
    gui.finish();

    let mut gui = spawn(&library, &revoked);
    gui.start();
    let request = gui.request(enable);
    assert_eq!(request["status"], "consent");
    let revoked_ciphertext = fs::read(&record).unwrap();
    gui.send(json!({
        "operation":"consent", "widgetId":request["widgetId"],
        "selected":["host.echo"], "remember":true,
    }));
    let candidate = gui.offers.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_ne!(candidate, [0; 32]);
    gui.confirm.send([0; 32]).unwrap();
    assert_eq!(gui.receive()["code"], "gui_permission_state_unconfirmed");
    assert_eq!(fs::read(&record).unwrap(), revoked_ciphertext);
    gui.finish();
    fs::write(&record, &before).unwrap();
    let mut restored = spawn(&library, &revoked);
    assert_eq!(
        restored.receive(),
        json!({"status":"error","code":"gui_permission_state_changed"})
    );
    assert_eq!(restored.output.read(&mut [0u8; 1]).unwrap(), 0);
    assert!(!restored.child.wait().unwrap().success());
}

#[test]
fn local_storage_cleanup_is_limited_to_the_selected_installation_and_category() {
    let pki = pki::Pki::new();
    let library = pki.record_path("library");
    let mut gui = spawn(&library, &[0; 32]);
    gui.start();
    let digest = gui.install_fixture();
    let usage = json!({"operation":"plugin_storage", "sha256":digest});
    let clear = |kind| json!({"operation":"plugin_clear_storage","sha256":digest,"kind":kind});
    let check = |gui: &mut Gui, data, cache| {
        let value = gui.request(usage.clone());
        assert_eq!(value["status"], "plugin_storage");
        assert!(
            value["packageBytes"]
                .as_u64()
                .is_some_and(|bytes| bytes > 0)
        );
        assert_eq!(value["dataBytes"], data);
        assert_eq!(value["cacheBytes"], cache);
        assert!(value.get("permissions").is_none() && value.get("granted").is_none());
    };
    check(&mut gui, 0, 0);
    let storage = library.join("storage");
    let selected = storage.join(&digest);
    let other_digest = "1".repeat(64);
    let other = storage.join(&other_digest);
    let mkdir = |path: &Path| fs::DirBuilder::new().mode(0o700).create(path).unwrap();
    for path in [&storage, &selected, &other] {
        mkdir(path);
    }
    let data = selected.join("data.enc");
    let cache = selected.join("cache.enc");
    let other_data = other.join("data.enc");
    let unowned = selected.join("unowned.enc");
    let private = |path: &Path, size| {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .unwrap()
            .write_all(&vec![0x96; size])
            .unwrap();
    };
    private(&data, 35);
    private(&cache, 19);
    private(&other_data, 41);
    private(&unowned, 23);
    let package_dir = library.join("packages").join(&digest);
    let installed_manifest = fs::read(package_dir.join("plugin.json")).unwrap();
    check(&mut gui, 35, 19);
    let workspace = fs::File::open(&package_dir).unwrap();
    workspace.lock_shared().unwrap();
    assert_eq!(gui.request(clear("data"))["code"], "plugin_storage_in_use");
    check(&mut gui, 35, 19);
    workspace.unlock().unwrap();
    drop(workspace);

    let cleared = gui.request(clear("cache"));
    assert_eq!(cleared["status"], "plugin_storage", "{cleared}");
    assert_eq!(cleared["dataBytes"], 35);
    assert!(!cache.exists());
    symlink(&other_data, &cache).unwrap();
    assert_eq!(
        gui.request(clear("cache"))["code"],
        "plugin_storage_invalid"
    );
    assert!(fs::symlink_metadata(&cache).unwrap().is_symlink());
    fs::remove_file(&cache).unwrap();
    fs::hard_link(&other_data, &cache).unwrap();
    assert_eq!(
        gui.request(clear("cache"))["code"],
        "plugin_storage_invalid"
    );
    assert!(cache.exists());
    fs::remove_file(&cache).unwrap();

    let parked = storage.join("parked");
    fs::rename(&selected, &parked).unwrap();
    symlink(&other, &selected).unwrap();
    assert_eq!(gui.request(clear("data"))["code"], "plugin_storage_invalid");
    fs::remove_file(&selected).unwrap();
    fs::rename(&parked, &selected).unwrap();

    private(&cache, 19);
    assert_eq!(gui.request(clear("data"))["dataBytes"], 0);
    assert!(!data.exists());
    check(&mut gui, 0, 19);
    let missing = gui.request(json!({
        "operation":"plugin_clear_storage", "sha256":other_digest, "kind":"data",
    }));
    assert_eq!(missing["status"], "error");
    assert_eq!(fs::read(other_data).unwrap(), vec![0x96; 41]);
    assert_eq!(fs::read(unowned).unwrap(), vec![0x96; 23]);
    assert_eq!(
        fs::read(package_dir.join("plugin.json")).unwrap(),
        installed_manifest
    );
    gui.finish();
}

#[test]
fn reviewing_an_approval_retires_the_widget_and_only_confirmation_replaces_the_decision() {
    let pki = pki::Pki::new();
    let library = pki.record_path("library");
    let record = library.join("permissions/decisions.enc");
    let mut gui = spawn(&library, &[0; 32]);
    gui.start();
    let digest = gui.install_fixture();
    let enable = json!({"operation":"plugin_enable", "sha256":digest});
    let review = json!({"operation":"plugin_enable", "sha256":digest, "review":true});
    let allow = |request: &Value, remember| {
        json!({
            "operation":"consent", "widgetId":request["widgetId"],
            "selected":["host.echo"], "remember":remember,
        })
    };
    let request = gui.request(enable.clone());
    assert_eq!(request["status"], "consent");
    gui.send(allow(&request, true));
    let remembered = gui.commit();
    let view = gui.receive();
    assert_eq!(view["status"], "view");
    let original_record = fs::read(&record).unwrap();

    let request = gui.request(review.clone());
    assert_eq!(request["status"], "consent");
    assert_eq!(request["canRemember"], true);
    assert_eq!(request["granted"], json!(["host.echo"]));
    assert_eq!(request["remembered"], true);
    assert_eq!(
        gui.request(json!({"operation":"action", "widgetId":view["widgetId"],
            "revision":view["revision"], "action":"increment"}))["code"],
        "gui_widget_stale",
    );
    assert_eq!(gui.request(allow(&view, true))["code"], "gui_widget_stale",);
    assert_eq!(
        gui.request(
            json!({"operation":"consent", "widgetId":request["widgetId"],
            "selected":null})
        )["status"],
        "declined",
    );
    assert_eq!(fs::read(&record).unwrap(), original_record);
    assert_eq!(gui.request(enable.clone())["remembered"], true);

    let request = gui.request(review.clone());
    let mut invalid = allow(&request, true);
    invalid["selected"] = json!(["host.echo", "host.echo"]);
    assert_eq!(
        gui.request(invalid)["code"],
        "gui_consent_selection_invalid"
    );
    assert_eq!(fs::read(&record).unwrap(), original_record);

    let request = gui.request(review.clone());
    gui.send(allow(&request, false));
    let session_only = gui.commit();
    assert_ne!(session_only, remembered);
    assert_eq!(gui.receive()["status"], "view");
    let request = gui.request(review.clone());
    assert_eq!(request["status"], "consent");
    assert_eq!(request["granted"], json!(["host.echo"]));
    assert!(request.get("remembered").is_none());
    assert_eq!(
        gui.request(json!({"operation":"close", "widgetId":request["widgetId"]}))["status"],
        "ready"
    );
    let reused = gui.request(enable.clone());
    assert_eq!(reused["status"], "view");
    assert!(reused.get("remembered").is_none());
    gui.finish();

    let mut reopened = spawn(&library, &session_only);
    reopened.start();
    let request = reopened.request(review);
    assert_eq!(request["granted"], json!([]));
    assert!(request.get("remembered").is_none());
    assert_eq!(reopened.request(enable)["status"], "consent");
    reopened.finish();
}
