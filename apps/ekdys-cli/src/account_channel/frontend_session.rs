//! One authenticated frontend owns the key, command sequence and identity.

use super::{
    FrontendFrames, LoginTraffic, ReplyKind,
    frontend_login::LoginReceipt,
    server_frames::{parse_request, secret_text},
};
use ekdys_core::{JsonObject, encoding::parse_hex};
use ekdys_peer::account::{announcement, avatar, email, password, profile};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{Read, Write};
use zeroize::Zeroizing;

const INVALID: &str = "account_connection_failed";
const ENVELOPE_FIELDS: usize = 1024;

pub struct FrontendSession {
    frames: FrontendFrames,
    identity: LoginReceipt,
    next_sequence: Option<u32>,
}

#[derive(Serialize)]
struct Request<'a> {
    sequence: u32,
    #[serde(flatten)]
    command: Command<'a>,
}

#[derive(Serialize)]
#[serde(
    tag = "operation",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
enum Command<'a> {
    Whoami,
    Workspace {
        request: &'a Value,
    },
    Profile,
    SetNickname {
        nickname: &'a str,
    },
    SetAvatar,
    WithdrawAvatar {
        submission: &'a str,
    },
    Announcement {
        poll: &'a announcement::Poll,
    },
    ReplacePassword {
        password: &'a str,
        new_password: &'a str,
    },
    Logout,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt<T> {
    sequence: u32,
    state: String,
    id: String,
    role: String,
    authority: String,
    deployment: String,
    authentication: String,
    traffic: JsonObject<LoginTraffic>,
    #[serde(flatten)]
    result: T,
}

#[derive(Deserialize)]
struct Empty {}

#[derive(Deserialize)]
struct WorkspaceResult {
    workspace: JsonObject<Value>,
}

#[derive(Deserialize)]
struct ProfileResult {
    present: bool,
    #[serde(deserialize_with = "secret_text")]
    nickname: Zeroizing<String>,
    #[serde(deserialize_with = "secret_text")]
    mailbox: Zeroizing<String>,
    moderation: JsonObject<profile::Moderation>,
}

#[derive(Deserialize)]
struct Decision {
    accepted: bool,
}

#[derive(Deserialize)]
struct AvatarResult {
    published: Value,
}

#[derive(Deserialize)]
struct AnnouncementResult {
    announcement: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PasswordCommit<'a> {
    state: &'a str,
    id: &'a str,
    role: &'a str,
    record_hash: &'a str,
    revision: u64,
    revokes_all_devices: bool,
    password: &'a str,
}

impl FrontendSession {
    pub(super) fn new(frames: FrontendFrames, identity: LoginReceipt) -> Self {
        Self {
            frames,
            identity,
            next_sequence: Some(1),
        }
    }

    pub fn id(&self) -> &str {
        &self.identity.id
    }

    pub fn traffic(&self) -> &LoginTraffic {
        &self.identity.traffic
    }

