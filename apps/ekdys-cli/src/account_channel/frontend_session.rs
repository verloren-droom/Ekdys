//! Ownership and receipt validation for authenticated frontend commands.

use super::{
    FrontendFrames, LoginTraffic, ReplyKind, frontend_login::LoginReceipt,
    server_frames::parse_request,
};
use ekdys_core::JsonObject;
use ekdys_peer::account::{avatar, email, profile};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{Read, Write};
use zeroize::Zeroizing;

const IDENTITY_LIMIT: usize = 4096;
const WORKSPACE_LIMIT: usize = 16 * 1024 + 1024;
const INVALID: &str = "account_connection_failed";

pub struct FrontendSession {
    frames: FrontendFrames,
    identity: LoginReceipt,
    next_sequence: Option<u32>,
}

#[derive(Serialize)]
#[serde(tag = "operation", rename_all = "lowercase")]
enum Command<'a> {
    Whoami { sequence: u32 },
    Workspace { sequence: u32, request: &'a Value },
    Profile { sequence: u32 },
    Logout { sequence: u32 },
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
    #[serde(deserialize_with = "super::server_frames::secret_text")]
    nickname: Zeroizing<String>,
    #[serde(deserialize_with = "super::server_frames::secret_text")]
    mailbox: Zeroizing<String>,
    moderation: JsonObject<profile::Moderation>,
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
        let sequence = self.take_sequence()?;
        self.exchange::<Empty>(
            output,
            input,
            Command::Whoami { sequence },
            "logged-in",
            sequence,
        )?;
        self.next_sequence = sequence.checked_add(1);
        Ok(&self.identity.traffic)
    }

    pub fn workspace(
        &mut self,
        output: &mut impl Write,
        input: &mut impl Read,
        request: &Value,
    ) -> Result<Value, &'static str> {
        let sequence = self.take_sequence()?;
        let result: WorkspaceResult = self.exchange(
            output,
            input,
            Command::Workspace { sequence, request },
            "workspace",
            sequence,
        )?;
        let JsonObject(workspace) = result.workspace;
        if workspace["sequence"] != sequence {
            return Err(INVALID);
        }
        self.next_sequence = sequence.checked_add(1);
        Ok(workspace)
    }

    pub fn profile(
        &mut self,
        output: &mut impl Write,
        input: &mut impl Read,
    ) -> Result<profile::Profile, &'static str> {
        let sequence = self.take_sequence()?;
        let result: ProfileResult = self.exchange(
            output,
            input,
            Command::Profile { sequence },
            "profile",
            sequence,
        )?;
        if !email::valid_mailbox(&result.mailbox) || !profile::valid_nickname(&result.nickname) {
            return Err(INVALID);
        }
        let pixels = if result.present {
            let (_, pixels) =
                self.frames
                    .receive(input, Some(ReplyKind::Result), avatar::MAX_BYTES)?;
            avatar::validate(&pixels)?;
            Some(pixels)
        } else {
            None
        };
        self.next_sequence = sequence.checked_add(1);
        Ok(profile::Profile {
            moderation: Some(result.moderation.0),
            mailbox: Some(result.mailbox),
            nickname: result.nickname,
            pixels,
        })
    }

    pub fn logout(
        &mut self,
        output: &mut impl Write,
        input: &mut impl Read,
    ) -> Result<&LoginTraffic, &'static str> {
        let sequence = self.take_sequence()?;
        self.exchange::<Empty>(
            output,
            input,
            Command::Logout { sequence },
            "logged-out",
            sequence,
        )?;
        Ok(&self.identity.traffic)
    }

    fn take_sequence(&mut self) -> Result<u32, &'static str> {
        // Only an authenticated receipt allows another command. A failed
        // exchange may already have committed and cannot be retried here.
        self.next_sequence.take().ok_or(INVALID)
    }

    fn exchange<T: serde::de::DeserializeOwned>(
        &mut self,
        output: &mut impl Write,
        input: &mut impl Read,
        command: Command<'_>,
        state: &str,
        sequence: u32,
    ) -> Result<T, &'static str> {
        let request = serde_json::to_vec(&command).map_err(|_| "server_request_invalid")?;
        self.frames.send(output, Zeroizing::new(request))?;
        let (_, body) = self.frames.receive(
            input,
            Some(ReplyKind::Result),
            if state == "workspace" {
                WORKSPACE_LIMIT
            } else {
                IDENTITY_LIMIT
            },
        )?;
        let reply: Receipt<T> = parse_request(&body).map_err(|_| INVALID)?;
        if reply.sequence != sequence
            || reply.state != state
            || reply.id != self.identity.id
            || reply.role != "user"
            || reply.authority != self.identity.authority
            || reply.deployment != self.identity.deployment
            || reply.authentication != "password"
            || reply.traffic.0.elapsed_micros == 0
        {
            return Err(INVALID);
        }
        self.identity.traffic = reply.traffic.0;
        Ok(reply.result)
    }
}
