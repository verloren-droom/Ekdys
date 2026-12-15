//! Native login selection and identity receipt, independent of the window and IPC.

mod management;

use super::{
    FrontendFrames, FrontendSession, ReplyKind,
    server_frames::{parse_request, selected_public_profile},
};
use crate::server_profile::MAX_PROFILE_BYTES;
use ekdys_core::{JsonObject, encoding::parse_hex};
use ekdys_peer::account::{
    email::valid_mailbox,
    password::{UserSelection, valid_user_password},
};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use zeroize::Zeroizing;

#[derive(Serialize)]
#[serde(untagged)]
pub enum FrontendCredential<'a> {
    Password {
        password: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        remember: Option<&'a str>,
    },
    Resume {
        resume: &'a str,
    },
}

pub struct FrontendLogin<'a> {
    profile: &'a str,
    binding: &'a str,
    origin: String,
    authority: String,
    deployment: String,
    administrator: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Request<'a> {
    profile: &'a str,
    connection_sha256: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    library: Option<&'a str>,
    user: &'a str,
    #[serde(flatten)]
    credential: FrontendCredential<'a>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LoginTraffic {
    pub uploaded: u64,
    pub downloaded: u64,
    pub elapsed_micros: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LoginReceipt {
    pub id: String,
    #[serde(deserialize_with = "traffic_object")]
    pub traffic: LoginTraffic,
    sequence: u32,
    state: String,
    role: String,
    pub(super) authority: String,
    pub(super) deployment: String,
    authentication: String,
}

impl LoginTraffic {
    pub(super) fn valid(&self) -> bool {
        const MAX_EXACT_INTEGER: u64 = (1 << 53) - 1;
        self.uploaded <= MAX_EXACT_INTEGER
            && self.downloaded <= MAX_EXACT_INTEGER
            && (1..=16_000_000).contains(&self.elapsed_micros)
    }
}

impl<'a> FrontendLogin<'a> {
    pub fn new(profile: &'a str, binding: &'a str) -> Result<Self, &'static str> {
        if !(1..=MAX_PROFILE_BYTES).contains(&profile.len()) {
            return Err("server_profile_size");
        }
        let server = selected_public_profile(profile, binding, binding)?;
        let (authority, deployment) = server
            .password_selection()?
            .ok_or("server_profile_invalid")?;
        Ok(Self {
            profile,
            binding,
            origin: server.origin().to_owned(),
            authority: authority.to_owned(),
            deployment: deployment.to_owned(),
            administrator: server.administrator_profile(),
        })
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn send(
        &self,
        frames: &FrontendFrames,
        output: &mut impl Write,
        user: &str,
        credential: FrontendCredential<'_>,
        library: Option<&str>,
    ) -> Result<(), &'static str> {
        let subject = self.subject(user);
        match &credential {
            FrontendCredential::Password { password, remember }
                if !self.administrator
                    && (subject || valid_mailbox(user))
                    && valid_user_password(password)
                    && remember.is_none_or(valid_token) => {}
            FrontendCredential::Resume { resume } if subject && valid_token(resume) => {}
            _ => return Err("server_request_invalid"),
        }
        let request = Request {
            profile: self.profile,
            connection_sha256: self.binding,
            library,
            user,
            credential,
        };
        let mut bytes = Zeroizing::new(Vec::with_capacity(self.profile.len() + 1024));
        serde_json::to_writer(&mut *bytes, &request).map_err(|_| "server_request_invalid")?;
        frames.send(output, bytes)
    }

    pub fn receive(
        &self,
        frames: FrontendFrames,
        input: &mut impl Read,
        user: &str,
    ) -> Result<FrontendSession, &'static str> {
        let identity = self.read_receipt(&frames, input, user)?;
        Ok(FrontendSession::new(frames, identity))
    }

    fn read_receipt(
        &self,
        frames: &FrontendFrames,
        input: &mut impl Read,
        user: &str,
    ) -> Result<LoginReceipt, &'static str> {
        let (_, body) = frames.receive(input, Some(ReplyKind::Result), 4096)?;
        let invalid = "account_connection_failed";
        let reply: LoginReceipt = parse_request(&body).map_err(|_| invalid)?;
        if reply.sequence != 0
            || reply.state != "logged-in"
            || reply.role != "user"
            || reply.authentication != "password"
            || reply.authority != self.authority
            || reply.deployment != self.deployment
            || !self.subject(&reply.id)
            || (self.subject(user) && reply.id != user)
            || !reply.traffic.valid()
        {
            return Err(invalid);
        }
        Ok(reply)
    }

    fn subject(&self, user: &str) -> bool {
        UserSelection::new(&self.authority, &self.deployment, user).is_ok()
    }
}

fn traffic_object<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<LoginTraffic, D::Error> {
    JsonObject::deserialize(decoder).map(|JsonObject(traffic)| traffic)
}

