//! A management connection carries one action. Confirm only the exact returned challenge.

use super::{FrontendCredential, FrontendFrames, FrontendLogin, ReplyKind, Request, parse_request};
use ekdys_core::encoding::parse_hex;
use ekdys_peer::account::management::{Action, MAX_BYTES};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{Read, Write};
use zeroize::Zeroizing;

const FAILED: &str = "account_connection_failed";
const UNKNOWN: &str = "account_management_unknown";

#[derive(Serialize)]
struct ManagementRequest<'a> {
    #[serde(flatten)]
    login: Request<'a>,
    action: &'a Action,
    revoke: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Challenge<'a> {
    state: &'a str,
    instance: &'a str,
    deployment: &'a str,
    action: Action,
    confirmation: &'a str,
}

impl FrontendLogin<'_> {
    pub fn manage(
        &self,
        output: &mut impl Write,
        input: &mut impl Read,
        user: &str,
        credential: FrontendCredential<'_>,
        action: &Action,
        revoke: bool,
    ) -> Result<Value, &'static str> {
        if !self.administrator || (revoke && *action != Action::Status) {
            return Err(FAILED);
        }
        let request = ManagementRequest {
            login: Request {
                profile: self.profile,
                connection_sha256: self.binding,
                user,
                library: None,
                credential,
            },
            action,
            revoke,
        };
        let mut bytes = Zeroizing::new(Vec::with_capacity(self.profile.len() + MAX_BYTES + 1024));
        serde_json::to_writer(&mut *bytes, &request).map_err(|_| FAILED)?;
        let frames = FrontendFrames::begin(self.binding, output)?;
        frames.send(output, bytes)?;
        let (kind, body) = frames.receive(input, None, MAX_BYTES)?;
        if kind == ReplyKind::Result {
            return parse_request(&body);
        }
        let challenge: Challenge<'_> = parse_request(&body)?;
        if challenge.state != "confirmation-required"
            || challenge.instance != self.authority
            || challenge.deployment != self.deployment
            || challenge.action != *action
            || !action.changes_state()
            || parse_hex::<32>(challenge.confirmation).is_none()
        {
            return Err(FAILED);
        }
        let confirmation = serde_json::json!({"confirmation": challenge.confirmation});
        frames
            .send(
                output,
                Zeroizing::new(confirmation.to_string().into_bytes()),
            )
            .map_err(|_| UNKNOWN)?;
        let (_, reply) = frames
            .receive(input, Some(ReplyKind::Result), MAX_BYTES)
            .map_err(|_| UNKNOWN)?;
        parse_request(&reply).map_err(|_| UNKNOWN)
    }
}
