//! Explicit protected-data load profiles. These clients share the test process;
//! external process-tree measurements therefore include the load generator.
//! No profile changes production limits or retries an uncertain operation.

use super::range_tests::{assert_ciphertext, assert_tls, binary_record, seeded_server};
use super::*;
use ekdys_storage::Compression;
use std::{collections::VecDeque, sync::Barrier};

const SUMMARY: &str = "protected_data_load_observation";
const SMALL_VALUE: &str = "synthetic protected data load record";
const LATE_US: u64 = 10_000;

mod load_io;
mod mixed_load_tests;

use load_io::LoadIo;

fn small_value(subject: u8, revision: u64) -> String {
    format!("{SMALL_VALUE}; subject:{subject}; revision:{revision}")
}

#[derive(Clone, Copy)]
enum Profile {
    Standard,
    Stress,
    Soak,
}

impl Profile {
    fn name(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Stress => "stress",
            Self::Soak => "soak",
        }
    }

    fn seconds(self) -> u64 {
        match self {
            Self::Standard => 10,
            Self::Stress => 5,
            Self::Soak => 60,
        }
    }

    fn rate(self) -> u64 {
        if self.is_stress() { 128 } else { 8 }
    }

    fn is_stress(self) -> bool {
        matches!(self, Self::Stress)
    }
}

#[derive(Default)]
struct Report {
    planned: u64,
    send_attempts: u64,
    success: u64,
    rejected: u64,
    unknown: u64,
    not_started: u64,
    late: u64,
    max_late_us: u64,
    reconnect_attempts: u64,
    reconnect_success: u64,
    reconnect_failures: Vec<&'static str>,
    send_attempts_after_window: u64,
    started_each_second: Vec<u64>,
    latency_us: Vec<u64>,
    errors: Vec<&'static str>,
    wal_high_water_bytes: u64,
}

impl Report {
    fn json(&self) -> Value {
        json!({"planned":self.planned,"send_attempts":self.send_attempts,"success":self.success,
            "rejected":self.rejected,"unknown":self.unknown,
            "not_started":self.not_started,"late_over_10ms":self.late,
            "max_late_us":self.max_late_us,"reconnect_attempts":self.reconnect_attempts,
            "reconnect_success":self.reconnect_success,
            "reconnect_failures":self.reconnect_failures,"send_attempts_after_window":self.send_attempts_after_window,
            "started_each_second":self.started_each_second,
            "p50_us":percentile(&self.latency_us,50),
            "p99_us":percentile(&self.latency_us,99),
            "max_us":self.latency_us.iter().max(),
            "latency_us":self.latency_us,"errors":self.errors,
            "wal_high_water_bytes":self.wal_high_water_bytes})
    }
}

struct Pending {
    id: u64,
    due: Instant,
    expected: Value,
}

fn percentile(samples: &[u64], rank: usize) -> Option<u64> {
    if samples.is_empty() {
        return None;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    Some(sorted[(sorted.len() * rank).div_ceil(100) - 1])
}

fn micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap()
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn size(path: &Path) -> std::io::Result<u64> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(metadata.len()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(error),
    }
}

fn read_timeout(client: &mut DataClient, duration: Duration) {
    client
        .socket
        .get_mut()
        .sock
        .set_read_timeout(Some(duration))
        .unwrap();
}

/// Reconnection authenticates the existing session, consumes its fresh floor,
/// and sends only later planned operations. No pending message is replayed.
fn reconnect(fixture: &Fixture, cookie: &str) -> Result<DataClient, &'static str> {
    let (mut socket, _) = tungstenite::client(
        fixture.websocket_request(cookie),
        fixture.tls_with(fixture.client.clone(), "localhost"),
    )
    .map_err(|_| "reconnect_handshake_failed")?;
    let text = socket
        .read()
        .map_err(|_| "reconnect_snapshot_missing")?
        .into_text()
        .map_err(|_| "reconnect_snapshot_not_text")?;
    let snapshot = parse_json(&text).map_err(|_| "reconnect_snapshot_invalid")?;
    if snapshot["kind"] != "snapshot" || snapshot["view"]["input"]["id"] != "record" {
        return Err("reconnect_snapshot_invalid");
    }
    let id = snapshot["requestFloor"]
        .as_u64()
        .ok_or("reconnect_floor_invalid")?;
    let mut client = DataClient {
        socket,
        snapshot,
        id,
    };
    assert_tls(&client);
    read_timeout(&mut client, Duration::from_millis(1));
    Ok(client)
}

