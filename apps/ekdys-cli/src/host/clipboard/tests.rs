use super::*;
use ekdys_core::{Consent, Manifest};
use std::cell::Cell;

fn host() -> Host {
    let mut host = Host::new().unwrap();
    for id in ["dev.test.chat", "dev.test.other"] {
        host.install(Manifest::parse(&format!(r#"{{"formatVersion":1,"id":"{id}","version":"0.1.1","publisher":"dev.test","apiVersion":1,"target":"client","entry":"plugin.js","permissions":[{{"capability":"client.clipboard.read","scope":"self","purpose":"Paste text on request","required":false}},{{"capability":"client.clipboard.write","scope":"self","purpose":"Copy selected text","required":false}}]}}"#)).unwrap()).unwrap();
        // Optional permissions do not block the rest of this plugin.
        host.enable(id).unwrap();
    }
    host
}
fn allow(host: &mut Host, capability: Capability) {
    host.decide(
        "dev.test.chat",
        capability,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    host.enable("dev.test.chat").unwrap();
}
struct Native<F>(F);
impl<F: FnMut(&str) -> Result<String, &'static str>> Backend for Native<F> {
    fn exchange(&mut self, input: &str, _: &Control<'_>) -> Result<String, &'static str> {
        (self.0)(input)
    }
}
const READ: &str = r#"{"clipboardVersion":1,"operation":"read","maxBytes":8192}"#;
const WRITE: &str = r#"{"clipboardVersion":1,"operation":"write","text":"synthetic\n文字🙂"}"#;

fn pending<'a>(host: &Host, input: &str, cancel: &'a dyn CancellationSignal) -> Pending<'a> {
    match request_on_use(
        host,
        "dev.test.chat",
        input,
        Instant::now() + Duration::from_secs(5),
        cancel,
    )
    .unwrap()
    {
        Access::Pending(pending) => pending,
        Access::Ready(_) => panic!("unexpected reusable grant"),
    }
}

#[test]
fn on_use_keeps_original_text_and_single_approval_across_consent_wait() {
    let mut host = host();
    let operation = pending(&host, WRITE, &|| false);
    let details = operation.details(&host).unwrap();
    assert_eq!(details.plugin, "dev.test.chat");
    assert_eq!(details.capability, Capability::ClipboardWrite);
    assert_eq!(details.purpose, "Copy selected text");
    assert_eq!(details.max_bytes, "synthetic\n文字🙂".len());
    // Human consent is allowed to outlive the short device execution budget.
    std::thread::sleep(CLIPBOARD_TIMEOUT + Duration::from_millis(20));
    let prepared = operation.decide(&mut host, Consent::Allow).unwrap();
    assert!(
        Prepared::new(
            &host,
            "dev.test.chat",
            WRITE,
            &Control::new(Instant::now() + CLIPBOARD_TIMEOUT, &|| false)
        )
        .is_err()
    );
    let mut calls = 0;
    prepared
        .execute(
            &host,
            &mut Native(|input: &str| {
                calls += 1;
                assert_eq!(input, WRITE);
                Ok(r#"{"clipboardVersion":1,"operation":"write"}"#.into())
            }),
        )
        .unwrap();
    assert_eq!(calls, 1);
    // Neither an unknown failure nor a successful call creates a reusable grant.
    assert!(
        Prepared::new(
            &host,
            "dev.test.chat",
            WRITE,
            &Control::new(Instant::now() + CLIPBOARD_TIMEOUT, &|| false)
        )
        .is_err()
    );
    let prepared = pending(&host, WRITE, &|| false)
        .decide(&mut host, Consent::Allow)
        .unwrap();
    assert_eq!(
        prepared
            .execute(&host, &mut Native(|_: &str| Err("clipboard_unavailable")))
            .err(),
        Some("clipboard_write_unknown")
    );
}

#[test]
fn denial_cancel_and_old_approval_never_access_native_then_explicit_action_recovers() {
    let mut host = host();
    let operation = pending(&host, READ, &|| false);
    assert_eq!(
        operation.decide(&mut host, Consent::Deny).err(),
        Some("permission_denied")
    );
    assert_eq!(
        request_on_use(
            &host,
            "dev.test.chat",
            READ,
            Instant::now() + Duration::from_secs(5),
            &|| false
        )
        .err(),
        Some("permission_denied")
    );
    host.reset_consent("dev.test.chat", Capability::ClipboardRead)
        .unwrap();
    let cancelled = Cell::new(false);
    let cancel = || cancelled.get();
    let operation = pending(&host, READ, &cancel);
    cancelled.set(true);
    assert_eq!(
        operation.decide(&mut host, Consent::Allow).err(),
        Some("clipboard_cancelled")
    );
    let operation = pending(&host, READ, &|| false);
    assert_eq!(
        operation.decide(&mut self::host(), Consent::Allow).err(),
        Some("stale_ticket")
    );
    let older = pending(&host, READ, &|| false);
    let prepared = pending(&host, READ, &|| false)
        .decide(&mut host, Consent::Allow)
        .unwrap();
    let older = older.decide(&mut host, Consent::Allow).unwrap();
    host.decide(
        "dev.test.chat",
        Capability::ClipboardRead,
        Consent::Deny,
        Duration::ZERO,
    )
    .unwrap();
    assert_eq!(
        prepared
            .execute(
                &host,
                &mut Native(|_: &str| panic!("revoked native access"))
            )
            .err(),
        Some("stale_ticket")
    );
    assert_eq!(
        older
            .execute(&host, &mut Native(|_: &str| panic!("revoked older access")))
            .err(),
        Some("stale_ticket")
    );
    host.reset_consent("dev.test.chat", Capability::ClipboardRead)
        .unwrap();
    pending(&host, READ, &|| false)
        .decide(&mut host, Consent::Allow)
        .unwrap()
        .execute(
            &host,
            &mut Native(|_: &str| {
                Ok(r#"{"clipboardVersion":1,"operation":"read","text":null}"#.into())
            }),
        )
        .unwrap();
    assert_eq!(
        request_on_use(&host, "dev.test.chat", READ, Instant::now(), &|| false).err(),
        Some("clipboard_deadline_exceeded")
    );
}

#[test]
fn grouped_clipboard_selection_dispatches_only_chosen_original_operations() {
    let mut host = host();
    let group = PendingGroup::new([
        pending(&host, READ, &|| false),
        pending(&host, WRITE, &|| false),
    ])
    .unwrap();
    let details = group.details(&host).unwrap();
    assert_eq!(details[0].capability, Capability::ClipboardRead);
    assert_eq!(details[1].capability, Capability::ClipboardWrite);
    assert_eq!(details[1].max_bytes, "synthetic\n文字🙂".len());
    let [read, write] = group
        .decide(&mut host, [Consent::Allow, Consent::Deny])
        .unwrap();
    assert!(write.is_none());
    let mut calls = 0;
    read.unwrap()
        .execute(
            &host,
            &mut Native(|request: &str| {
                calls += 1;
                assert_eq!(request, READ);
                Ok(r#"{"clipboardVersion":1,"operation":"read","text":null}"#.into())
            }),
        )
        .unwrap();
    assert_eq!(calls, 1);
    assert!(
        request_on_use(
            &host,
            "dev.test.chat",
            WRITE,
            Instant::now() + CLIPBOARD_TIMEOUT,
            &|| false
        )
        .is_err()
    );
    assert!(
        PendingGroup::new([
            pending(&host, READ, &|| false),
            pending(&host, READ, &|| false)
        ])
        .is_err()
    );
    host.reset_consent("dev.test.chat", Capability::ClipboardWrite)
        .unwrap();
    let cancelled = Cell::new(false);
    let cancel = || cancelled.get();
    let group = PendingGroup::new([
        pending(&host, READ, &cancel),
        pending(&host, WRITE, &|| false),
    ])
    .unwrap();
    cancelled.set(true);
    assert_eq!(
        group
            .decide(&mut host, [Consent::Deny, Consent::Allow])
            .err(),
        Some("clipboard_cancelled")
    );
    // Cancelled selection did not persist either decision. A new explicit group
    // can approve both; their tickets remain simultaneously usable.
    let [read, write] = PendingGroup::new([
        pending(&host, READ, &|| false),
        pending(&host, WRITE, &|| false),
    ])
    .unwrap()
    .decide(&mut host, [Consent::Allow, Consent::Allow])
    .unwrap();
    read.unwrap()
        .execute(
            &host,
            &mut Native(|_: &str| {
                Ok(r#"{"clipboardVersion":1,"operation":"read","text":null}"#.into())
            }),
        )
        .unwrap();
    write
        .unwrap()
        .execute(
            &host,
            &mut Native(|request: &str| {
                assert_eq!(request, WRITE);
                Ok(r#"{"clipboardVersion":1,"operation":"write"}"#.into())
            }),
        )
        .unwrap();
}

#[test]
fn on_use_reuses_live_grant_and_rejects_policy_before_prompting() {
    let mut host = host();
    allow(&mut host, Capability::ClipboardRead);
    assert!(matches!(
        request_on_use(
            &host,
            "dev.test.chat",
            READ,
            Instant::now() + CLIPBOARD_TIMEOUT,
            &|| false
        ),
        Ok(Access::Ready(_))
    ));
    let operation = pending(&host, WRITE, &|| false);
    host.restrict_capabilities(&[("dev.test.chat", &[Capability::ClipboardRead])])
        .unwrap();
    assert_eq!(
        operation.decide(&mut host, Consent::Allow).err(),
        Some("stale_ticket")
    );
    assert_eq!(
        request_on_use(
            &host,
            "dev.test.chat",
            WRITE,
            Instant::now() + CLIPBOARD_TIMEOUT,
            &|| false
        )
        .err(),
        Some("policy_denied")
    );
}

#[test]
fn clipboard_requires_own_optional_grants_and_original_instance() {
    let mut host = host();
    let control = Control::new(Instant::now() + CLIPBOARD_TIMEOUT, &|| false);
    assert!(Prepared::new(&host, "dev.test.chat", READ, &control).is_err());
    allow(&mut host, Capability::ClipboardWrite);
    assert!(Prepared::new(&host, "dev.test.chat", READ, &control).is_err());
    assert!(Prepared::new(&host, "dev.test.other", WRITE, &control).is_err());
    let prepared = Prepared::new(&host, "dev.test.chat", WRITE, &control).unwrap();
    host.decide(
        "dev.test.chat",
        Capability::ClipboardWrite,
        Consent::Deny,
        Duration::ZERO,
    )
    .unwrap();
    allow(&mut host, Capability::ClipboardWrite);
    assert!(
        prepared
            .execute(&host, &mut Native(|_: &str| panic!("stale access")))
            .is_err()
    );
    let prepared = Prepared::new(&host, "dev.test.chat", WRITE, &control).unwrap();
    assert!(
        prepared
            .execute(&self::host(), &mut Native(|_: &str| panic!("foreign host")))
            .is_err()
    );
}

#[test]
fn clipboard_binds_cancel_deadline_and_consumes_unknown_writes_without_replay() {
    let mut host = host();
    allow(&mut host, Capability::ClipboardRead);
    allow(&mut host, Capability::ClipboardWrite);
    let cancelled = Cell::new(false);
    let cancel = || cancelled.get();
    let control = Control::new(Instant::now() + CLIPBOARD_TIMEOUT, &cancel);
    let prepared = Prepared::new(&host, "dev.test.chat", READ, &control).unwrap();
    cancelled.set(true);
    assert_eq!(
        prepared
            .execute(&host, &mut Native(|_: &str| panic!("cancelled access")))
            .err(),
        Some("clipboard_cancelled")
    );
    for (request, expected) in [
        (READ, "clipboard_cancelled"),
        (WRITE, "clipboard_write_unknown"),
    ] {
        cancelled.set(false);
        let prepared = Prepared::new(&host, "dev.test.chat", request, &control).unwrap();
        assert_eq!(
            prepared
                .execute(
                    &host,
                    &mut Native(|_: &str| {
                        cancelled.set(true);
                        Ok(
                            r#"{"clipboardVersion":1,"operation":"read","text":"synthetic"}"#
                                .into(),
                        )
                    })
                )
                .err(),
            Some(expected)
        );
    }
    let expired = Control::new(Instant::now(), &|| false);
    assert!(Prepared::new(&host, "dev.test.chat", READ, &expired).is_err());
    cancelled.set(false);
    let prepared = Prepared::new(&host, "dev.test.chat", READ, &control).unwrap();
    assert!(
        prepared
            .execute(
                &host,
                &mut Native(|_: &str| Ok(
                    r#"{"clipboardVersion":1,"operation":"read","text":null}"#.into()
                ))
            )
            .is_ok()
    );
}

#[test]
fn clipboard_rejects_forged_fields_bad_shapes_and_oversized_native_results() {
    let mut host = host();
    allow(&mut host, Capability::ClipboardRead);
    allow(&mut host, Capability::ClipboardWrite);
    let control = Control::new(Instant::now() + CLIPBOARD_TIMEOUT, &|| false);
    for input in [
        READ.replace("8192", "null"),
        READ.replace("8192", "8193"),
        READ.replace("8192", "0"),
        READ.replace("8192", "1.5"),
        READ.replace("\"read\"", "\"read\",\"approved\":true"),
        READ.replace("\"read\"", "\"read\",\"pluginId\":\"dev.test.other\""),
        READ.replace("\"maxBytes\":8192", "\"maxBytes\":8192,\"maxBytes\":8192"),
        READ.replace(
            "\"maxBytes\":8192",
            "\"maxBytes\":1,\"max\\u0042ytes\":8192",
        ),
        READ.replace("8192", "{\"nested\":8192}"),
        READ.replace("8192", "1e400"),
        format!("{READ} true"),
        format!("{READ}{}", " ".repeat(MAX_JSON_BYTES)),
        WRITE.replace("synthetic\\n文字🙂", "\\ud800"),
        WRITE.replace("synthetic\\n文字🙂", &"x".repeat(8193)),
    ] {
        assert!(Prepared::new(&host, "dev.test.chat", &input, &control).is_err());
    }
    let small = READ.replace("8192", "1");
    let responses: [String; 4] = [
        r#"{"clipboardVersion":1,"operation":"read"}"#.into(),
        r#"{"clipboardVersion":1,"operation":"read","text":null,"grant":true}"#.into(),
        r#"{"clipboardVersion":1,"operation":"read","text":"字"}"#.into(),
        r#"{"clipboardVersion":1,"operation":"write"}"#.into(),
    ];
    for response in responses {
        let prepared = Prepared::new(&host, "dev.test.chat", &small, &control).unwrap();
        assert_eq!(
            prepared
                .execute(&host, &mut Native(|_: &str| Ok(response.clone())))
                .err(),
            Some("clipboard_response_invalid")
        );
    }
    let numeric = READ.replace(":1,", ":1.0,").replace("8192", "8192.0");
    assert!(Prepared::new(&host, "dev.test.chat", &numeric, &control).is_ok());
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "requires the built native clipboard helper"]
fn macos_native_transport_rejects_bad_helper_then_recovers_without_user_clipboard() {
    // Malformed requests terminate before ClipboardAdapter is constructed. The
    // actual native read/write uses a private pasteboard in the Swift test.
    let helper = std::env::var_os("EKDYS_TEST_CLIPBOARD_HELPER").expect("native fixture required");
    let mut backend = macos::MacosClipboard::new(helper.into()).unwrap();
    let mut host = host();
    let selected = PendingGroup::new([
        pending(&host, READ, &|| false),
        pending(&host, WRITE, &|| false),
    ])
    .unwrap()
    .decide(&mut host, [Consent::Allow, Consent::Allow])
    .unwrap();
    for (index, prepared) in selected.into_iter().enumerate() {
        let result = prepared.unwrap().execute(&host, &mut backend).unwrap();
        if index == 0 {
            assert!(result.contains("synthetic"));
        }
    }
    let control = Control::new(Instant::now() + CLIPBOARD_TIMEOUT, &|| false);
    assert!(
        backend
            .exchange(r#"{"clipboardVersion":1,"operation":"unknown"}"#, &control)
            .unwrap()
            .contains("clipboard_request_invalid")
    );
    let control = Control::new(Instant::now(), &|| false);
    assert_eq!(
        backend.exchange(READ, &control).err(),
        Some("clipboard_deadline_exceeded")
    );
}
