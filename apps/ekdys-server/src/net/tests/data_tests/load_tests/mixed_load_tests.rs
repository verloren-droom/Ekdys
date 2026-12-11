//! Concurrent record, bounded upload and immutable-event journeys through the
//! original authenticated network, actor, worker, Host and encrypted Store.

use super::*;
use std::collections::BTreeMap;

mod client_request;
mod client_timing;
use client_request::Request;
use client_timing::{Point, Timing, Wait};

const MARKER: &str = "mixed_data_load_observation";
const CHUNK: usize = 4_096;
const PIECE: usize = 8_192;
const UPLOAD_MESSAGES: u64 = 17;
const UPLOAD_INTERVAL: Duration = Duration::from_millis(45);
// Latest user requirement for normal M3 reference loads, 2026-11-14.
// Both bounds apply to each run, retaining original arrivals and every sample.
const P99_BUDGET_US: u64 = 25_000;
const MAX_BUDGET_US: u64 = 25_000;

/// Keep original acceptance failures until the owned recovery journey finishes.
/// An absent event is never repaired or counted as a successful publication.
#[derive(Default)]
struct Checks {
    failures: Vec<String>,
}

impl Checks {
    fn require(&mut self, passed: bool, name: impl Into<String>) {
        if !passed {
            self.failures.push(name.into());
        }
    }

    fn assert_passed(&self) {
        assert!(
            self.failures.is_empty(),
            "mixed_load_failed:{:?}",
            self.failures
        );
    }
}

fn event_key(subject: u8) -> String {
    format!("{subject:032x}")
}

fn event_text(subject: u8) -> String {
    format!("synthetic immutable mixed-load event for subject {subject}")
}

fn event_input(subject: u8) -> String {
    json!({"topic":"notice","payload":{"text":event_text(subject)}}).to_string()
}

fn event_found(id: u64, subject: u8) -> Value {
    json!({"version":1,"kind":"event_result","id":id,"key":event_key(subject),
        "status":"found","topic":"notice","payload":{"text":event_text(subject)}})
}

#[derive(Clone, Copy)]
enum Completion {
    Ordinary,
    Publication,
    Range(usize),
    UploadBegin,
    UploadAppend(usize),
}

struct MixedPending {
    id: u64,
    due: Instant,
    loop_started: Instant,
    ready_observed: Instant,
    send_start: Instant,
    send_complete: Option<Instant>,
    category: &'static str,
    expected: Value,
    completion: Completion,
    timing: Option<Timing>,
}

/// Three slowest successful receipts for this client, using the shared profile
/// clock. A matching executor observation may be absent from its separate slots.
#[derive(Clone, Copy, serde::Serialize)]
struct SlowReceipt {
    id: u64,
    client_thread_id: Option<i32>,
    category: &'static str,
    due_us: u64,
    loop_started_us: u64,
    ready_observed_us: u64,
    send_start_us: u64,
    // A read may itself finish TLS output before returning a receipt. If no
    // flush completion was observed, keep that diagnostic unknown rather than
    // inventing a send timestamp; due-to-receipt timing is always complete.
    send_complete_us: Option<u64>,
    receipt_complete_us: u64,
    latency_us: u64,
    client_timing: Option<Timing>,
}

#[derive(Default)]
struct Category {
    attempts: u64,
    success: u64,
    rejected: u64,
    unknown: u64,
    samples: Vec<u64>,
}

impl Category {
    fn json(&self) -> Value {
        json!({"attempts":self.attempts,"success":self.success,"rejected":self.rejected,
            "unknown":self.unknown,"p50_us":percentile(&self.samples,50),
            "p99_us":percentile(&self.samples,99),"max_us":self.samples.iter().max(),
            "latency_us":self.samples})
    }
}

