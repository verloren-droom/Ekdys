//! Private local consumer of the shared server-authoritative mailbox protocol.
use super::*;
use ekdys_cli::servers::ServerAccess;
use ekdys_peer::account::email;
use std::cell::{Cell, RefCell};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start<'a> {
    server: &'a str,
    #[serde(borrow)]
    request: ekdys_core::JsonObject<email::Request<'a>>,
    #[serde(deserialize_with = "secret_text")]
    chain: Zeroizing<String>,
    #[serde(deserialize_with = "secret_text")]
    key: Zeroizing<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Code {
    #[serde(deserialize_with = "secret_text")]
    code: Zeroizing<String>,
    #[serde(default, rename = "newPassword", deserialize_with = "optional_secret")]
    new_password: Option<Zeroizing<String>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirm<'a> {
    record_hash: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Registration<'a> {
    profile: String,
    connection_sha256: &'a str,
    mailbox: &'a str,
    query: bool,
    proof: &'a str,
    #[serde(default)]
    recover: bool,
    #[serde(default)]
    apply: bool,
}

pub(super) fn run_public(
    expected: &str,
    cipher: &LocalCipher,
    channel: &mut LocalChannel<'_>,
) -> Result<(), &'static str> {
    let payload = request(channel, cipher)?;
    let start: Registration<'_> = parse_request(&payload)?;
    let server = selected_public_profile(&start.profile, start.connection_sha256, expected)?;
    let proof = parse_hex(start.proof)
        .filter(|value| *value != [0; email::REGISTRATION_PROOF_BYTES])
        .map(Zeroizing::new)
        .ok_or("server_request_invalid")?;
    let operation = match (start.recover, start.query, start.apply) {
        (true, false, false) => email::Operation::Recover,
        (false, true, false) => email::Operation::RegistrationStatus,
        (false, false, true) => email::Operation::RegistrationApplication,
        (false, false, false) => email::Operation::Register,
        _ => return Err("server_request_invalid"),
    };
    exchange(cipher, channel, |control, code, confirm, finished| {
        server.email_public(
            (operation, start.mailbox, proof),
            control,
            code,
            confirm,
            finished,
        )
    })
}

pub(super) fn run(
    path: &Path,
    profile: &str,
    expected: &str,
    key: RegistryKey,
    cipher: &LocalCipher,
    channel: &mut LocalChannel<'_>,
) -> Result<(), &'static str> {
    let payload = request(channel, cipher)?;
    let start: Start<'_> = parse_request(&payload)?;
    start.request.0.validate()?;
    let idle = channel.idle_observer();
    let cancelled = || !idle();
    let initial = Control::new(channel.deadline, &cancelled);
    let registry = Registry::open(path, profile, expected, key, &initial)?;
    let result = exchange(cipher, channel, |control, code, confirm, finished| {
        registry.email_account(
            ServerAccess {
                server: start.server,
                chain: start.chain.as_bytes(),
                key: Zeroizing::new(start.key.as_bytes().to_vec()),
            },
            &start.request.0,
            control,
            code,
            confirm,
            finished,
        )
    });
    match (result, registry.close()) {
        (result, Ok(())) => result,
        (Err(error), Err(_)) if error.contains("unknown") => {
            Err("server_registry_unknown_cleanup_failed")
        }
        (_, Err(_)) => Err("server_registry_cleanup_failed"),
    }
}

type CodeInput<'a> = &'a dyn Fn(email::CodePrompt) -> Result<email::CodeAnswer, &'static str>;
type ConfirmInput<'a> =
    &'a dyn Fn(&ekdys_peer::account::Candidate) -> Result<[u8; 32], &'static str>;
type ReceiptOutput<'a> =
    &'a dyn Fn(email::Receipt, &dyn Fn() -> Result<(), &'static str>) -> Result<(), &'static str>;

fn exchange(
    cipher: &LocalCipher,
    channel: &mut LocalChannel<'_>,
    run: impl FnOnce(
        &Control<'_>,
        CodeInput<'_>,
        ConfirmInput<'_>,
        ReceiptOutput<'_>,
    ) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let reading = Cell::new(false);
    let idle = channel.idle_observer();
    let cancelled = || !reading.get() && !idle();
    channel.deadline = channel.started + email::LIFETIME;
    let control = Control::new(channel.deadline, &cancelled);
    let channel = RefCell::new(channel);
    run(
        &control,
        &|prompt| {
            reading.set(true);
            let body = match prompt {
                email::CodePrompt::Initial(submission, remaining) => serde_json::json!({
                    "state":"verification-required", "submission":match submission {
                        email::Submission::Accepted => "accepted",
                        email::Submission::Unknown => "unknown",
                    },
                    "remainingMs":remaining,
                }),
                email::CodePrompt::Retry => serde_json::json!({"state":"verification-retry"}),
            };
            deliver(&mut channel.borrow_mut(), cipher, 1, &body)?;
            let payload = request(&mut channel.borrow_mut(), cipher)?;
            reading.set(false);
            let code: Code = parse_request(&payload)?;
            control.check()?;
            Ok(email::CodeAnswer {
                code: code.code,
                password: code.new_password,
            })
        },
        &|candidate| {
            reading.set(true);
            let mut channel = channel.borrow_mut();
            channel.deadline = channel
                .deadline
                .min(std::time::Instant::now() + std::time::Duration::from_secs(15));
            deliver(
                &mut channel,
                cipher,
                1,
                &serde_json::json!({"state":"prepared", "recordHash":encode_hex(&candidate.hash), "revision":candidate.revision}),
            )?;
            let payload = request(&mut channel, cipher)?;
            reading.set(false);
            let reply: Confirm<'_> = parse_request(&payload)?;
            control.check()?;
            parse_hex(reply.record_hash).ok_or("server_request_invalid")
        },
        &|receipt, current| {
            current()?;
            let mut body = Zeroizing::new(Vec::with_capacity(512));
            receipt.deliver(&mut *body)?;
            current()?;
            deliver_bytes(&mut channel.borrow_mut(), cipher, 2, body)
        },
    )
}
