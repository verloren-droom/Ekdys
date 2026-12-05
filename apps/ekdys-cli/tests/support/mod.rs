#[path = "../../../../tests/support/peer_pki.rs"]
mod pki;
use ekdys_cli::peers::{Control, Listener};
pub use pki::{Pki, SCOPE, hash};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddrV4},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;
type ResultBody = Result<Zeroizing<Vec<u8>>, &'static str>;

// Report only known worker causes from bounded CLI diagnostics. The raw stderr
// digest remains available; arbitrary output and callback text stay out of logs.
fn static_diagnostic(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes)
        .ok()
        .filter(|s| s.len() <= 1024)?;
    let lines: Vec<_> = text.lines().collect();
    let code = *lines.last()?;
    if code.is_empty()
        || code.len() > 128
        || !code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
    {
        return None;
    }
    if lines.len() == 1 {
        return Some(code.into());
    }
    if lines.len() != 2 {
        return None;
    }
    let value: serde_json::Value =
        serde_json::from_str(lines[0].strip_prefix("worker_interaction ")?).ok()?;
    let cause = &value["cause"];
    let stage = cause["stage"].as_str()?;
    if !matches!(
        stage,
        "prepare"
            | "spawn"
            | "request_write"
            | "request_read"
            | "request_validation"
            | "host_exchange"
            | "reply_write"
            | "response_read"
            | "response_eof"
            | "worker_exit"
            | "response_validation"
            | "cleanup"
            | "after_cleanup"
    ) {
        return None;
    }
    let reason = cause["code"].as_str()?;
    if !matches!(
        reason,
        "worker_invalid_limits"
            | "source_too_large"
            | "invalid_input"
            | "worker_unsupported"
            | "worker_spawn"
            | "worker_transport"
            | "worker_protocol"
            | "worker_exited"
            | "worker_limits_unavailable"
            | "worker_deadline_exceeded"
            | "worker_cancelled"
            | "worker_cleanup_failed"
            | "invalid_limits"
            | "input_too_large"
            | "runtime_backend_unavailable"
            | "runtime_initialization"
            | "script_execution"
            | "missing_handler"
            | "async_unsupported"
            | "output_too_large"
            | "invalid_output"
            | "deadline_exceeded"
            | "host_exchange_failed"
    ) {
        return None;
    }
    let mut diagnostic = format!("{code}; worker_stage={stage}; worker_cause={reason}");
    // Numeric worker-local checkpoints help distinguish evaluation cost from
    // parent startup time without exposing arbitrary stderr or plugin text.
    if let Ok(worker) =
        serde_json::from_value::<ekdys_executor::WorkerReport>(value["worker"].clone())
        && worker.limits_applied_us <= worker.request_read_us
        && worker.request_read_us <= worker.evaluation_finished_us
    {
        diagnostic.push_str(&format!(
            "; worker_limits_us={}; worker_request_us={}; worker_evaluation_us={}",
            worker.limits_applied_us,
            worker.request_read_us - worker.limits_applied_us,
            worker.evaluation_finished_us - worker.request_read_us,
        ));
    }
    Some(diagnostic)
}
pub fn exchange(pki: &Pki, first: &[u8], second: &[u8]) -> (ResultBody, ResultBody) {
    let stop = || false;
    let started = Instant::now();
    let control = Control::new(started, &stop);
    let listener = Listener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0), &control).unwrap();
    let address = listener.local_addr().unwrap();
    let server = pki.pair(1, 0, SCOPE);
    let client = pki.pair(0, 1, SCOPE);
    std::thread::scope(|s| {
        let remote = s.spawn(|| {
            let stop = || false;
            listener.exchange(server, second, &Control::new(started, &stop))
        });
        let result = client.connect(address, "peer.ekdys.test", first, &control);
        (result, remote.join().unwrap())
    })
}
pub struct Cli {
    pub channel: UnixStream,
    address: SocketAddrV4,
    listening: bool,
    child: Option<Child>,
}
struct SdkRecord<'a> {
    path: &'a std::path::Path,
    expected: &'a str,
    device: Option<(&'a str, &'a str)>,
}
impl Cli {
    pub fn event_endpoint(pki: &Pki, extension: bool, count: u32) -> Self {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins");
        let app = root.join("chat-ts");
        let extension = if extension {
            root.join("autoreply-ts").into_os_string()
        } else {
            "-".into()
        };
        let pin = pki.pin(0);
        let crl = hash(&pki.crls);
        let count = count.to_string();
        let mut header = Vec::new();
        for bytes in [&pki.root, &pki.crls, &pki.chain[1], &pki.keys[1]] {
            header.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        }
        Self::record_command(
            &[
                "events".as_ref(),
                app.as_os_str(),
                &extension,
                "127.0.0.1:0".as_ref(),
                pin.as_ref(),
                crl.as_ref(),
                count.as_ref(),
            ],
            &[&header, &pki.root, &pki.crls, &pki.chain[1], &pki.keys[1]],
            "127.0.0.1:0".parse().unwrap(),
            true,
        )
    }
    pub fn approve_events(&mut self, pki: &Pki) -> SocketAddrV4 {
        let mut header = [0; 5];
        self.channel.read_exact(&mut header).unwrap();
        assert_eq!(header[0], 4);
        let length = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
        assert!(length <= 4096);
        let mut bytes = vec![0; length];
        self.channel.read_exact(&mut bytes).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["operation"], "local.events.listen");
        assert_eq!(value["application"]["id"], "dev.ekdys.chat");
        assert_eq!(value["peerSha256"], pki.pin(0));
        assert_eq!(value["authority"], "local");
        assert_eq!(value["deadlineMs"], 15000);
        assert_eq!(value["admission"]["maxAccepted"], 64);
        assert_eq!(value["admission"]["maxPending"], 4);
        assert_eq!(value["admission"]["connectionDeadlineMs"], 3000);
        let mut challenge = [0; 32];
        self.channel.read_exact(&mut challenge).unwrap();
        self.allow(&challenge)
    }
    pub fn event_request(pki: &Pki, address: SocketAddrV4, request: &[u8]) -> Self {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/plugins/peer-ts");
        let pin = pki.pin(1);
        let crl = hash(&pki.crls);
        let address_text = address.to_string();
        let mut header = Vec::new();
        for bytes in [
            &pki.root[..],
            &pki.crls,
            &pki.chain[0],
            &pki.keys[0],
            request,
        ] {
            header.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        }
        Self::record_command(
            &[
                "plugin".as_ref(),
                path.as_os_str(),
                "connect".as_ref(),
                address_text.as_ref(),
                "peer.ekdys.test".as_ref(),
                pin.as_ref(),
                crl.as_ref(),
                ekdys_peer::events::SCOPE.as_ref(),
            ],
            &[
                &header,
                &pki.root,
                &pki.crls,
                &pki.chain[0],
                &pki.keys[0],
                request,
            ],
            address,
            false,
        )
    }
    pub fn approve_event_request(&mut self, pki: &Pki, request: &[u8]) {
        let mut header = [0; 5];
        self.channel.read_exact(&mut header).unwrap();
        assert_eq!(header[0], 4);
        let length = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
        assert!(length <= 4096);
        let mut bytes = vec![0; length];
        self.channel.read_exact(&mut bytes).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["plugin"], "dev.ekdys.peer");
        assert_eq!(value["peerSha256"], pki.pin(1));
        assert_eq!(value["scope"], ekdys_peer::events::SCOPE);
        assert_eq!(value["payloadSha256"], hash(request));
        let mut challenge = [0; 32];
        self.channel.read_exact(&mut challenge).unwrap();
        self.allow(&challenge);
    }
    pub fn event_summary(&mut self) -> serde_json::Value {
        serde_json::from_slice(&self.receive_tag(9)).unwrap()
    }
    /// Actual public async SDK -> trusted adapter -> CLI -> Host -> TLS.
    pub fn sdk(
        pki: &Pki,
        identity: (usize, usize),
        address: SocketAddrV4,
        listening: bool,
        payload: &[u8],
        scenario: &str,
    ) -> Self {
        Self::sdk_inner(pki, identity, address, listening, payload, scenario, None)
    }
    pub fn sdk_paired(
        pki: &Pki,
        address: SocketAddrV4,
        path: &std::path::Path,
        expected: &str,
        scenario: &str,
    ) -> Self {
        Self::sdk_inner(
            pki,
            (0, 1),
            address,
            false,
            b"paired async request",
            scenario,
            Some(SdkRecord {
                path,
                expected,
                device: None,
            }),
        )
    }
    pub fn sdk_device_paired(
        pki: &Pki,
        address: SocketAddrV4,
        path: &std::path::Path,
        expected: &str,
        device: (&str, &str),
        scenario: &str,
    ) -> Self {
        Self::sdk_inner(
            pki,
            (0, 1),
            address,
            false,
            b"paired async request",
            scenario,
            Some(SdkRecord {
                path,
                expected,
                device: Some(device),
            }),
        )
    }
    fn sdk_inner(
        pki: &Pki,
        identity: (usize, usize),
        address: SocketAddrV4,
        listening: bool,
        payload: &[u8],
        scenario: &str,
        record: Option<SdkRecord<'_>>,
    ) -> Self {
        let (local, remote) = identity;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let package = root.join("tests/fixtures/plugins/peer-ts");
        let admitted = ekdys_package::Package::read(&package).unwrap();
        let (mut channel, child_channel) = UnixStream::pair().unwrap();
        channel
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        channel
            .set_write_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        let mut command = Command::new("node");
        command
            .arg(root.join("apps/ekdys-cli/tests/peers/sdk.mjs"))
            .arg(env!("CARGO_BIN_EXE_ekdys-cli"))
            .arg(package)
            .args([
                if listening { "listen" } else { "connect" },
                &address.to_string(),
                &pki.pin(remote),
                &hash(&pki.crls),
                &ekdys_core::encoding::encode_hex(admitted.sha256()),
                scenario,
            ]);
        if let Some(record) = &record {
            command.arg(record.path).arg(record.expected);
            if let Some((key, revision)) = record.device {
                command.arg(key).arg(revision);
            }
        }
        let child = command
            .stdin(Stdio::from(OwnedFd::from(child_channel)))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let fields = [
            &pki.root[..],
            &pki.crls,
            &pki.chain[local],
            if record.is_some() {
                &[7; 32]
            } else {
                &pki.keys[local]
            },
            payload,
        ];
        for b in fields {
            channel.write_all(&(b.len() as u32).to_be_bytes()).unwrap();
        }
        for b in fields {
            channel.write_all(b).unwrap();
        }
        Self {
            channel,
            address,
            listening,
            child: Some(child),
        }
    }
    pub fn sdk_ready(&mut self) -> SocketAddrV4 {
        let mut ready = [0; 7];
        if let Err(error) = self.channel.read_exact(&mut ready) {
            let output = self.finish();
            panic!(
                "synthetic SDK controller: {error}; {:?}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        assert_eq!(ready[0], 2);
        SocketAddrV4::new(
            Ipv4Addr::new(ready[1], ready[2], ready[3], ready[4]),
            u16::from_be_bytes([ready[5], ready[6]]),
        )
    }
    pub fn new(
        pki: &Pki,
        local: usize,
        remote: usize,
        address: SocketAddrV4,
        listening: bool,
        payload: &[u8],
    ) -> Self {
        Self::spawn(
            pki,
            (local, remote),
            address,
            listening,
            payload,
            None,
            &pki.crls,
        )
    }
    pub fn plugin(
        pki: &Pki,
        local: usize,
        remote: usize,
        address: SocketAddrV4,
        listening: bool,
        payload: &[u8],
    ) -> Self {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/plugins/peer-ts");
        Self::spawn(
            pki,
            (local, remote),
            address,
            listening,
            payload,
            Some(&path),
            &pki.crls,
        )
    }
    pub fn isolated(
        pki: &Pki,
        identity: (usize, usize),
        address: SocketAddrV4,
        listening: bool,
        payload: &[u8],
    ) -> Self {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/plugins/peer-async-ts");
        Self::spawn(
            pki,
            identity,
            address,
            listening,
            payload,
            Some(&path),
            &pki.crls,
        )
    }
    fn spawn(
        pki: &Pki,
        identity: (usize, usize),
        address: SocketAddrV4,
        listening: bool,
        payload: &[u8],
        plugin: Option<&std::path::Path>,
        crls: &[u8],
    ) -> Self {
        let (local, remote) = identity;
        let (mut channel, child_channel) = UnixStream::pair().unwrap();
        channel
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        channel
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-cli"));
        command.arg("p2p");
        if let Some(plugin) = plugin {
            command
                .arg(if plugin.ends_with("peer-async-ts") {
                    "worker"
                } else {
                    "plugin"
                })
                .arg(plugin);
        }
        command.args([
            if listening { "listen" } else { "connect" },
            &address.to_string(),
        ]);
        if !listening {
            command.arg("peer.ekdys.test");
        }
        let child = command
            .args([&pki.pin(remote), &hash(crls), SCOPE])
            .stdin(Stdio::from(OwnedFd::from(child_channel)))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        for field in [
            &pki.root[..],
            crls,
            &pki.chain[local],
            &pki.keys[local],
            payload,
        ] {
            channel
                .write_all(&(field.len() as u32).to_be_bytes())
                .unwrap();
        }
        for field in [
            &pki.root[..],
            crls,
            &pki.chain[local],
            &pki.keys[local],
            payload,
        ] {
            channel.write_all(field).unwrap();
        }
        Self {
            channel,
            address,
            listening,
            child: Some(child),
        }
    }
    pub fn record_command(
        args: &[&std::ffi::OsStr],
        secret_fields: &[&[u8]],
        address: SocketAddrV4,
        listening: bool,
    ) -> Self {
        let (mut channel, child_channel) = UnixStream::pair().unwrap();
        channel
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        channel
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_ekdys-cli"))
            .arg("p2p")
            .args(args)
            .stdin(Stdio::from(OwnedFd::from(child_channel)))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        for bytes in secret_fields {
            channel.write_all(bytes).unwrap();
        }
        Self {
            channel,
            address,
            listening,
            child: Some(child),
        }
    }
    pub fn record_proposal(&mut self) -> serde_json::Value {
        serde_json::from_slice(&self.receive_tag(6)).unwrap()
    }
    pub fn confirm_record(&mut self) -> serde_json::Value {
        let mut challenge = [0; 32];
        self.channel.read_exact(&mut challenge).unwrap();
        self.channel.write_all(&challenge).unwrap();
        serde_json::from_slice(&self.receive_tag(7)).unwrap()
    }
    pub fn approve(&mut self) -> SocketAddrV4 {
        let mut challenge = [0; 33];
        self.channel.read_exact(&mut challenge).unwrap();
        assert_eq!(challenge[0], 1);
        self.allow(&challenge[1..])
    }
    pub fn approve_plugin(&mut self, pki: &Pki, remote: usize, body: &[u8]) -> SocketAddrV4 {
        self.approve_plugin_device(pki, remote, body, None)
    }
    pub fn approve_plugin_device(
        &mut self,
        pki: &Pki,
        remote: usize,
        body: &[u8],
        device: Option<&ekdys_cli::peers::device::DeviceDetails>,
    ) -> SocketAddrV4 {
        let mut header = [0; 5];
        if let Err(error) = self.channel.read_exact(&mut header) {
            let mut child = self.child.take().unwrap();
            let status = child.try_wait().unwrap();
            let _ = child.kill();
            let output = child.wait_with_output().unwrap();
            // Only a static CLI error code may be printed. Unexpected output
            // is identified by digest; synthetic protocol bodies stay private.
            let code = static_diagnostic(&output.stderr);
            panic!(
                "peer approval header: {error}; exit_before_cleanup={status:?}; static_code={code:?}; stderr_sha256={}",
                hash(&output.stderr)
            );
        }
        assert_eq!(header[0], 4);
        let length = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
        assert!(length <= 4096);
        let mut data = vec![0; length];
        self.channel.read_exact(&mut data).unwrap();
        let description: serde_json::Value = serde_json::from_slice(&data).unwrap();
        assert_eq!(description["plugin"], "dev.ekdys.peer");
        assert_eq!(description["peerSha256"], pki.pin(remote));
        assert_eq!(description["scope"], SCOPE);
        assert_eq!(description["address"], self.address.to_string());
        assert_eq!(
            description["mode"],
            if self.listening { "listen" } else { "connect" }
        );
        assert_eq!(
            description["serverName"],
            if self.listening {
                serde_json::Value::Null
            } else {
                serde_json::json!("peer.ekdys.test")
            }
        );
        assert_eq!(description["crlSha256"], hash(&pki.crls));
        assert_eq!(description["device"], serde_json::to_value(device).unwrap());
        assert_eq!(description["bytes"], body.len());
        assert_eq!(
            description["payloadSha256"],
            ekdys_core::encoding::encode_hex(
                ring::digest::digest(&ring::digest::SHA256, body).as_ref()
            )
        );
        assert!(!description["packageSha256"].as_str().unwrap().is_empty());
        let mut challenge = [0; 32];
        self.channel.read_exact(&mut challenge).unwrap();
        self.allow(&challenge)
    }
    fn allow(&mut self, challenge: &[u8]) -> SocketAddrV4 {
        self.channel.write_all(challenge).unwrap();
        let mut ready = [0; 7];
        self.channel.read_exact(&mut ready).unwrap();
        assert_eq!(ready[0], 2);
        SocketAddrV4::new(
            Ipv4Addr::new(ready[1], ready[2], ready[3], ready[4]),
            u16::from_be_bytes([ready[5], ready[6]]),
        )
    }
    pub fn receive(&mut self) -> Vec<u8> {
        self.receive_tag(3)
    }
    pub fn receive_plugin(&mut self) -> serde_json::Value {
        serde_json::from_slice(&self.receive_tag(5)).unwrap()
    }
    fn receive_tag(&mut self, tag: u8) -> Vec<u8> {
        let mut header = [0; 5];
        if let Err(error) = self.channel.read_exact(&mut header) {
            let mut child = self.child.take().unwrap();
            let status = child.try_wait().unwrap();
            let _ = child.kill();
            let output = child.wait_with_output().unwrap();
            let code = static_diagnostic(&output.stderr);
            panic!(
                "peer result header tag={tag}: {error}; exit_before_cleanup={status:?}; static_code={code:?}; stderr_sha256={}",
                hash(&output.stderr)
            );
        }
        assert_eq!(header[0], tag);
        let length = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
        assert!(length <= 65536);
        let mut data = vec![0; length];
        self.channel.read_exact(&mut data).unwrap();
        data
    }
    pub fn finish(&mut self) -> Output {
        self.child.take().unwrap().wait_with_output().unwrap()
    }
}
impl Drop for Cli {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