fn run_client(
    fixture: &Fixture,
    identity: (u8, String),
    mut client: DataClient,
    profile: Profile,
    start: Instant,
    barrier: &Barrier,
    wal: &Path,
) -> Report {
    let (subject, cookie) = identity;
    let mut output = LoadIo::new(&mut client).unwrap();
    let mut current = Some(client);
    let planned = profile.rate() * profile.seconds();
    let mut report = Report {
        planned,
        started_each_second: vec![0; usize::try_from(profile.seconds()).unwrap()],
        latency_us: Vec::with_capacity(usize::try_from(planned).unwrap()),
        ..Report::default()
    };
    let mut pending = VecDeque::<Pending>::new();
    let mut next = 0;
    let mut revision = u64::from(subject) + 1;
    let mut reconnect_after = start;
    let end = start + Duration::from_secs(profile.seconds());
    let drain_until = end + Duration::from_secs(2);
    barrier.wait();
    loop {
        let now = Instant::now();
        if now >= drain_until {
            report.unknown += u64::try_from(pending.len()).unwrap();
            pending.clear();
            report.not_started += planned - next;
            break;
        }
        if let Some(client) = current.as_mut()
            && output.flush(&mut client.socket).is_err()
        {
            report.unknown += u64::try_from(pending.len()).unwrap();
            pending.clear();
            output.abandon();
            current = None;
            reconnect_after =
                start + Duration::from_secs(Instant::now().duration_since(start).as_secs() + 1);
        }
        if profile.is_stress() && current.is_none() && now >= reconnect_after && now < end {
            report.reconnect_attempts += 1;
            reconnect_after = now + Duration::from_secs(1);
            match reconnect(fixture, &cookie) {
                Ok(mut client) => {
                    output = LoadIo::new(&mut client).unwrap();
                    report.reconnect_success += 1;
                    current = Some(client);
                }
                Err(error) => {
                    // The previous lease may still be closing. This is a
                    // bounded failed attempt, never permission to replay.
                    report.reconnect_failures.push(error);
                }
            }
        }
        if next < planned && !output.is_blocked() {
            let due = start + Duration::from_nanos(next * 1_000_000_000 / profile.rate());
            if Instant::now() >= due {
                let late_us = micros(Instant::now().duration_since(due));
                report.late += u64::from(late_us > LATE_US);
                report.max_late_us = report.max_late_us.max(late_us);
                if let Some(client) = current.as_mut() {
                    client.id += 1;
                    let write = !profile.is_stress() && next % 2 == 0;
                    let operation = if write {
                        let expected = revision.to_string();
                        revision += 1;
                        json!({"operation":"write","expected":expected,"value":small_value(subject,revision)})
                    } else {
                        json!({"operation":"read"})
                    };
                    let expected = if write {
                        json!({"version":1,"kind":"data_result","id":client.id,
                            "status":"committed","operation":"write",
                            "revision":revision.to_string(),"value":null})
                    } else {
                        json!({"version":1,"kind":"data_result","id":client.id,
                            "status":"read","operation":"read",
                            "revision":revision.to_string(),"value":small_value(subject,revision)})
                    };
                    let text = json!({"version":1,"kind":"data","id":client.id,
                        "revision":client.snapshot["revision"],
                        "inputRevision":client.snapshot["inputRevision"],
                        "action":"record","value":operation.to_string()})
                    .to_string();
                    report.send_attempts += 1;
                    let second =
                        usize::try_from(Instant::now().duration_since(start).as_secs()).unwrap();
                    if let Some(count) = report.started_each_second.get_mut(second) {
                        *count += 1;
                    } else {
                        report.send_attempts_after_window += 1;
                    }
                    pending.push_back(Pending {
                        id: client.id,
                        due,
                        expected,
                    });
                    if output
                        .send(&mut client.socket, client.id, Message::Text(text.into()))
                        .is_err()
                    {
                        report.unknown += u64::try_from(pending.len()).unwrap();
                        pending.clear();
                        output.abandon();
                        current = None;
                        reconnect_after = start
                            + Duration::from_secs(
                                Instant::now().duration_since(start).as_secs() + 1,
                            );
                    }
                } else {
                    report.not_started += 1;
                }
                next += 1;
            }
        }
        let mut read_blocked = false;
        if let Some(client) = current.as_mut() {
            match client.socket.read() {
                Ok(Message::Text(text)) => {
                    let Some(expected) = pending.pop_front() else {
                        report.errors.push("unsolicited_data_receipt");
                        continue;
                    };
                    match parse_json(&text) {
                        Ok(value) if value == expected.expected => {
                            // Count the required receipt validation in latency.
                            let elapsed = Instant::now();
                            report.success += 1;
                            report
                                .latency_us
                                .push(micros(elapsed.duration_since(expected.due)));
                        }
                        Ok(value)
                            if value["kind"] == "data_result"
                                && value["id"] == expected.id
                                && value["status"] == "rejected" =>
                        {
                            report.rejected += 1;
                            report.errors.push("unexpected_explicit_data_rejection");
                        }
                        _ => {
                            report.unknown += 1;
                            report.errors.push("mismatched_or_invalid_data_receipt");
                        }
                    }
                    match size(wal) {
                        Ok(bytes) => {
                            report.wal_high_water_bytes = report.wal_high_water_bytes.max(bytes)
                        }
                        Err(_) => report.errors.push("wal_observation_failed"),
                    }
                }
                Err(tungstenite::Error::Io(error))
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    read_blocked = true
                }
                Ok(Message::Close(_)) | Err(_) => {
                    report.unknown += u64::try_from(pending.len()).unwrap();
                    pending.clear();
                    output.abandon();
                    current = None;
                    reconnect_after = start
                        + Duration::from_secs(Instant::now().duration_since(start).as_secs() + 1);
                }
                Ok(_) => report.errors.push("unexpected_nontext_data_receipt"),
            }
        } else {
            thread::sleep(Duration::from_millis(1));
        }
        if next == planned && pending.is_empty() {
            break;
        }
        if read_blocked && let Some(client) = current.as_ref() {
            let mut deadline = drain_until;
            if !output.is_blocked() && next < planned {
                deadline = deadline
                    .min(start + Duration::from_nanos(next * 1_000_000_000 / profile.rate()));
            }
            if let Some(write_deadline) = output.deadline() {
                deadline = deadline.min(write_deadline);
            }
            if output
                .wait_ready(
                    &client.socket.get_ref().sock,
                    output.is_blocked() || client.socket.get_ref().conn.wants_write(),
                    deadline,
                )
                .is_err()
            {
                report.errors.push("data_load_readiness_failed");
                report.unknown += u64::try_from(pending.len()).unwrap();
                pending.clear();
                report.not_started += planned - next;
                break;
            }
        }
    }
    if let Some(mut client) = current {
        client.socket.get_ref().sock.set_nonblocking(false).unwrap();
        read_timeout(&mut client, Duration::from_secs(2));
        if client.socket.close(None).is_err()
            || !matches!(client.socket.read(), Ok(Message::Close(_)))
        {
            report.errors.push("client_close_unconfirmed");
        }
    }
    report
}