fn valid_token(token: &str) -> bool {
    parse_hex::<32>(token).is_some_and(|value| value != [0; 32])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account_channel::server_frames;
    use crate::server_channel::LocalCipher;
    use serde_json::json;

    #[test]
    fn login_receipt_requires_the_selected_deployment_and_requested_subject() {
        let binding = "01".repeat(32);
        let login = FrontendLogin {
            profile: "",
            origin: String::new(),
            binding: &binding,
            authority: "02".repeat(32),
            deployment: "03".repeat(32),
            administrator: false,
        };
        let mut root = Vec::new();
        let frontend = FrontendFrames::begin(&binding, &mut root).unwrap();
        let cli = LocalCipher::new(
            server_frames::read_root(&mut root.as_slice()).unwrap(),
            &binding,
        )
        .unwrap();
        let id = format!("user:{}", "04".repeat(16));
        let token = "0a".repeat(32);
        for library in [None, Some("synthetic plugin library")] {
            let mut request = Vec::new();
            login
                .send(
                    &frontend,
                    &mut request,
                    &id,
                    FrontendCredential::Resume { resume: &token },
                    library,
                )
                .unwrap();
            let body = server_frames::request(&mut request.as_slice(), &cli).unwrap();
            let decoded: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(decoded.get("library").is_some(), library.is_some());
            assert_eq!(decoded["library"].as_str(), library);
        }
        let receipt = json!({
            "id": id, "traffic": {"uploaded": 20, "downloaded": 40, "elapsedMicros": 500},
            "sequence": 0, "state": "logged-in", "role": "user", "authentication": "password",
            "authority": login.authority, "deployment": login.deployment,
        });
        let wire = |receipt: &serde_json::Value| {
            let mut wire = Vec::new();
            server_frames::deliver(&mut wire, &cli, ReplyKind::Result as u8, receipt).unwrap();
            wire
        };
        let received = login
            .read_receipt(&frontend, &mut wire(&receipt).as_slice(), &id)
            .unwrap();
        assert_eq!(received.id, id);
        let received = login
            .read_receipt(
                &frontend,
                &mut wire(&receipt).as_slice(),
                "member@example.test",
            )
            .unwrap();
        assert_eq!(received.id, id);

        let other_user = format!("user:{}", "05".repeat(16));
        for (field, wrong) in [
            ("id", json!(other_user)),
            ("authority", json!("07".repeat(32))),
            ("deployment", json!("08".repeat(32))),
            ("sequence", json!(1)),
            ("role", json!("administrator")),
            ("traffic", json!([20, 40, 500])),
        ] {
            let mut changed = receipt.clone();
            changed[field] = wrong;
            assert_eq!(
                login
                    .read_receipt(&frontend, &mut wire(&changed).as_slice(), &id)
                    .err(),
                Some("account_connection_failed")
            );
        }

        for complete in [true, false] {
            let mut root = Vec::new();
            let frames = FrontendFrames::begin(&binding, &mut root).unwrap();
            let cipher = LocalCipher::new(
                server_frames::read_root(&mut root.as_slice()).unwrap(),
                &binding,
            )
            .unwrap();
            let mut input = Vec::new();
            let mut terminal = receipt.clone();
            terminal["state"] = "password-replaced".into();
            terminal["sequence"] = 1.into();
            for frame in [&receipt, &terminal] {
                server_frames::deliver(&mut input, &cipher, 2, frame).unwrap();
            }
            if complete {
                let committed = json!({
                    "state": "committed", "role": "user", "id": id,
                    "revision": 4, "recordHash": "03".repeat(32),
                    "revokesAllDevices": true, "password": "0a".repeat(32),
                });
                server_frames::deliver(&mut input, &cipher, 2, &committed).unwrap();
            }
            let mut input = input.as_slice();
            let mut session = login.receive(frames, &mut input, &id).unwrap();
            let mut output = Vec::new();
            let result =
                session.replace_password(&mut output, &mut input, "old-password", "new-password");
            assert_eq!(
                result,
                if complete {
                    Ok(true)
                } else {
                    Err("account_password_change_unknown")
                }
            );
            let sent = output.len();
            assert!(session.check(&mut output, &mut input).is_err());
            assert_eq!(output.len(), sent);
        }

        let mut session = login
            .receive(frontend, &mut wire(&receipt).as_slice(), &id)
            .unwrap();
        let mut command = Vec::new();
        // A valid but stale login receipt cannot acknowledge a session command.
        assert_eq!(
            session
                .check(&mut command, &mut wire(&receipt).as_slice())
                .err(),
            Some("account_connection_failed")
        );
        let sent = command.len();
        assert!(sent > 0);
        assert!(
            session
                .check(&mut command, &mut wire(&receipt).as_slice())
                .is_err()
        );
        assert_eq!(command.len(), sent);
    }
}
