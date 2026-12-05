//! Reuse the original self-password transaction, including its delivery checks.
use super::*;
use ekdys_peer::account::{Candidate, password, rotation as protocol};
#[derive(Clone, Copy)]
pub enum PasswordChangePhase {
    Prepared,
    Committed,
}

impl UserDirectory {
    pub fn serve_password_rotation(
        &mut self,
        listener: &Listener,
        pairing: Pairing,
        selected: &password::UserSelection,
        network: &Control<'_>,
        control: &MailControl<'_>,
        mut observe: impl FnMut(
            &ekdys_peer::account::Candidate,
            PasswordChangePhase,
        ) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.require_current(control)?;
        self.selected_user(selected)?;
        if !pairing.has_scope(protocol::SCOPE) {
            return Err("peer_scope_mismatch");
        }
        let submitted = std::cell::Cell::new(false);
        let started = Instant::now();
        let result = listener
            .converse(pairing, &network.with_limit(4096), |conversation| {
                let (mut session, secret) =
                    self.authenticate_password_material(conversation, selected, started, control)?;
                let result = (|| {
                    self.remote_identity(
                        &mut session,
                        selected.user,
                        &password::identity(selected)?,
                        conversation,
                        control,
                        &[],
                    )?;
                    if *conversation.receive()? != [6] {
                        return Err("peer_account_protocol");
                    }
                    let prepared = self.prepare_password_rotation(
                        &mut session,
                        std::str::from_utf8(&secret).map_err(|_| "account_unauthorized")?,
                        control,
                    )?;
                    drop(secret);
                    let candidate = ekdys_peer::account::Candidate {
                        hash: parse_hex(prepared.candidate().record_hash()).expect("own hash"),
                        revision: prepared.candidate().revision(),
                    };
                    conversation.check_release()?;
                    observe(&candidate, PasswordChangePhase::Prepared)?;
                    conversation.send(&candidate.bytes()?)?;
                    if conversation.receive()?.as_slice() != candidate.hash {
                        return Err("user_directory_confirmation");
                    }
                    conversation.check_release()?;
                    submitted.set(true);
                    let mut delivery = Zeroizing::new(Vec::with_capacity(320));
                    prepared.commit_guarded(
                        &encode_hex(&candidate.hash),
                        &mut *delivery,
                        &|| conversation.check_release(),
                    )?;
                    self.require_current(control)?;
                    send_credential(conversation, &candidate, &selected.user, &delivery)?;
                    self.require_current(control)?;
                    observe(&candidate, PasswordChangePhase::Committed)?;
                    self.require_current(control)
                })();
                session.logout();
                result
            })
            .and_then(|()| self.require_current(control));
        result.map_err(|error| {
            if submitted.get() {
                if error.contains("cleanup_failed") {
                    "user_password_rotation_unknown_cleanup_failed"
                } else {
                    "user_password_rotation_unknown"
                }
            } else {
                error
            }
        })
    }
}

impl DirectoryAccess<'_> {
    pub(super) fn rotate_password(
        &mut self,
        session: &mut UserSession,
        user: &[u8; 16],
        conversation: &mut Conversation<'_, '_>,
        control: &MailControl<'_>,
    ) -> Result<bool, &'static str> {
        let secret = conversation.receive()?;
        let (current, chosen) = secret.split_at_checked(64).ok_or("account_unauthorized")?;
        let password = std::str::from_utf8(current)
            .ok()
            .filter(|value| password::valid_password(value))
            .ok_or("account_unauthorized")?;
        let chosen = if chosen.is_empty() {
            None
        } else {
            let raw = chosen.strip_prefix(&[1]).ok_or("peer_account_protocol")?;
            Some(password::user_password(
                std::str::from_utf8(raw).map_err(|_| "peer_account_password_invalid")?,
            )?)
        };
        let prepared = match self.with(control, |owner| {
            owner.prepare_password_candidate(session, password, chosen, control)
        }) {
            Ok(prepared) => prepared,
            Err("account_unauthorized" | "user_login_rate_limited") => {
                conversation.check_release()?;
                return conversation.send(&[0]).map(|()| false);
            }
            Err(error) => return Err(error),
        };
        drop(secret);
        let candidate = Candidate {
            hash: parse_hex(prepared.selection().record_hash()).expect("own hash"),
            revision: prepared.selection().revision(),
        };
        conversation.check_release()?;
        conversation.send(&candidate.bytes()?)?;
        if conversation.receive()?.as_slice() != candidate.hash {
            return Err("user_directory_confirmation");
        }
        conversation.check_release()?;
        self.with(control, |owner| {
            let mut delivery = Zeroizing::new(Vec::with_capacity(320));
            prepared.resume(owner, session, control)?.commit_guarded(
                &encode_hex(&candidate.hash),
                &mut *delivery,
                &|| conversation.check_release(),
            )?;
            send_credential(conversation, &candidate, user, &delivery)?;
            owner.require_current(control).map(|()| true)
        })
        .map_err(|error| {
            if error.contains("cleanup_failed") {
                "user_password_rotation_unknown_cleanup_failed"
            } else {
                "user_password_rotation_unknown"
            }
        })
    }
}

fn send_credential(
    conversation: &mut Conversation<'_, '_>,
    candidate: &Candidate,
    user: &[u8; 16],
    delivery: &[u8],
) -> Result<(), &'static str> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Credential<'a> {
        id: &'a str,
        role: &'a str,
        record_hash: &'a str,
        revision: u64,
        password: &'a str,
    }
    let value: Credential<'_> =
        serde_json::from_slice(delivery).map_err(|_| "user_password_rotation_unknown")?;
    if value.id != format!("user:{}", encode_hex(user))
        || value.role != "user"
        || value.record_hash != encode_hex(&candidate.hash)
        || value.revision != candidate.revision
        || !password::valid_password(value.password)
    {
        return Err("user_password_rotation_unknown");
    }
    let mut response = Zeroizing::new(candidate.bytes()?);
    response.extend_from_slice(value.password.as_bytes());
    conversation.check_release()?;
    conversation.send(&response)?;
    conversation.check_release()
}