fn download(client: &mut DataClient, value: &[u8], case: &str, revision: &str) -> Value {
    let start = Instant::now();
    let mut samples = Vec::with_capacity(8);
    let mut restored = Zeroizing::new(Vec::with_capacity(value.len()));
    let mut receipt_bytes = 0;
    for offset in (0..value.len()).step_by(8_192) {
        let piece_start = Instant::now();
        let (result, bytes) = client.request_with_size(json!({"operation":"read_range",
            "expected":if offset == 0 { None } else { Some(revision) },
            "offset":offset,"length":8_192}));
        samples.push(micros(piece_start.elapsed()));
        receipt_bytes += bytes;
        assert_eq!(result["status"], "range");
        assert_eq!(result["revision"], revision);
        assert_eq!(result["totalBytes"], value.len());
        assert_eq!(result["offset"], offset);
        let encoded = result["value"].as_str().unwrap();
        let piece = Zeroizing::new(data_encoding::BASE64.decode(encoded.as_bytes()).unwrap());
        assert_eq!(piece.as_slice(), &value[offset..offset + 8_192]);
        assert_eq!(data_encoding::BASE64.encode(&piece), encoded);
        restored.extend_from_slice(&piece);
    }
    assert_eq!(restored.as_slice(), value);
    json!({"case":case,"original_bytes":value.len(),"pieces":8,
        "total_us":micros(start.elapsed()),"piece_us":samples,"receipt_bytes":receipt_bytes})
}

