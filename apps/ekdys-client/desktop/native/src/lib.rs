//! The desktop runner provides private I/O and owns the child and the native form.
//! Only public results and separate avatar bytes go back to the Flutter channel.

mod bundle;
mod document;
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
    library: &'a str,
}

impl Login<'_> {
    fn new_token(&self) -> Result<Option<Zeroizing<String>>> {
        if !self.resume.is_empty() {
            return Ok(None);
        }
        let mut bytes = Zeroizing::new([0; 32]);
        SystemRandom::new()
            .fill(bytes.as_mut())
            .map_err(|_| FAILED)?;
        Ok(Some(Zeroizing::new(encode_hex(bytes.as_ref()))))
    }

    fn credential<'a>(&'a self, token: &'a Option<Zeroizing<String>>) -> FrontendCredential<'a> {
        match token {
            Some(token) => FrontendCredential::Password {
                password: self.password,
                remember: Some(token.as_str()),
            },
            None => FrontendCredential::Resume {
                resume: self.resume,
            },
        }
    }

    fn authenticate(
        &self,
        output: &mut impl Write,
        input: &mut impl Read,
    ) -> Result<(FrontendSession, Option<Zeroizing<String>>)> {
        let selection = FrontendLogin::new(self.profile, self.binding)?;
        if selection.origin() != self.origin {
            return Err(FAILED);
        }
        let token = self.new_token()?;
        let credential = self.credential(&token);
        let frames = FrontendFrames::begin(self.binding, output)?;
        let library = (!self.library.is_empty()).then_some(self.library);
        selection.send(&frames, output, self.account, credential, library)?;
        let session = selection.receive(frames, input, self.account)?;
        Ok((session, token))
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
        "workspace" => {
            let request =
                parse_request(argument.as_bytes()).map_err(|_| "account_workspace_unavailable")?;
            session.workspace(output, input, &request)?
        }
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
