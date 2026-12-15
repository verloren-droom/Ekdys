//! Trusted UI side of register-public. Only a live challenge retains its channel key.

use super::{
    FrontendFrames, ReplyKind,
    server_frames::{parse_request, selected_public_profile},
};
use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_peer::account::{Candidate, email, password};
use ring::hmac;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use zeroize::Zeroizing;

const INVALID: &str = "server_channel_invalid";
const UNKNOWN: &str = "account_email_unknown";

pub struct FrontendRegistration {
    frames: FrontendFrames,
    operation: email::Operation,
    attempts: u8,
}

#[derive(Debug, PartialEq)]
pub enum RegistrationStep {
    Code { remaining_ms: u32, uncertain: bool },
    Retry,
    Status(&'static str),
    Completed,
}

#[derive(Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case", deny_unknown_fields)]
enum Challenge<'a> {
    VerificationRequired {
        submission: &'a str,
        #[serde(rename = "remainingMs")]
        remaining_ms: u32,
    },
    VerificationRetry {},
    Prepared {
        #[serde(rename = "recordHash")]
        record_hash: &'a str,
        revision: u64,
    },
}

fn encode(value: &impl Serialize) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let mut bytes = Zeroizing::new(Vec::with_capacity(512));
    serde_json::to_writer(&mut *bytes, value).map_err(|_| INVALID)?;
    Ok(bytes)
}

impl FrontendRegistration {
    pub fn start(
        channel: &mut (impl Read + Write),
        profile: &str,
        binding: &str,
        mailbox: &str,
        operation: email::Operation,
        root: &[u8; 32],
    ) -> Result<(Self, RegistrationStep), &'static str> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Registration<'a> {
            profile: &'a str,
            connection_sha256: &'a str,
            mailbox: &'a str,
            proof: &'a str,
            query: bool,
            apply: bool,
            recover: bool,
        }
        let server = selected_public_profile(profile, binding, binding)?;
        let (_, deployment, _) = server.registration_selection()?.ok_or(INVALID)?;
        if !email::valid_mailbox(mailbox)
            || operation == email::Operation::ChangeEmail
            || *root == [0; 32]
        {
            return Err(INVALID);
        }
        let key = hmac::Key::new(hmac::HMAC_SHA256, root);
        let mut context = hmac::Context::with_key(&key);
        context.update(b"Ekdys registration applicant\0");
        context.update(deployment.as_bytes());
        context.update(b"\0");
        context.update(mailbox.as_bytes());
        let proof = Zeroizing::new(encode_hex(context.sign().as_ref()));
        let body = encode(&Registration {
            profile,
            connection_sha256: binding,
            mailbox,
            proof: &proof,
            query: operation == email::Operation::RegistrationStatus,
            apply: operation == email::Operation::RegistrationApplication,
            recover: operation == email::Operation::Recover,
        })?;
        let frames = FrontendFrames::begin(binding, channel)?;
        frames.send(channel, body)?;
        let flow = Self {
            frames,
            operation,
            attempts: 0,
        };
        let (kind, reply) = flow.frames.receive(channel, None, 512)?;
        let step = flow.initial(kind, &reply)?;
        Ok((flow, step))
    }

    fn initial(&self, kind: ReplyKind, body: &[u8]) -> Result<RegistrationStep, &'static str> {
        use email::Operation::*;
        if kind == ReplyKind::Result {
            let state = match (self.operation, status(body)?) {
                (_, "email-unavailable") => "email-unavailable",
                (Register | Recover, "mail-not-configured") => "mail-not-configured",
                (Register | RegistrationApplication | RegistrationStatus, "pending-approval") => {
                    "pending-approval"
                }
                (RegistrationApplication | RegistrationStatus, "approved") => "approved",
                (RegistrationApplication | RegistrationStatus, "rejected") => "rejected",
                (RegistrationApplication | RegistrationStatus, "not-submitted") => "not-submitted",
                _ => return Err(INVALID),
            };
            return Ok(RegistrationStep::Status(state));
        }
        let Challenge::VerificationRequired {
            submission,
            remaining_ms,
        } = parse_request(body)?
        else {
            return Err(INVALID);
        };
        if !matches!(self.operation, Register | Recover)
            || !matches!(submission, "accepted" | "unknown")
            || !(1..=email::LIFETIME.as_millis()).contains(&u128::from(remaining_ms))
        {
            return Err(INVALID);
        }
        Ok(RegistrationStep::Code {
            remaining_ms,
            uncertain: submission == "unknown",
        })
    }

    pub fn answer(
        &mut self,
        channel: &mut (impl Read + Write),
        code: &str,
        password: &str,
    ) -> Result<RegistrationStep, &'static str> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Answer<'a> {
            code: &'a str,
            new_password: &'a str,
        }
        if !self.operation.code_format().valid(code.as_bytes())
            || !password::valid_user_password(password)
            || self.attempts >= email::MAX_CODE_ATTEMPTS
        {
            return Err(INVALID);
        }
        self.attempts += 1;
        self.frames.send(
            channel,
            encode(&Answer {
                code,
                new_password: password,
            })?,
        )?;
        let (kind, reply) = self.frames.receive(channel, None, 512)?;
        if kind == ReplyKind::Result {
            return match status(&reply)? {
                "verification-ended" => Ok(RegistrationStep::Status("verification-ended")),
                "mailbox-in-use" if self.operation == email::Operation::Register => {
                    Ok(RegistrationStep::Status("mailbox-in-use"))
                }
                _ => Err(INVALID),
            };
        }
        let (record_hash, revision) = match parse_request(&reply)? {
            Challenge::VerificationRetry {} if self.attempts < email::MAX_CODE_ATTEMPTS => {
                return Ok(RegistrationStep::Retry);
            }
            Challenge::Prepared {
                record_hash,
                revision,
            } => (record_hash, revision),
            _ => return Err(INVALID),
        };
        let candidate = Candidate {
            hash: parse_hex(record_hash)
                .filter(|hash| *hash != [0; 32])
                .ok_or(INVALID)?,
            revision,
        };
        if revision == 0 {
            return Err(INVALID);
        }
        let recovery = self.operation == email::Operation::Recover;
        let expected = recovery
            .then(|| password::user_password(password))
            .transpose()?;
        let confirmation = encode(&serde_json::json!({"record_hash": record_hash}))?;
        self.frames
            .send(channel, confirmation)
            .map_err(|_| UNKNOWN)?;
        let (_, receipt) = self
            .frames
            .receive(channel, Some(ReplyKind::Result), 512)
            .map_err(|_| UNKNOWN)?;
        email::Receipt::parse(
            receipt,
            &candidate,
            None,
            recovery,
            expected.as_deref().map(String::as_str),
        )
        .map_err(|_| UNKNOWN)?;
        Ok(RegistrationStep::Completed)
    }
}