fn check_normal_latency(category: &Category, mut check: impl FnMut(bool, &'static str)) {
    check(
        percentile(&category.samples, 99).is_some_and(|value| value <= P99_BUDGET_US),
        "mixed_single_message_p99_exceeded_25ms",
    );
    check(
        category
            .samples
            .iter()
            .max()
            .is_some_and(|value| *value <= MAX_BUDGET_US),
        "mixed_single_message_max_exceeded_25ms",
    );
}

struct MixedReport {
    base: Report,
    categories: BTreeMap<&'static str, Category>,
    upload_planned: u64,
    upload_not_started: u64,
    upload_committed: bool,
    upload_elapsed_us: Option<u64>,
    event_confirmed: bool,
    range_masks: [u8; 2],
    full_range_us: [Vec<u64>; 2],
    client_backpressure: u64,
    slowest: [Option<SlowReceipt>; 3],
}

impl MixedReport {
    fn json(&self) -> Value {
        json!({"accounting":self.base.json(),"categories":self.categories.iter()
            .map(|(key,value)|(*key,value.json())).collect::<BTreeMap<_,_>>(),
            "upload_planned":self.upload_planned,"upload_not_started":self.upload_not_started,
            "upload_committed":self.upload_committed,"upload_elapsed_us":self.upload_elapsed_us,
            "event_confirmed":self.event_confirmed,"range_masks":self.range_masks,
            "full_eight_range_cycles_us":self.full_range_us,
            "client_backpressure":self.client_backpressure,"slowest":self.slowest})
    }

    fn observe_receipt(&mut self, mut sample: SlowReceipt) {
        let Some(index) = self.slowest.iter().position(|previous| {
            previous.is_none_or(|previous| sample.latency_us > previous.latency_us)
        }) else {
            return;
        };
        for slot in &mut self.slowest[index..] {
            let Some(previous) = slot.replace(sample) else {
                return;
            };
            sample = previous;
        }
    }

    fn abandon(&mut self, pending: &mut VecDeque<MixedPending>) {
        self.base.unknown += u64::try_from(pending.len()).unwrap();
        for item in pending.drain(..) {
            self.categories.entry(item.category).or_default().unknown += 1;
        }
    }
}

fn publication(client: &DataClient, id: u64, subject: u8) -> Value {
    serde_json::to_value(Request::Publication {
        version: 1,
        operation: "publish",
        id,
        key: event_key(subject),
        revision: &client.snapshot["revision"],
        input_revision: &client.snapshot["inputRevision"],
        action: "record",
        value: event_input(subject),
    })
    .unwrap()
}

fn lookup(id: u64, subject: u8) -> Value {
    serde_json::to_value(Request::Lookup {
        version: 1,
        operation: "lookup",
        id,
        key: event_key(subject),
    })
    .unwrap()
}

fn run_mixed_client(
    fixture: &Fixture,
    identity: (u8, String),
    mut client: DataClient,
    profile: Profile,
    start: Instant,
    barrier: &Barrier,
    data: (&[u8], &[u8], &Path),
) -> MixedReport {
    let (subject, cookie) = identity;
    let timing = std::env::var_os("EKDYS_TEST_CLIENT_TIMING").is_some();
    let client_thread_id = crate::net::trace::native_thread_id();
    let (original, replacement, wal) = data;
    let mut output = LoadIo::new(&mut client).unwrap();
    let mut current = Some(client);
    let planned_main = profile.rate() * profile.seconds();
    let upload_planned = if subject == 2 { UPLOAD_MESSAGES } else { 0 };
    let mut report = MixedReport {
        base: Report {
            planned: planned_main + upload_planned,
            started_each_second: vec![0; usize::try_from(profile.seconds()).unwrap()],
            ..Report::default()
        },
        categories: BTreeMap::new(),
        upload_planned,
        upload_not_started: 0,
        upload_committed: false,
        upload_elapsed_us: None,
        event_confirmed: false,
        range_masks: [0; 2],
        full_range_us: [Vec::new(), Vec::new()],
        client_backpressure: 0,
        slowest: [None; 3],
    };
    let mut pending = VecDeque::<MixedPending>::new();
    let mut main_slot = 0;
    let mut upload_slot = 0;
    let upload_due = start + Duration::from_millis(profile.seconds() * 500);
    let mut upload_started = None;
    let mut upload_id = None;
    let mut upload_offset = 0;
    let mut upload_waiting = false;
    let mut upload_abandoned = false;
    let mut reconnected = false;
    let mut range_cycle_masks = [0u8; 2];
    let mut range_cycle_started = [None; 2];
    let mut reconnect_after = start;
    let end = start + Duration::from_secs(profile.seconds());
    let drain = end + Duration::from_secs(2);
    let mut preceding_wait = None;
    barrier.wait();
    loop {
        let now = Instant::now();
        let loop_started = now;
        let loop_point = Point::now(timing);
        let waited = preceding_wait.take();
        if now >= drain {
            report.abandon(&mut pending);
            report.base.not_started += planned_main - main_slot;
            report.upload_not_started += upload_planned - upload_slot;
            report.base.not_started += upload_planned - upload_slot;
            break;
        }
        if let Some(client) = current.as_mut() {
            match output.flush(&mut client.socket) {
                Ok(Some((id, at))) => {
                    if let Some(request) = pending.iter_mut().find(|request| request.id == id) {
                        request.send_complete = Some(at);
                    }
                }
                Ok(None) => {}
                Err(_) => {
                    report.abandon(&mut pending);
                    output.abandon();
                    current = None;
                    upload_abandoned = upload_slot > 0;
                    upload_waiting = false;
                    reconnect_after = start
                        + Duration::from_secs(Instant::now().duration_since(start).as_secs() + 1);
                }
            }
        }
        if profile.is_stress() && current.is_none() && now >= reconnect_after && now < end {
            report.base.reconnect_attempts += 1;
            reconnect_after = now + Duration::from_secs(1);
            match reconnect(fixture, &cookie) {
                Ok(mut client) => {
                    output = LoadIo::new(&mut client).unwrap();
                    report.base.reconnect_success += 1;
                    current = Some(client);
                    reconnected = true;
                }
                Err(error) => report.base.reconnect_failures.push(error),
            }
        }
        let now = Instant::now();
        let main_due = start + Duration::from_nanos(main_slot * 1_000_000_000 / profile.rate());
        let next_upload_due = upload_due + UPLOAD_INTERVAL * u32::try_from(upload_slot).unwrap();
        let main_ready = main_slot < planned_main && now >= main_due;
        let upload_ready =
            upload_slot < upload_planned && now >= next_upload_due && !upload_waiting;
        if (main_ready || upload_ready) && !output.is_blocked() {
            let uploading = upload_ready && (!main_ready || next_upload_due <= main_due);
            let due = if uploading { next_upload_due } else { main_due };
            let late = micros(Instant::now().duration_since(due));
            report.base.late += u64::from(late > LATE_US);
            report.base.max_late_us = report.base.max_late_us.max(late);
            let can_send =
                current.is_some() && pending.len() < 32 && (!uploading || !upload_abandoned);
            if can_send {
                let client = current.as_mut().unwrap();
                client.id += 1;
                let id = client.id;
                let build_point = Point::now(timing);
                let (message, category, expected, completion) = if uploading {
                    if upload_slot == 0 {
                        upload_id = Some(id);
                        upload_started = Some(Instant::now());
                        (
                            Request::Begin {
                                version: 1,
                                operation: "begin",
                                id,
                                revision: &client.snapshot["revision"],
                                input_revision: &client.snapshot["inputRevision"],
                                action: "record",
                                value: json!({"operation":"write_upload","expected":"2",
                                    "totalBytes":replacement.len()})
                                .to_string(),
                            },
                            "upload_begin",
                            json!({"version":1,"kind":"upload_result","id":id,"uploadId":id,
                            "status":"staged","code":"upload_staged","nextOffset":0,"totalBytes":replacement.len()}),
                            Completion::UploadBegin,
                        )
                    } else {
                        let upload = upload_id.unwrap();
                        let offset = upload_offset;
                        let final_chunk = offset + CHUNK == replacement.len();
                        (
                            Request::Append {
                                version: 1,
                                operation: "append",
                                id,
                                upload_id: upload,
                                offset,
                                value: data_encoding::BASE64
                                    .encode(&replacement[offset..offset + CHUNK]),
                            },
                            if final_chunk {
                                "upload_commit"
                            } else {
                                "upload_append"
                            },
                            if final_chunk {
                                json!({"version":1,"kind":"upload_result","id":id,"uploadId":upload,
                                    "status":"committed","code":"storage_committed","recordRevision":"3"})
                            } else {
                                json!({"version":1,"kind":"upload_result","id":id,"uploadId":upload,
                                    "status":"staged","code":"upload_staged","nextOffset":offset+CHUNK,
                                    "totalBytes":replacement.len()})
                            },
                            Completion::UploadAppend(offset + CHUNK),
                        )
                    }
                } else {
                    let during_upload =
                        subject == 2 && now >= upload_due && !report.upload_committed;
                    if main_slot == 0 || (!reconnected && main_slot % 3 == 1) {
                        (
                            Request::Publication {
                                version: 1,
                                operation: "publish",
                                id,
                                key: event_key(subject),
                                revision: &client.snapshot["revision"],
                                input_revision: &client.snapshot["inputRevision"],
                                action: "record",
                                value: event_input(subject),
                            },
                            "event_publish",
                            json!({"version":1,"kind":"event_result",
                            "id":id,"key":event_key(subject),"status":"committed",
                            "duplicate":main_slot!=0}),
                            Completion::Publication,
                        )
                    } else if main_slot % 3 == 2 || during_upload {
                        (
                            Request::Lookup {
                                version: 1,
                                operation: "lookup",
                                id,
                                key: event_key(subject),
                            },
                            "event_lookup",
                            event_found(id, subject),
                            Completion::Ordinary,
                        )
                    } else {
                        let offset = usize::try_from((main_slot / 3) % 8).unwrap() * PIECE;
                        let revision = match (subject, report.upload_committed) {
                            (1, _) => "1",
                            (_, false) => "2",
                            (_, true) => "3",
                        };
                        let value = if report.upload_committed {
                            replacement
                        } else {
                            original
                        };
                        let category = if subject == 1 {
                            "lz4_range"
                        } else if report.upload_committed {
                            "uploaded_raw_range"
                        } else {
                            "raw_range"
                        };
                        (
                            Request::Data { version: 1, id,
                                revision: &client.snapshot["revision"],
                                input_revision: &client.snapshot["inputRevision"], action: "record",
                                value: json!({"operation":"read_range","expected":revision,"offset":offset,"length":PIECE}).to_string() },
                            category,
                            json!({"version":1,"kind":"data_result","id":id,"status":"range",
                            "operation":"read_range","revision":revision,"totalBytes":value.len(),"offset":offset,
                            "value":data_encoding::BASE64.encode(&value[offset..offset+PIECE])}),
                            Completion::Range(offset / PIECE),
                        )
                    }
                };
                if uploading {
                    upload_waiting = true;
                }
                report.base.send_attempts += 1;
                report.categories.entry(category).or_default().attempts += 1;
                let second =
                    usize::try_from(Instant::now().duration_since(start).as_secs()).unwrap();
                if let Some(count) = report.base.started_each_second.get_mut(second) {
                    *count += 1;
                } else {
                    report.base.send_attempts_after_window += 1;
                }
                let serialize_point = Point::now(timing);
                let text = message.text();
                let send_start = Instant::now();
                let send_point = Point::now(timing);
                pending.push_back(MixedPending {
                    id,
                    due,
                    loop_started,
                    ready_observed: now,
                    send_start,
                    send_complete: None,
                    category,
                    expected,
                    completion,
                    timing: loop_point.map(|began| Timing {
                        preceding_wait: waited,
                        loop_to_build: began.elapsed(build_point.unwrap()),
                        build: build_point.unwrap().elapsed(serialize_point.unwrap()),
                        serialize: serialize_point.unwrap().elapsed(send_point.unwrap()),
                    }),
                });
                match output.send(&mut client.socket, id, Message::Text(text.into())) {
                    Ok(Some((completed_id, at))) => {
                        assert_eq!(completed_id, id);
                        pending.back_mut().unwrap().send_complete = Some(at);
                    }
                    Ok(None) => {}
                    Err(_) => {
                        report.abandon(&mut pending);
                        output.abandon();
                        current = None;
                        upload_abandoned = upload_slot > 0 || uploading;
                        upload_waiting = false;
                        reconnect_after = start
                            + Duration::from_secs(
                                Instant::now().duration_since(start).as_secs() + 1,
                            );
                    }
                }
            } else {
                report.base.not_started += 1;
                if pending.len() >= 32 {
                    report.client_backpressure += 1;
                }
                if uploading {
                    report.upload_not_started += 1;
                    upload_abandoned = true;
                }
            }
            if uploading {
                upload_slot += 1;
            } else {
                main_slot += 1;
            }
        }
        let mut read_blocked = false;
        if let Some(client) = current.as_mut() {
            match client.socket.read() {
                Ok(Message::Text(text)) => {
                    if let Some(expected) = pending.pop_front() {
                        match parse_json(&text) {
                            Ok(value) if value == expected.expected => {
                                // Receipt completion includes strict decoding and
                                // the expected identity and complete body check.
                                let at = Instant::now();
                                report.base.success += 1;
                                let elapsed = micros(at.duration_since(expected.due));
                                report.base.latency_us.push(elapsed);
                                report.observe_receipt(SlowReceipt {
                                    id: expected.id,
                                    client_thread_id,
                                    category: expected.category,
                                    due_us: micros(expected.due.duration_since(start)),
                                    loop_started_us: micros(
                                        expected.loop_started.duration_since(start),
                                    ),
                                    ready_observed_us: micros(
                                        expected.ready_observed.duration_since(start),
                                    ),
                                    send_start_us: micros(
                                        expected.send_start.duration_since(start),
                                    ),
                                    send_complete_us: expected
                                        .send_complete
                                        .map(|at| micros(at.duration_since(start))),
                                    receipt_complete_us: micros(at.duration_since(start)),
                                    latency_us: elapsed,
                                    client_timing: expected.timing,
                                });
                                let category =
                                    report.categories.entry(expected.category).or_default();
                                category.success += 1;
                                category.samples.push(elapsed);
                                match expected.completion {
                                    Completion::Publication => report.event_confirmed = true,
                                    Completion::Range(piece) => {
                                        let generation = usize::from(report.upload_committed);
                                        report.range_masks[generation] |= 1 << piece;
                                        if range_cycle_started[generation].is_none() {
                                            range_cycle_started[generation] = Some(expected.due);
                                        }
                                        range_cycle_masks[generation] |= 1 << piece;
                                        if range_cycle_masks[generation] == 255 {
                                            report.full_range_us[generation].push(micros(
                                                at.duration_since(
                                                    range_cycle_started[generation].take().unwrap(),
                                                ),
                                            ));
                                            range_cycle_masks[generation] = 0;
                                        }
                                    }
                                    Completion::UploadBegin => upload_waiting = false,
                                    Completion::UploadAppend(offset) => {
                                        upload_waiting = false;
                                        upload_offset = offset;
                                        if offset == replacement.len() {
                                            report.upload_committed = true;
                                            report.upload_elapsed_us = Some(micros(
                                                at.duration_since(upload_started.unwrap()),
                                            ));
                                        }
                                    }
                                    Completion::Ordinary => {}
                                }
                            }
                            Ok(value)
                                if value["id"] == expected.id && value["status"] == "rejected" =>
                            {
                                report.base.rejected += 1;
                                report
                                    .categories
                                    .entry(expected.category)
                                    .or_default()
                                    .rejected += 1;
                                report
                                    .base
                                    .errors
                                    .push("unexpected_explicit_mixed_rejection");
                                if matches!(
                                    expected.completion,
                                    Completion::UploadBegin | Completion::UploadAppend(_)
                                ) {
                                    upload_abandoned = true;
                                    upload_waiting = false;
                                }
                            }
                            _ => {
                                report.base.unknown += 1;
                                report
                                    .categories
                                    .entry(expected.category)
                                    .or_default()
                                    .unknown += 1;
                                report
                                    .base
                                    .errors
                                    .push("mixed_receipt_body_or_identity_mismatch");
                            }
                        }
                    } else {
                        report.base.errors.push("unsolicited_mixed_receipt");
                    }
                    match size(wal) {
                        Ok(bytes) => {
                            report.base.wal_high_water_bytes =
                                report.base.wal_high_water_bytes.max(bytes)
                        }
                        Err(_) => report.base.errors.push("wal_observation_failed"),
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
                    report.abandon(&mut pending);
                    output.abandon();
                    current = None;
                    upload_abandoned = upload_slot > 0;
                    upload_waiting = false;
                    reconnect_after = start
                        + Duration::from_secs(Instant::now().duration_since(start).as_secs() + 1);
                }
                Ok(_) => report.base.errors.push("unexpected_nontext_mixed_receipt"),
            }
        } else {
            thread::sleep(Duration::from_millis(1));
        }
        if main_slot == planned_main && upload_slot == upload_planned && pending.is_empty() {
            break;
        }
        if read_blocked && let Some(client) = current.as_ref() {
            let mut deadline = drain;
            if !output.is_blocked() {
                if main_slot < planned_main {
                    deadline = deadline.min(
                        start + Duration::from_nanos(main_slot * 1_000_000_000 / profile.rate()),
                    );
                }
                if upload_slot < upload_planned && !upload_waiting {
                    deadline = deadline
                        .min(upload_due + UPLOAD_INTERVAL * u32::try_from(upload_slot).unwrap());
                }
            }
            if let Some(write_deadline) = output.deadline() {
                deadline = deadline.min(write_deadline);
            }
            let wait_entered = Instant::now();
            let wait_point = Point::now(timing);
            let wait_result = output.wait_ready(
                &client.socket.get_ref().sock,
                output.is_blocked() || client.socket.get_ref().conn.wants_write(),
                deadline,
            );
            if let Some(began) = wait_point {
                let returned = Instant::now();
                preceding_wait = Some(Wait {
                    entered_us: micros(wait_entered.duration_since(start)),
                    deadline_us: micros(deadline.saturating_duration_since(start)),
                    returned_us: micros(returned.duration_since(start)),
                    elapsed: began.elapsed(Point::now(true).unwrap()),
                });
            }
            if wait_result.is_err() {
                report.base.errors.push("mixed_load_readiness_failed");
                report.abandon(&mut pending);
                report.base.not_started += planned_main - main_slot + upload_planned - upload_slot;
                report.upload_not_started += upload_planned - upload_slot;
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
            report.base.errors.push("mixed_client_close_unconfirmed");
        }
    }
    report
}

fn exchange_event(client: &mut DataClient, mut request: Value) -> Value {
    client.id += 1;
    request["id"] = json!(client.id);
    client
        .socket
        .send(Message::Text(request.to_string().into()))
        .unwrap();
    let result = DataClient::read(&mut client.socket);
    assert_eq!(result["id"], client.id);
    assert_eq!(result["kind"], "event_result");
    result
}

fn read_whole(client: &mut DataClient, expected: &[u8], revision: &str) {
    let mut whole = Zeroizing::new(Vec::with_capacity(expected.len()));
    for offset in (0..expected.len()).step_by(PIECE) {
        let result = client.request(
            json!({"operation":"read_range","expected":revision,"offset":offset,"length":PIECE}),
        );
        assert_eq!(
            result,
            json!({"version":1,"kind":"data_result","id":client.id,"status":"range",
            "operation":"read_range","revision":revision,"totalBytes":expected.len(),"offset":offset,
            "value":data_encoding::BASE64.encode(&expected[offset..offset+PIECE])})
        );
        let decoded = Zeroizing::new(
            data_encoding::BASE64
                .decode(result["value"].as_str().unwrap().as_bytes())
                .unwrap(),
        );
        whole.extend_from_slice(&decoded);
    }
    assert_eq!(whole.as_slice(), expected);
}

fn reconcile(
    client: &mut DataClient,
    subject: u8,
    original: &[u8],
    replacement: &[u8],
    stage: &str,
    checks: &mut Checks,
) -> (u64, bool) {
    let first =
        client.request(json!({"operation":"read_range","expected":null,"offset":0,"length":PIECE}));
    let revision = first["revision"].as_str().unwrap().parse::<u64>().unwrap();
    let initial = u64::from(subject);
    assert!((initial..=initial + 1).contains(&revision));
    let value = if revision == initial {
        original
    } else {
        replacement
    };
    assert_eq!(
        first,
        json!({"version":1,"kind":"data_result","id":client.id,"status":"range",
        "operation":"read_range","revision":revision.to_string(),"totalBytes":value.len(),"offset":0,
        "value":data_encoding::BASE64.encode(&value[..PIECE])})
    );
    read_whole(client, value, &revision.to_string());
    let found = exchange_event(client, lookup(0, subject));
    let present = found == event_found(client.id, subject);
    checks.require(
        present,
        format!("{stage}:subject{subject}:original_event_not_found"),
    );
    // Only a positively reconciled event can exercise duplicate confirmation.
    // Publishing after missing/unknown would change the state being verified.
    if present {
        let message = publication(client, 0, subject);
        let duplicate = exchange_event(client, message);
        checks.require(
            duplicate
                == json!({"version":1,"kind":"event_result","id":client.id,
                "key":event_key(subject),"status":"committed","duplicate":true}),
            format!("{stage}:subject{subject}:duplicate_not_confirmed"),
        );
    }
    (revision, present)
}

fn run_mixed(profile: Profile) {
    let records = EncryptedRecords::new();
    let repeated = Zeroizing::new(vec![b'm'; ekdys_storage::MAX_RECORD_BYTES]);
    let binary = binary_record();
    let mut replacement = Zeroizing::new(binary.to_vec());
    replacement[0] ^= 0xff;
    let server = seeded_server(&records, &repeated, Some(&binary), Compression::IfSmaller);
    let cookie_a = server.fixture.login_subject(1);
    let cookie_b = server.fixture.login_subject(2);
    let alice = reconnect(&server.fixture, &cookie_a).unwrap();
    let bob = reconnect(&server.fixture, &cookie_b).unwrap();
    let before = server.metrics();
    let executions_before = parse_json(&server.command("executions")).unwrap();
    let wal = sidecar(&records.path(), "-wal");
    let start = Instant::now() + Duration::from_millis(100);
    let tracing = std::env::var_os("EKDYS_TEST_REQUEST_TRACE").is_some();
    if tracing {
        server.fixture.shared.metrics.trace().enable(start, 4096);
    }
    let barrier = Barrier::new(3);
    let reports = thread::scope(|scope| {
        let first = scope.spawn(|| {
            run_mixed_client(
                &server.fixture,
                (1, cookie_a),
                alice,
                profile,
                start,
                &barrier,
                (&repeated, &repeated, &wal),
            )
        });
        let second = scope.spawn(|| {
            run_mixed_client(
                &server.fixture,
                (2, cookie_b),
                bob,
                profile,
                start,
                &barrier,
                (&binary, &replacement, &wal),
            )
        });
        barrier.wait();
        [first.join().unwrap(), second.join().unwrap()]
    });
    let after = server.metrics();
    let executions_after = parse_json(&server.command("executions")).unwrap();
    let mut observation = json!({"profile":profile.name(),"build":if cfg!(debug_assertions){"debug"}else{"release"},
        "duration_seconds":profile.seconds(),"scheduled_main_per_second":profile.rate()*2,
        "additional_upload_messages":UPLOAD_MESSAGES,"upload_interval_ms":45,
        "normal_load_p99_budget_us":P99_BUDGET_US,"normal_load_max_budget_us":MAX_BUDGET_US,
        "latency_scope":"scheduled message due through decoded and validated exact receipt; all scheduling lateness included; not whole-record transfer latency",
        "resource_scope":"same test process contains both TLS clients and server; visible workers sampled externally",
        "clients":[reports[0].json(),reports[1].json()],"metrics_before":before,"metrics_after":after,
        "executions_before":executions_before,"executions_after":executions_after});
    if tracing {
        observation["request_trace"] =
            serde_json::to_value(server.fixture.shared.metrics.trace().snapshot()).unwrap();
    }
    println!("{MARKER} {observation}");
    let mut checks = Checks::default();
    check_reports(&reports, profile, &before, &after, &mut checks);
    // Publish accounting before any recovery I/O can fail. The final verdict
    // retains these failures even if all subsequent legal operations recover.
    println!(
        "{MARKER} {}",
        json!({"profile":profile.name(),"stage":"accounting",
            "failures":checks.failures})
    );
    let recovery = recover_mixed(
        server,
        &records,
        &repeated,
        &binary,
        &replacement,
        after["network"]["connection_failed"].as_u64().unwrap(),
        &mut checks,
    );
    println!(
        "{MARKER} {}",
        json!({"profile":profile.name(),"stage":"shutdown","recovery":recovery,
            "passed":checks.failures.is_empty(),"failures":checks.failures})
    );
    checks.assert_passed();
}

fn recover_mixed(
    server: DataServer,
    records: &EncryptedRecords,
    repeated: &[u8],
    binary: &[u8],
    replacement: &[u8],
    expected_failures: u64,
    checks: &mut Checks,
) -> Value {
    let mut alice = DataClient::new(&server, 1);
    let mut bob = DataClient::new(&server, 2);
    let (alice_revision, alice_event) =
        reconcile(&mut alice, 1, repeated, repeated, "original", checks);
    let (bob_revision, bob_event) = reconcile(&mut bob, 2, binary, replacement, "original", checks);
    assert_eq!(alice_revision, 1);
    assert_eq!(
        server.action(ControlAction::RevokeApplication(Capability::StorageRead)),
        "control_ok"
    );
    alice.expect_rejected(
        json!({"operation":"read_range","expected":"1","offset":0,"length":PIECE}),
        "permission_denied",
    );
    assert_eq!(
        server.action(ControlAction::ApproveApplication(Capability::StorageRead)),
        "control_ok"
    );
    read_whole(&mut alice, repeated, "1");
    // The original quota probe requires both event slots to be occupied. Do
    // not fill a missing slot as a side effect of trying to test rejection.
    let quota_verified = if alice_event && bob_event {
        let mut no_room = publication(&alice, 0, 1);
        no_room["key"] = json!("ffffffffffffffffffffffffffffffff");
        let rejected = exchange_event(&mut alice, no_room);
        rejected
            == json!({"version":1,"kind":"event_result","id":alice.id,
            "key":"ffffffffffffffffffffffffffffffff","status":"rejected","code":"storage_quota_exceeded"})
    } else {
        false
    };
    checks.require(quota_verified, "original_event_quota_not_verified");
    alice.close();
    bob.close();
    let stopped = server.shutdown();
    check_shutdown(&stopped, expected_failures, checks);
    let mut fresh = engine(StartupAuthorization::AwaitingConsent);
    fresh
        .open_storage(&records.path(), records.key(), records.context.clone())
        .unwrap();
    let recovered = DataServer::new(fresh);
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
    alice.expect_rejected(
        json!({"operation":"read_range","expected":"1","offset":0,"length":PIECE}),
        "permission_denied",
    );
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        assert_eq!(
            recovered.action(ControlAction::ApproveApplication(capability)),
            "control_ok"
        );
    }
    let mut bob = DataClient::new(&recovered, 2);
    let (fresh_alice_revision, fresh_alice_event) =
        reconcile(&mut alice, 1, repeated, repeated, "fresh_owner", checks);
    let (fresh_bob_revision, fresh_bob_event) =
        reconcile(&mut bob, 2, binary, replacement, "fresh_owner", checks);
    assert_eq!(fresh_alice_revision, alice_revision);
    assert_eq!(fresh_bob_revision, bob_revision);
    alice.close();
    bob.close();
    recovered.finish();
    let wal_after = size(&sidecar(&records.path(), "-wal")).unwrap();
    let shm_after = size(&sidecar(&records.path(), "-shm")).unwrap();
    assert_eq!(wal_after, 0);
    assert_eq!(shm_after, 0);
    assert_ciphertext(records);
    for file in fs::read_dir(&records.directory).unwrap() {
        let ciphertext = fs::read(file.unwrap().path()).unwrap();
        for subject in [1, 2] {
            let text = event_text(subject);
            assert!(
                !ciphertext
                    .windows(text.len())
                    .any(|part| part == text.as_bytes()),
                "mixed_event_plaintext_persisted"
            );
        }
        assert!(
            !ciphertext.windows(64).any(|part| part == &repeated[..64]),
            "mixed_compressed_plaintext_persisted"
        );
        assert!(
            !ciphertext
                .windows(64)
                .any(|part| part == &replacement[..64]),
            "mixed_uploaded_plaintext_persisted"
        );
    }
    json!({"record_revisions":[alice_revision,bob_revision],
        "original_events_found":[alice_event,bob_event],
        "fresh_owner_events_found":[fresh_alice_event,fresh_bob_event],
        "quota_verified":quota_verified,"original_shutdown":stopped,
        "wal_after_close_bytes":wal_after,
        "shm_after_close_bytes":shm_after,"main_bytes":size(&records.path()).unwrap(),
        "checks":"original-key lookup; duplicate confirmation only for found events; exact two-record full ranges; revoke/fresh approval; fresh Engine with separate grants; no missing-event replay"})
}

fn check_shutdown(
    network: &crate::net::metrics::Snapshot,
    connection_failures: u64,
    checks: &mut Checks,
) {
    for (passed, name) in [
        (network.tls_failed == 0, "tls_failed"),
        (
            network.connection_failed == connection_failures,
            "connection_failed",
        ),
        (network.data_write_failed == 0, "data_write_failed"),
        (network.input_queue_full == 0, "input_queue_full"),
        (
            network.input_queue_disconnected == 0,
            "input_queue_disconnected",
        ),
    ] {
        checks.require(passed, format!("original_shutdown:{name}"));
    }
}

fn check_reports(
    reports: &[MixedReport; 2],
    profile: Profile,
    before: &Value,
    after: &Value,
    checks: &mut Checks,
) {
    for (index, report) in reports.iter().enumerate() {
        let subject = index + 1;
        let mut check = |passed, name: &str| {
            checks.require(passed, format!("subject{subject}:{name}"));
        };
        check(
            report.upload_planned == if subject == 2 { UPLOAD_MESSAGES } else { 0 }
                && report.base.planned
                    == profile.rate() * profile.seconds() + report.upload_planned,
            "original_plan",
        );
        check(
            report.base.planned == report.base.send_attempts + report.base.not_started,
            "planned_accounting",
        );
        check(
            report.base.send_attempts
                == report.base.success + report.base.rejected + report.base.unknown,
            "attempt_accounting",
        );
        check(
            report
                .base
                .started_each_second
                .iter()
                .all(|count| *count > 0),
            "mixed_generator_stopped_pressure",
        );
        check(report.base.errors.is_empty(), "mixed_load_errors");
        check(
            report.base.started_each_second.iter().sum::<u64>()
                + report.base.send_attempts_after_window
                == report.base.send_attempts,
            "started_accounting",
        );
        let total = report
            .categories
            .values()
            .fold([0u64; 4], |mut total, category| {
                for (sum, value) in total.iter_mut().zip([
                    category.attempts,
                    category.success,
                    category.rejected,
                    category.unknown,
                ]) {
                    *sum += value;
                }
                total
            });
        check(
            total
                == [
                    report.base.send_attempts,
                    report.base.success,
                    report.base.rejected,
                    report.base.unknown,
                ],
            "category_totals",
        );
        check(
            report.base.success == report.base.latency_us.len() as u64,
            "receipt_samples",
        );
        for (name, category) in &report.categories {
            check(
                category.attempts == category.success + category.rejected + category.unknown,
                &format!("{name}:accounting"),
            );
            check(
                category.success == category.samples.len() as u64,
                &format!("{name}:samples"),
            );
            if !profile.is_stress() {
                check_normal_latency(category, |passed, budget| {
                    check(passed, &format!("{name}:{budget}"));
                });
            }
        }
        if !profile.is_stress() {
            check(
                report.base.not_started + report.base.unknown + report.base.rejected == 0,
                "unconfirmed_requests",
            );
            check(report.event_confirmed, "event_unconfirmed");
            check(report.range_masks[0] == 255, "original_range_coverage");
            check(!report.full_range_us[0].is_empty(), "original_range_cycle");
            if report.upload_planned > 0 {
                check(report.upload_committed, "upload_uncommitted");
                check(
                    report
                        .upload_elapsed_us
                        .is_some_and(|value| value <= 1_000_000),
                    "upload_exceeded_1s",
                );
                check(report.range_masks[1] == 255, "uploaded_range_coverage");
                check(!report.full_range_us[1].is_empty(), "uploaded_range_cycle");
            }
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
        "data_write_failed",
    ] {
        checks.require(delta(key) == 0, format!("mixed_network_boundary:{key}"));
    }
    for queue in ["actor_queue", "outbound_queue"] {
        checks.require(
            after[queue]["full"] == before[queue]["full"],
            format!("{queue}:full"),
        );
    }
    if profile.is_stress() {
        checks.require(
            delta("message_rate_rejected") > 0,
            "missing_message_rate_protection",
        );
        checks.require(
            delta("connection_failed") == delta("message_rate_rejected"),
            "unexpected_connection_failure",
        );
    } else {
        checks.require(delta("message_rate_rejected") == 0, "message_rate_rejected");
        checks.require(delta("connection_failed") == 0, "connection_failed");
    }
}

#[test]
fn mixed_missing_event_retains_failure_without_replay_and_finishes_recovery() {
    let records = EncryptedRecords::new();
    let repeated = Zeroizing::new(vec![b'm'; ekdys_storage::MAX_RECORD_BYTES]);
    let binary = binary_record();
    let server = seeded_server(&records, &repeated, Some(&binary), Compression::IfSmaller);
    // One confirmed event and one absent event model the observed stress
    // outcome. A missing receipt never licenses replay of the second event.
    let mut alice = DataClient::new(&server, 1);
    let message = publication(&alice, 0, 1);
    assert_eq!(exchange_event(&mut alice, message)["status"], "committed");
    alice.close();
    let mut checks = Checks::default();
    let recovered = recover_mixed(
        server,
        &records,
        &repeated,
        &binary,
        &binary,
        0,
        &mut checks,
    );
    assert_eq!(recovered["original_events_found"], json!([true, false]));
    assert_eq!(recovered["fresh_owner_events_found"], json!([true, false]));
    assert_eq!(recovered["record_revisions"], json!([1, 2]));
    assert_eq!(recovered["wal_after_close_bytes"], 0);
    assert_eq!(recovered["shm_after_close_bytes"], 0);
    assert_eq!(recovered["quota_verified"], false);
    assert_eq!(
        checks.failures,
        [
            "original:subject2:original_event_not_found",
            "original_event_quota_not_verified",
            "fresh_owner:subject2:original_event_not_found",
        ]
    );
    // Completed recovery must not turn the original failed acceptance green.
    assert!(std::panic::catch_unwind(|| checks.assert_passed()).is_err());
}

#[test]
fn mixed_normal_maximum_rejects_one_tail_even_when_p99_passes() {
    let mut category = Category {
        samples: vec![500; 100],
        ..Category::default()
    };
    let mut checks = Checks::default();
    category.samples[99] = 25_001;
    assert_eq!(percentile(&category.samples, 99), Some(500));
    check_normal_latency(&category, |passed, name| checks.require(passed, name));
    assert_eq!(checks.failures, ["mixed_single_message_max_exceeded_25ms"]);
    // Recovery and the other 99 samples cannot erase the retained failure.
    category.samples[99] = 25_000;
    check_normal_latency(&category, |passed, name| checks.require(passed, name));
    assert!(std::panic::catch_unwind(|| checks.assert_passed()).is_err());
    let mut fresh = Checks::default();
    check_normal_latency(&category, |passed, name| fresh.require(passed, name));
    fresh.assert_passed();
    category.samples.clear();
    check_normal_latency(&category, |passed, name| fresh.require(passed, name));
    assert_eq!(
        fresh.failures.len(),
        2,
        "no samples cannot pass either bound"
    );
}

#[test]
fn mixed_accounting_rejects_omitted_unknowns_and_category_samples_before_recovery() {
    let make = |subject| MixedReport {
        base: Report {
            planned: if subject == 2 { 657 } else { 640 },
            send_attempts: 5,
            success: 4,
            unknown: 1,
            not_started: if subject == 2 { 652 } else { 635 },
            started_each_second: vec![1; 5],
            latency_us: vec![500; 4],
            ..Report::default()
        },
        categories: BTreeMap::from([(
            "event_publish",
            Category {
                attempts: 5,
                success: 4,
                unknown: 1,
                samples: vec![500; 4],
                ..Category::default()
            },
        )]),
        upload_planned: if subject == 2 { UPLOAD_MESSAGES } else { 0 },
        upload_not_started: if subject == 2 { UPLOAD_MESSAGES } else { 0 },
        upload_committed: false,
        upload_elapsed_us: None,
        event_confirmed: true,
        range_masks: [0; 2],
        full_range_us: [Vec::new(), Vec::new()],
        client_backpressure: 0,
        slowest: [None; 3],
    };
    let before = json!({"network":{
        "input_queue_full":0,"input_queue_disconnected":0,"tls_failed":0,
        "accept_rate_rejected":0,"connection_limit_rejected":0,"inbound_byte_rate_rejected":0,
        "data_write_failed":0,"message_rate_rejected":0,"connection_failed":0},
        "actor_queue":{"full":0},"outbound_queue":{"full":0}});
    let mut after = before.clone();
    after["network"]["message_rate_rejected"] = json!(2);
    after["network"]["connection_failed"] = json!(2);
    let mut reports = [make(1), make(2)];
    let mut checks = Checks::default();
    check_reports(&reports, Profile::Stress, &before, &after, &mut checks);
    checks.assert_passed();

    reports[0].base.unknown = 0;
    reports[1]
        .categories
        .get_mut("event_publish")
        .unwrap()
        .samples
        .pop();
    check_reports(&reports, Profile::Stress, &before, &after, &mut checks);
    assert_eq!(
        checks.failures,
        [
            "subject1:attempt_accounting",
            "subject1:category_totals",
            "subject2:event_publish:samples",
        ]
    );
    assert!(std::panic::catch_unwind(|| checks.assert_passed()).is_err());
    let stopped = crate::net::metrics::Snapshot {
        input_queue_full: 1,
        connection_failed: 3,
        ..crate::net::metrics::Snapshot::default()
    };
    let mut shutdown = Checks::default();
    check_shutdown(&stopped, 3, &mut shutdown);
    assert_eq!(shutdown.failures, ["original_shutdown:input_queue_full"]);
    assert!(std::panic::catch_unwind(|| shutdown.assert_passed()).is_err());
}

#[test]
#[ignore = "explicit mixed protected-data standard profile; exact built worker required"]
fn authenticated_wss_mixed_data_standard_load() {
    run_mixed(Profile::Standard);
}

#[test]
#[ignore = "explicit mixed protected-data overload profile; exact built worker required"]
fn authenticated_wss_mixed_data_stress_load() {
    run_mixed(Profile::Stress);
}

#[test]
#[ignore = "explicit 60-second mixed protected-data profile; exact built worker required"]
fn authenticated_wss_mixed_data_soak_load() {
    run_mixed(Profile::Soak);
}