    pub fn check(
        &mut self,
        output: &mut impl Write,
        input: &mut impl Read,
    ) -> Result<&LoginTraffic, &'static str> {
        self.exchange::<Empty>(output, input, Command::Whoami, None)?
            .accept("logged-in")?;
        Ok(self.traffic())
    }

    pub fn workspace(
        &mut self,
        output: &mut impl Write,
        input: &mut impl Read,
        request: &Value,
    ) -> Result<Value, &'static str> {
        // Reject malformed controls locally before consuming a session sequence.
        // The login binds the installed library. A widget cannot supply a path.
        use crate::gui::account::Request;
        if matches!(
            Request::deserialize(request),
            Err(_)
                | Ok(Request::Open {
                    package: Some(_),
                    ..
                })
        ) {
            return Err("account_workspace_unavailable");
        }
        let receipt =
            self.exchange::<WorkspaceResult>(output, input, Command::Workspace { request }, None)?;
        if receipt.result.workspace.0["sequence"] != receipt.sequence {
            return Err(INVALID);
        }
        Ok(receipt.accept("workspace")?.workspace.0)
    }

    pub fn profile(
        &mut self,
        output: &mut impl Write,
        input: &mut impl Read,
    ) -> Result<profile::Profile, &'static str> {
        let receipt = self.exchange::<ProfileResult>(output, input, Command::Profile, None)?;
        if receipt.state != "profile"
            || !email::valid_mailbox(&receipt.result.mailbox)
            || !profile::valid_nickname(&receipt.result.nickname)
        {
            return Err(INVALID);
        }
        let pixels = if receipt.result.present {
            let (_, pixels) = receipt.session.frames.receive(
                input,
                Some(ReplyKind::Result),
                avatar::MAX_BYTES,
            )?;
            avatar::validate(&pixels)?;
            Some(pixels)
        } else {
            None
        };
        let result = receipt.finish();
        Ok(profile::Profile {
            moderation: Some(result.moderation.0),
            mailbox: Some(result.mailbox),
            nickname: result.nickname,
            pixels,
        })
    }

    pub fn set_nickname(
        &mut self,
        output: &mut impl Write,
        input: &mut impl Read,
        nickname: &str,
    ) -> Result<bool, &'static str> {
        if !profile::valid_nickname(nickname) {
            return Err("account_profile_invalid");
        }
        self.exchange::<Decision>(output, input, Command::SetNickname { nickname }, None)
            .and_then(|receipt| receipt.accept("nickname"))
            .map(|decision| decision.accepted)
            .map_err(|_| "account_nickname_unknown")
    }

    pub fn withdraw_avatar(
        &mut self,
        output: &mut impl Write,
        input: &mut impl Read,
        submission: &str,
    ) -> Result<bool, &'static str> {
        parse_hex::<16>(submission).ok_or("account_profile_invalid")?;
        self.exchange::<Decision>(output, input, Command::WithdrawAvatar { submission }, None)
            .and_then(|receipt| receipt.accept("avatar-withdrawal"))
            .map(|decision| decision.accepted)
            .map_err(|_| "account_avatar_unknown")
    }

    pub fn set_avatar(
        &mut self,
        output: &mut impl Write,
        input: &mut impl Read,
        pixels: Zeroizing<Vec<u8>>,
    ) -> Result<Option<bool>, &'static str> {
        avatar::validate(&pixels)?;
        let unknown = "account_avatar_unknown";
        let receipt = self
            .exchange::<AvatarResult>(output, input, Command::SetAvatar, Some(pixels))
            .map_err(|_| unknown)?;
        if !receipt.result.published.is_null() && !receipt.result.published.is_boolean() {
            return Err(unknown);
        }
        Ok(receipt
            .accept("avatar-submitted")
            .map_err(|_| unknown)?
            .published
            .as_bool())
    }

    pub fn announcement(
        &mut self,
        output: &mut impl Write,
        input: &mut impl Read,
        poll: &announcement::Poll,
    ) -> Result<Value, &'static str> {
        poll.validate()?;
        let receipt = self.exchange::<AnnouncementResult>(
            output,
            input,
            Command::Announcement { poll },
            None,
        )?;
        let value = &receipt.result.announcement;
        if !value.is_null() && !value.is_object() {
            return Err(INVALID);
        }
        Ok(receipt.accept("announcement")?.announcement)
    }

    pub fn replace_password(
        &mut self,
        output: &mut impl Write,
        input: &mut impl Read,
        password: &str,
        new_password: &str,
    ) -> Result<bool, &'static str> {
        if !password::valid_user_password(password) || !password::valid_user_password(new_password)
        {
            return Err("account_password_invalid");
        }
        let unknown = "account_password_change_unknown";
        let receipt = self
            .exchange::<Empty>(
                output,
                input,
                Command::ReplacePassword {
                    password,
                    new_password,
                },
                None,
            )
            .map_err(|_| unknown)?;
        match receipt.state.as_str() {
            "password-rejected" => {
                receipt.finish();
                return Ok(false);
            }
            "password-replaced" => (),
            _ => return Err(unknown),
        }
        let (_, bytes) = self
            .frames
            .receive(input, Some(ReplyKind::Result), 320)
            .map_err(|_| unknown)?;
        let commit: PasswordCommit<'_> = parse_request(&bytes).map_err(|_| unknown)?;
        if commit.state != "committed"
            || commit.id != self.id()
            || commit.role != "user"
            || !commit.revokes_all_devices
            || commit.revision == 0
            || parse_hex::<32>(commit.record_hash).is_none_or(|hash| hash == [0; 32])
            || !password::valid_password(commit.password)
        {
            return Err(unknown);
        }
        Ok(true)
    }

    pub fn logout(
        &mut self,
        output: &mut impl Write,
        input: &mut impl Read,
    ) -> Result<&LoginTraffic, &'static str> {
        let receipt = self.exchange::<Empty>(output, input, Command::Logout, None)?;
        if receipt.state != "logged-out" {
            return Err(INVALID);
        }
        Ok(self.traffic())
    }

    fn exchange<T: serde::de::DeserializeOwned>(
        &mut self,
        output: &mut impl Write,
        input: &mut impl Read,
        command: Command<'_>,
        pixels: Option<Zeroizing<Vec<u8>>>,
    ) -> Result<Pending<'_, T>, &'static str> {
        // Only a matching authenticated receipt can authorize another command.
        let sequence = self.next_sequence.take().ok_or(INVALID)?;
        let request = Request { sequence, command };
        let mut bytes = Zeroizing::new(Vec::with_capacity(512));
        serde_json::to_writer(&mut *bytes, &request).map_err(|_| "server_request_invalid")?;
        self.frames.send(output, bytes)?;
        if let Some(pixels) = pixels {
            self.frames.send(output, pixels)?;
        }
        let limit = match request.command {
            Command::Workspace { .. } => 16 * 1024 + ENVELOPE_FIELDS,
            Command::Announcement { .. } => announcement::MAX_BYTES + ENVELOPE_FIELDS,
            _ => 4096,
        };
        let (_, body) = self.frames.receive(input, Some(ReplyKind::Result), limit)?;
        let reply: Receipt<T> = parse_request(&body).map_err(|_| INVALID)?;
        if reply.sequence != sequence
            || reply.id != self.identity.id
            || reply.role != "user"
            || reply.authority != self.identity.authority
            || reply.deployment != self.identity.deployment
            || reply.authentication != "password"
            || !reply.traffic.0.valid()
        {
            return Err(INVALID);
        }
        self.identity.traffic = reply.traffic.0;
        Ok(Pending {
            session: self,
            sequence,
            state: reply.state,
            result: reply.result,
        })
    }
}

struct Pending<'a, T> {
    session: &'a mut FrontendSession,
    sequence: u32,
    state: String,
    result: T,
}

impl<T> Pending<'_, T> {
    fn accept(self, expected: &str) -> Result<T, &'static str> {
        if self.state != expected {
            return Err(INVALID);
        }
        Ok(self.finish())
    }

    fn finish(self) -> T {
        self.session.next_sequence = self.sequence.checked_add(1);
        self.result
    }
}