fn run(profile: Profile) {
    let records = EncryptedRecords::new();
    let repeated = Zeroizing::new(vec![b'x'; ekdys_storage::MAX_RECORD_BYTES]);
    let binary = binary_record();
    let server = seeded_server(&records, &repeated, Some(&binary), Compression::IfSmaller);
    let cookie_a = server.fixture.login_subject(1);
    let cookie_b = server.fixture.login_subject(2);
    let mut alice = reconnect(&server.fixture, &cookie_a).unwrap();
    let mut bob = reconnect(&server.fixture, &cookie_b).unwrap();
    read_timeout(&mut alice, Duration::from_secs(2));
    read_timeout(&mut bob, Duration::from_secs(2));
    let repeated_observation = download(&mut alice, &repeated, "trusted_lz4_64k", "1");
    let binary_observation = download(&mut bob, &binary, "incompressible_raw_64k", "2");
    alice.expect_write(Some("1"), &small_value(1, 2), "2");
    bob.expect_write(Some("2"), &small_value(2, 3), "3");
    // Preparation must not consume the first measured message-rate window.
    thread::sleep(Duration::from_millis(1_050));
    let before = server.metrics();
    let wal = sidecar(&records.path(), "-wal");
    let start = Instant::now() + Duration::from_millis(100);
    let tracing = std::env::var_os("EKDYS_TEST_REQUEST_TRACE").is_some();
    if tracing {
        server.fixture.shared.metrics.trace().enable(start, 4096);
    }
    let barrier = Barrier::new(3);
    let reports = thread::scope(|scope| {
        let first = scope.spawn(|| {
            run_client(
                &server.fixture,
                (1, cookie_a),
                alice,
                profile,
                start,
                &barrier,
                &wal,
            )
        });
        let second = scope.spawn(|| {
            run_client(
                &server.fixture,
                (2, cookie_b),
                bob,
                profile,
                start,
                &barrier,
                &wal,
            )
        });
        barrier.wait();
        [first.join().unwrap(), second.join().unwrap()]
    });
    let after = server.metrics();
    let samples = reports
        .iter()
        .flat_map(|report| report.latency_us.iter().copied())
        .collect::<Vec<_>>();
    let mut observation = json!({"profile":profile.name(),"build":if cfg!(debug_assertions) {"debug"} else {"release"},
        "duration_seconds":profile.seconds(),"offered_per_second":profile.rate()*2,
        "generator":"two fixed-arrival clients; latency includes scheduling lateness and exact receipt validation",
        "resource_scope":"test process includes clients and server; external sampler includes visible workers",
        "compressed_download":repeated_observation,"raw_download":binary_observation,
        "clients":[reports[0].json(),reports[1].json()],"p99_us":percentile(&samples,99),
        "max_us":samples.iter().max(),"metrics_before":before,"metrics_after":after});
    if tracing {
        observation["request_trace"] =
            serde_json::to_value(server.fixture.shared.metrics.trace().snapshot()).unwrap();
    }
    println!("{SUMMARY} {observation}");
    // Explicit new operations reconcile every subject after load. Stress sends
    // only reads, so uncertainty cannot be hidden by a subsequent automatic write.
    let mut alice = DataClient::new(&server, 1);
    let mut bob = DataClient::new(&server, 2);
    let planned_writes = if profile.is_stress() {
        0
    } else {
        profile.rate() * profile.seconds() / 2
    };
    let mut revisions = Vec::with_capacity(2);
    for (subject, client) in [(1, &mut alice), (2, &mut bob)] {
        let result = client.request(json!({"operation":"read"}));
        let revision = result["revision"].as_str().unwrap().parse::<u64>().unwrap();
        let initial = u64::from(subject) + 1;
        assert!((initial..=initial + planned_writes).contains(&revision));
        assert_eq!(
            result,
            json!({"version":1,"kind":"data_result","id":client.id,
            "status":"read","operation":"read","revision":revision.to_string(),
            "value":small_value(subject,revision)})
        );
        revisions.push(revision);
    }
    let revision = revisions[0];
    assert_eq!(
        server.action(ControlAction::RevokeApplication(Capability::StorageWrite)),
        "control_ok"
    );
    alice.expect_rejected(
        json!({"operation":"write","expected":revision.to_string(),"value":ALICE_UPDATED}),
        "permission_denied",
    );
    assert_eq!(
        server.action(ControlAction::ApproveApplication(Capability::StorageWrite)),
        "control_ok"
    );
    alice.expect_write(
        Some(&revision.to_string()),
        ALICE_UPDATED,
        &(revision + 1).to_string(),
    );
    alice.expect_read(Some(&(revision + 1).to_string()), Some(ALICE_UPDATED));
    bob.expect_read(
        Some(&revisions[1].to_string()),
        Some(&small_value(2, revisions[1])),
    );
    alice.close();
    bob.close();
    let connection_failures = after["network"]["connection_failed"].as_u64().unwrap();
    assert_eq!(
        server.fixture.shared.metrics.snapshot().connection_failed,
        connection_failures,
        "postflight_connection_failure"
    );
    server.finish_with_connection_failures(connection_failures);
    let reopen_start = Instant::now();
    let mut reopened = engine(StartupAuthorization::AwaitingConsent);
    reopened
        .open_storage(&records.path(), records.key(), records.context.clone())
        .unwrap();
    let recovered = DataServer::new(reopened);
    assert_eq!(
        recovered.command("start app"),
        "control_rejected permission_denied"
    );
    assert_eq!(
        recovered.action(ControlAction::ApproveApplication(Capability::AppHandle)),
        "control_ok"
    );
    assert_eq!(recovered.command("start app"), "control_ok");
    let mut alice = DataClient::new(&recovered, 1);
    alice.expect_rejected(json!({"operation":"read"}), "permission_denied");
    assert_eq!(
        recovered.action(ControlAction::ApproveApplication(Capability::StorageRead)),
        "control_ok"
    );
    alice.expect_read(Some(&(revision + 1).to_string()), Some(ALICE_UPDATED));
    let mut bob = DataClient::new(&recovered, 2);
    bob.expect_read(
        Some(&revisions[1].to_string()),
        Some(&small_value(2, revisions[1])),
    );
    alice.close();
    bob.close();
    recovered.finish();
    let new_owner_recovery_us = micros(reopen_start.elapsed());
    let wal_after_close = size(&wal).unwrap();
    let shm_after_close = size(&sidecar(&records.path(), "-shm")).unwrap();
    println!(
        "{SUMMARY} {}",
        json!({"profile":profile.name(),"stage":"shutdown",
        "wal_after_close_bytes":wal_after_close,"shm_after_close_bytes":shm_after_close,
        "main_bytes":size(&records.path()).unwrap(),"reconciled_revisions":revisions,
        "new_owner_recovery_us":new_owner_recovery_us,
        "recovery":"fresh explicit reads, revoke, renewed approval and CAS; new Engine reopen, fresh AppHandle and StorageRead approval, exact two-subject readback passed"})
    );
    assert_eq!(wal_after_close, 0);
    assert_eq!(shm_after_close, 0);
    assert_ciphertext(&records);
    let ciphertext = fs::read(records.path()).unwrap();
    assert!(
        !ciphertext
            .windows(SMALL_VALUE.len())
            .any(|bytes| bytes == SMALL_VALUE.as_bytes())
    );
    // Qualification follows recovery and explicit close even if a performance
    // or accounting condition fails. The original measurements remain above.
    for report in &reports {
        assert_eq!(report.planned, report.send_attempts + report.not_started);
        assert_eq!(
            report.send_attempts,
            report.success + report.rejected + report.unknown
        );
        assert!(report.errors.is_empty(), "protected_data_load_errors");
        assert!(
            report.started_each_second.iter().all(|count| *count > 0),
            "load_generator_stopped_pressure"
        );
        assert!(report.reconnect_attempts <= profile.seconds() + 2);
        if !profile.is_stress() {
            assert_eq!(report.not_started + report.unknown + report.rejected, 0);
            assert_eq!(report.success, report.planned);
        }
    }
    let delta = |key: &str| {
        after["network"][key].as_u64().unwrap() - before["network"][key].as_u64().unwrap()
    };
    for key in [
        "input_queue_full",
        "input_queue_disconnected",
        "tls_failed",
        "accept_rate_rejected",
        "connection_limit_rejected",
        "inbound_byte_rate_rejected",
    ] {
        assert_eq!(delta(key), 0, "unexpected_network_boundary: {key}");
    }
    for queue in ["actor_queue", "outbound_queue"] {
        assert_eq!(
            after[queue]["full"], before[queue]["full"],
            "unexpected full queue: {queue}"
        );
    }
    if profile.is_stress() {
        assert!(delta("message_rate_rejected") > 0);
        assert_eq!(delta("connection_failed"), delta("message_rate_rejected"));
    } else {
        assert_eq!(delta("message_rate_rejected"), 0);
        assert_eq!(delta("connection_failed"), 0);
        assert!(
            percentile(&samples, 99).unwrap() <= 20_000,
            "small_data_p99_exceeded_20ms"
        );
        assert!(
            *samples.iter().max().unwrap() <= 100_000,
            "small_data_max_exceeded_100ms"
        );
    }
}

#[test]
#[ignore = "explicit protected-data standard profile; requires the exact built worker"]
fn authenticated_wss_protected_data_standard_load() {
    run(Profile::Standard);
}

#[test]
#[ignore = "explicit protected-data overload profile; requires the exact built worker"]
fn authenticated_wss_protected_data_stress_load() {
    run(Profile::Stress);
}

#[test]
#[ignore = "explicit 60-second protected-data sustained profile; requires the exact built worker"]
fn authenticated_wss_protected_data_soak_load() {
    run(Profile::Soak);
}
