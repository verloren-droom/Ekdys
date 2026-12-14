//! The desktop runner provides private I/O and owns the child and the native form.
//! Only public results and separate avatar bytes go back to the Flutter channel.

mod bundle;
mod ffi;

use ekdys_cli::account_channel::{
    FrontendCredential, FrontendFrames, FrontendLogin, FrontendSession,
    server_frames::parse_request,
};
use ekdys_core::encoding::encode_hex;
use ekdys_peer::account::avatar;
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use std::io::{Read, Write};
use zeroize::Zeroizing;

const FAILED: &str = "account_connection_failed";
type Result<T> = std::result::Result<T, &'static str>;

struct Reply {
    value: Value,
    pixels: Option<Zeroizing<Vec<u8>>>,
}

struct Login<'a> {
    profile: &'a str,
    binding: &'a str,
    origin: &'a str,
    account: &'a str,
    password: &'a str,
    resume: &'a str,
}

impl Login<'_> {
    fn authenticate(
        &self,
        output: &mut impl Write,
        input: &mut impl Read,
    ) -> Result<(FrontendSession, Option<Zeroizing<String>>)> {
        let selection = FrontendLogin::new(self.profile, self.binding)?;
        if selection.origin() != self.origin {
            return Err(FAILED);
        }
        let mut token = None;
        let credential = if self.resume.is_empty() {
            let mut bytes = Zeroizing::new([0; 32]);
            SystemRandom::new()
                .fill(bytes.as_mut())
                .map_err(|_| FAILED)?;
            token = Some(Zeroizing::new(encode_hex(bytes.as_ref())));
            FrontendCredential::Password {
                password: self.password,
                remember: token.as_ref().map(|value| value.as_str()),
            }
        } else {
            FrontendCredential::Resume {
                resume: self.resume,
            }
        };
        let frames = FrontendFrames::begin(self.binding, output)?;
        selection.send(&frames, output, self.account, credential)?;
        let session = selection.receive(frames, input, self.account)?;
        Ok((session, token))
    }
}

fn device_request(text: &str) -> Result<Value> {
    let request: Value = parse_request(text.as_bytes())?;
    match request["operation"].as_str() {
        Some("presence" | "connection") => Ok(request),
        _ => Err("account_workspace_unavailable"),
    }
}

fn command(
    session: &mut FrontendSession,
    output: &mut impl Write,
    input: &mut impl Read,
    method: &str,
    argument: &str,
    pixels: &[u8],
    passwords: (&str, &str),
) -> Result<Reply> {
    let mut image = None;
    let value = match method {
        "checkSession" => json!(session.check(output, input)?),
        "signOut" => json!(session.logout(output, input)?),
        "profile" => {
            let profile = session.profile(output, input)?;
            image = profile.pixels;
            json!({
                "nickname": profile.nickname.as_str(),
                "mailbox": profile.mailbox.as_ref().map(|value| value.as_str()),
                "moderation": profile.moderation,
                "traffic": session.traffic(),
            })
        }
        "setNickname" | "withdrawAvatar" => {
            let accepted = if method == "setNickname" {
                session.set_nickname(output, input, argument)?
            } else {
                session.withdraw_avatar(output, input, argument)?
            };
            json!({"accepted": accepted, "traffic": session.traffic()})
        }
        "setAvatar" => {
            if pixels.len() > avatar::MAX_BYTES {
                return Err("account_profile_invalid");
            }
            let published = session.set_avatar(output, input, Zeroizing::new(pixels.to_vec()))?;
            json!({"published": published, "traffic": session.traffic()})
        }
        "workspace" => session.workspace(output, input, &device_request(argument)?)?,
        "announcement" => {
            session.announcement(output, input, &parse_request(argument.as_bytes())?)?
        }
        "changePassword" => {
            if !session.replace_password(output, input, passwords.0, passwords.1)? {
                return Err("account_password_rejected");
            }
            Value::Bool(true)
        }
        _ => return Err(FAILED),
    };
    Ok(Reply {
        value,
        pixels: image,
    })
}