fn status(body: &[u8]) -> Result<&str, &'static str> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Status<'a> {
        state: &'a str,
    }
    Ok(parse_request::<Status<'_>>(body)?.state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{account_channel::server_frames, server_channel::LocalCipher};
    use serde_json::json;
    use std::io::Cursor;

    #[test]
    fn refuses_out_of_phase_and_overlong_challenges() {
        let mut flow = FrontendRegistration {
            frames: FrontendFrames::begin(&"09".repeat(32), &mut Vec::new()).unwrap(),
            operation: email::Operation::Recover,
            attempts: 0,
        };
        assert!(
            flow.initial(ReplyKind::Result, br#"{"state":"approved"}"#)
                .is_err()
        );
        for remaining in [0, 300001] {
            let body = json!({"state":"verification-required","submission":"accepted","remainingMs":remaining});
            assert!(
                flow.initial(ReplyKind::Challenge, &encode(&body).unwrap())
                    .is_err()
            );
        }
        flow.operation = email::Operation::RegistrationStatus;
        let body =
            json!({"state":"verification-required","submission":"accepted","remainingMs":3000});
        assert!(
            flow.initial(ReplyKind::Challenge, &encode(&body).unwrap())
                .is_err()
        );
    }

    #[test]
    fn mismatched_or_lost_confirmation_is_unknown() {
        for missing in [true, false] {
            let binding = "09".repeat(32);
            let mut root = Vec::new();
            let frames = FrontendFrames::begin(&binding, &mut root).unwrap();
            let cipher = LocalCipher::new(
                server_frames::read_root(&mut root.as_slice()).unwrap(),
                &binding,
            )
            .unwrap();
            let mut flow = FrontendRegistration {
                frames,
                operation: email::Operation::Register,
                attempts: 0,
            };
            let mut wire = vec![];
            let hash = "01".repeat(32);
            server_frames::deliver(
                &mut wire,
                &cipher,
                1,
                &json!({
                    "state":"prepared","recordHash":hash,"revision":7
                }),
            )
            .unwrap();
            if !missing {
                server_frames::deliver(&mut wire, &cipher, 2, &json!({
                    "id":format!("user:{}", "ab".repeat(16)), "role":"user","recordHash":hash,"revision":8
                })).unwrap();
            }
            struct Duplex(Cursor<Vec<u8>>);
            impl Read for Duplex {
                fn read(&mut self, data: &mut [u8]) -> std::io::Result<usize> {
                    self.0.read(data)
                }
            }
            impl Write for Duplex {
                fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                    Ok(data.len())
                }
                fn flush(&mut self) -> std::io::Result<()> {
                    Ok(())
                }
            }
            let mut channel = Duplex(Cursor::new(wire));
            assert_eq!(
                flow.answer(&mut channel, "12345678", "test-passphrase"),
                Err(UNKNOWN)
            );
        }
    }
}
