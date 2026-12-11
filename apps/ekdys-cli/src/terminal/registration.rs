//! The private CLI registration flow. Native launchers hold all input and output.

use super::server_frames::{
    deliver, deliver_bytes, optional_secret, parse_request, read_root, request, secret_text,
    selected_public_profile,
};
use ekdys_cli::{server_channel::LocalCipher, server_profile::Control};
use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_peer::account::email;
use serde::Deserialize;
use std::{
    cell::{Cell, RefCell},
    io::{Read, Write},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub(super) fn open(expected: &str) -> Result<(), &'static str> {
    if parse_hex::<32>(expected).is_none_or(|value| value == [0; 32]) {
        return Err("server_arguments_invalid");
    }
    #[cfg(unix)]
    let stdin = std::io::stdin();
    #[cfg(unix)]
    let mut channel = {
        use std::os::fd::AsFd;
        ekdys_executor::local_channel::LocalChannel::new(stdin.as_fd())?
    };
    #[cfg(windows)]
    let mut channel = windows::Channel::stdio()?;
    let cipher = LocalCipher::new(read_root(&mut channel)?, expected)?;
    run(expected, &cipher, &mut channel)
}

pub(super) trait Transport: Read + Write {
    fn started(&self) -> Instant;
    fn deadline(&self) -> Instant;
    fn set_deadline(&mut self, deadline: Instant);
    fn peer_is_idle(&self) -> bool;
}

#[cfg(unix)]
impl Transport for ekdys_executor::local_channel::LocalChannel<'_> {
    fn started(&self) -> Instant {
        self.started
    }

    fn deadline(&self) -> Instant {
        self.deadline
    }

    fn set_deadline(&mut self, deadline: Instant) {
        self.deadline = deadline;
    }

    fn peer_is_idle(&self) -> bool {
        self.peer_is_idle()
    }
}

#[cfg(windows)]
mod windows;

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

fn run(
    expected: &str,
    cipher: &LocalCipher,
    channel: &mut impl Transport,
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

type CodeInput<'a> = &'a dyn Fn(email::CodePrompt) -> Result<email::CodeAnswer, &'static str>;
type ConfirmInput<'a> =
    &'a dyn Fn(&ekdys_peer::account::Candidate) -> Result<[u8; 32], &'static str>;
type ReceiptOutput<'a> =
    &'a dyn Fn(email::Receipt, &dyn Fn() -> Result<(), &'static str>) -> Result<(), &'static str>;

pub(super) fn exchange(
    cipher: &LocalCipher,
    channel: &mut impl Transport,
    run: impl FnOnce(
        &Control<'_>,
        CodeInput<'_>,
        ConfirmInput<'_>,
        ReceiptOutput<'_>,
    ) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let reading = Cell::new(false);
    channel.set_deadline(channel.started() + email::LIFETIME);
    let deadline = channel.deadline();
    let channel = RefCell::new(channel);
    let cancelled = || !reading.get() && !channel.borrow().peer_is_idle();
    let control = Control::new(deadline, &cancelled);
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
            deliver(&mut **channel.borrow_mut(), cipher, 1, &body)?;
            let payload = request(&mut **channel.borrow_mut(), cipher)?;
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
            let payload = {
                let mut channel = channel.borrow_mut();
                let deadline = channel
                    .deadline()
                    .min(Instant::now() + Duration::from_secs(15));
                channel.set_deadline(deadline);
                deliver(
                    &mut **channel,
                    cipher,
                    1,
                    &serde_json::json!({"state":"prepared", "recordHash":encode_hex(&candidate.hash), "revision":candidate.revision}),
                )?;
                request(&mut **channel, cipher)?
            };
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
            deliver_bytes(&mut **channel.borrow_mut(), cipher, 2, body)
        },
    )
}
