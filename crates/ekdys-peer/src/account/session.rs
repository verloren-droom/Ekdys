//! Connection-bound ordinary device authentication, never a bearer or grant.
use super::{
    DeviceChallenge, DeviceSelection, SELECTION_BYTES, announcement, avatar, device, plugins,
    profile,
};
use crate::Conversation;
use zeroize::Zeroizing;
pub const SCOPE: &str = "dev.ekdys.account-session";
const DOMAIN: &[u8] = b"Ekdys remote account device\0\x01";
const IDENTITY: &[u8] = b"Ekdys remote account identity\0\x01";
pub const MAX_COMMANDS: u8 = 32;
pub const ATTACHMENT_COMMAND_BYTES: usize = 2 + size_of::<u64>();

fn attachment_header(sequence: u64) -> [u8; ATTACHMENT_COMMAND_BYTES] {
    let mut header = [0; ATTACHMENT_COMMAND_BYTES];
    header[1..ATTACHMENT_COMMAND_BYTES - 1].copy_from_slice(&sequence.to_be_bytes());
    header[ATTACHMENT_COMMAND_BYTES - 1] = plugins::CALL;
    header
}

#[derive(Default)]
pub struct AttachmentSequence(u64);

impl AttachmentSequence {
    fn next(&self) -> Result<u64, &'static str> {
        self.0.checked_add(1).ok_or("peer_account_command_invalid")
    }

    pub fn accept(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        let next = self.next()?;
        if !frame.starts_with(&attachment_header(next)) {
            return Err("peer_account_command_invalid");
        }
        self.0 = next;
        Ok(())
    }
}

pub fn challenge(
    selection: &DeviceSelection,
    local: &[u8],
    binding: &[u8; 32],
) -> Result<Vec<u8>, &'static str> {
    selection.validate()?;
    if !DeviceChallenge::login_matches(local, selection) {
        return Err("peer_account_protocol");
    }
    let mut message = Vec::with_capacity(DOMAIN.len() + SELECTION_BYTES + device::BYTES + 32);
    message.extend_from_slice(DOMAIN);
    message.extend_from_slice(&selection.to_bytes()?);
    message.extend_from_slice(local);
    message.extend_from_slice(binding);
    Ok(message)
}
pub fn check_challenge(
    message: &[u8],
    selection: &DeviceSelection,
    binding: &[u8; 32],
) -> Result<(), &'static str> {
    let offset = DOMAIN.len() + SELECTION_BYTES;
    if message.len() != offset + device::BYTES + 32
        || !message.starts_with(DOMAIN)
        || message != challenge(selection, &message[offset..offset + device::BYTES], binding)?
    {
        return Err("peer_account_protocol");
    }
    Ok(())
}
pub fn identity(selection: &DeviceSelection) -> Result<Vec<u8>, &'static str> {
    let mut bytes = IDENTITY.to_vec();
    bytes.extend_from_slice(&selection.to_bytes()?);
    bytes.push(1); // Fixed ordinary user; no role input or administrator command.
    Ok(bytes)
}
pub fn command(bytes: &[u8], sequence: u8, limit: u8, live: bool) -> Result<u8, &'static str> {
    if sequence == 0
        || sequence > limit
        || bytes.len() != 2
        || bytes[0] != sequence
        || !(matches!(bytes[1], 1 | 2)
            || live
                && matches!(
                    bytes[1],
                    profile::READ
                        | profile::WITHDRAW_AVATAR
                        | profile::WRITE_NICKNAME
                        | plugins::PROFILE
                        | avatar::WRITE
                        | plugins::OPEN
                        | plugins::CHECK
                        | plugins::CLOSE
                        | plugins::FOREGROUND
                        | plugins::CALL
                        | announcement::READ
                        | super::rotation::REPLACE
                        | super::presence::COMMAND
                        | super::presence::CONNECTION
                ))
    {
        return Err("peer_account_command_invalid");
    }
    Ok(bytes[1])
}

/// A borrowed connection state machine; the remote directory owns authority.
pub struct AccountSession<'a, 'b, 'c> {
    conversation: &'a mut Conversation<'b, 'c>,
    identity: Vec<u8>,
    sequence: u8,
    attachment_sequence: AttachmentSequence,
    closed: bool,
    logged_out: bool,
}
impl AccountSession<'_, '_, '_> {
    pub fn supports_attachment_pages(&self) -> bool {
        self.conversation.supports_attachment_calls()
    }

    pub fn whoami(&mut self) -> Result<(), &'static str> {
        self.request(1)
    }
    pub fn logout(&mut self) -> Result<(), &'static str> {
        self.request(2)
    }
    fn request(&mut self, operation: u8) -> Result<(), &'static str> {
        let request = self.begin(operation)?;
        let response = self.conversation.receive()?;
        let mut expected = request.to_vec();
        if operation == 1 {
            expected.extend_from_slice(&self.identity);
        }
        if *response != expected {
            return Err("peer_account_protocol");
        }
        self.closed = operation == 2;
        self.logged_out = operation == 2;
        Ok(())
    }
    fn begin(&mut self, operation: u8) -> Result<[u8; 2], &'static str> {
        if self.closed || self.sequence >= self.conversation.command_limit() {
            return Err("peer_account_session_closed");
        }
        self.sequence += 1;
        // Any failed request retires this local handle; no replay after unknown.
        self.closed = true;
        let request = [self.sequence, operation];
        self.conversation.send(&request)?;
        Ok(request)
    }
    pub fn replace_password(
        &mut self,
        user: [u8; 16],
        password: &str,
        chosen: Option<&str>,
        confirmation: &super::rotation::Confirmation,
    ) -> Result<Option<super::rotation::Receipt>, &'static str> {
        if !self.conversation.is_live()
            || !super::password::valid_password(password)
            || chosen.is_some_and(|value| !super::password::valid_user_password(value))
        {
            return Err("peer_account_protocol");
        }
        self.begin(super::rotation::REPLACE)?;
        let length = password.len() + chosen.map_or(0, |value| 1 + value.len());
        let mut request = Zeroizing::new(Vec::with_capacity(length));
        request.extend_from_slice(password.as_bytes());
        if let Some(chosen) = chosen {
            request.push(1);
            request.extend_from_slice(chosen.as_bytes());
        }
        self.conversation.send(&request)?;
        drop(request);
        let receipt = super::rotation::finish(
            self.conversation,
            user,
            |candidate| Ok(candidate.hash),
            confirmation,
            true,
        )?;
        self.logged_out = receipt.is_some();
        self.closed = self.logged_out;
        Ok(receipt)
    }

    pub fn device_presence(
        &mut self,
        platform: Option<super::presence::Platform>,
    ) -> Result<super::presence::Listing, &'static str> {
        if !self.conversation.is_live() {
            return Err("peer_scope_mismatch");
        }
        if !self.conversation.supports_device_directory() {
            return Err("account_presence_unavailable");
        }
        let prefix = self.begin(super::presence::COMMAND)?;
        let value = serde_json::to_vec(&platform).map_err(|_| "account_presence_invalid")?;
        self.conversation.send(&value)?;
        let frame = self.conversation.receive()?;
        let body = frame
            .strip_prefix(prefix.as_slice())
            .ok_or("account_presence_invalid")?;
        let listing: super::presence::Listing =
            serde_json::from_slice(body).map_err(|_| "account_presence_invalid")?;
        listing.validate()?;
        if listing.connection_status.is_some() != self.conversation.supports_device_connections() {
            return Err("account_presence_invalid");
        }
        self.closed = false;
        Ok(listing)
    }

    pub fn device_connection(
        &mut self,
        request: &super::presence::ConnectionRequest,
    ) -> Result<Option<super::presence::Connection>, &'static str> {
        if !self.conversation.supports_device_connections() {
            return Err("account_device_connection_unavailable");
        }
        request.validate()?;
        let payload = serde_json::to_vec(request).map_err(|_| "account_connection_invalid")?;
        let prefix = self.begin(super::presence::CONNECTION)?;
        self.conversation.send(&payload)?;
        let frame = self.conversation.receive()?;
        let body = frame
            .strip_prefix(prefix.as_slice())
            .ok_or("account_connection_invalid")?;
        let connection: Option<super::presence::Connection> =
            serde_json::from_slice(body).map_err(|_| "account_connection_invalid")?;
        if let Some(connection) = &connection {
            connection.validate()?;
        }
        self.closed = false;
        Ok(connection)
    }

    pub fn profile(&mut self) -> Result<profile::Profile, &'static str> {
        self.read_profile(profile::READ, None)?
            .ok_or("account_profile_invalid")
    }

    /// Read only the parent account's display fields, subject to an explicit
    /// deployment policy and the exact active plugin lease.
    pub fn plugin_profile(
        &mut self,
        package: &plugins::PackageDigest,
        id: &plugins::SessionId,
    ) -> Result<Option<profile::Profile>, &'static str> {
        let request = Zeroizing::new(plugins::session_payload(package, id));
        self.read_profile(plugins::PROFILE, Some(&*request))
    }

    fn read_profile(
        &mut self,
        operation: u8,
        request: Option<&[u8]>,
    ) -> Result<Option<profile::Profile>, &'static str> {
        if !self.conversation.is_live() {
            return Err("peer_scope_mismatch");
        }
        let prefix = self.begin(operation)?;
        if let Some(request) = request {
            self.conversation.send(request)?;
        }
        let value = profile::receive(self.conversation, prefix)?;
        self.closed = operation == profile::READ && value.is_none();
        Ok(value)
    }

    pub fn set_nickname(&mut self, nickname: &str) -> Result<bool, &'static str> {
        if !self.conversation.is_live() {
            return Err("peer_scope_mismatch");
        }
        if !profile::valid_nickname(nickname) {
            return Ok(false);
        }
        let unknown = "account_nickname_unknown";
        let prefix = self.begin(profile::WRITE_NICKNAME)?;
        // The frame format forbids an empty body; 0 marks an empty nickname.
        let mut payload = Zeroizing::new(Vec::with_capacity(1 + nickname.len()));
        payload.push(nickname.len() as u8);
        payload.extend_from_slice(nickname.as_bytes());
        self.conversation.send(&payload).map_err(|_| unknown)?;
        let response = self.conversation.receive().map_err(|_| unknown)?;
        let accepted = match response.strip_prefix(&prefix) {
            Some([0]) => false,
            Some([1]) => true,
            _ => return Err(unknown),
        };
        self.closed = false;
        Ok(accepted)
    }

    /// Returns the server decision: Some(true) for publication, Some(false) for review and None for a declined change.
    pub fn set_avatar(&mut self, pixels: &[u8]) -> Result<Option<bool>, &'static str> {
        if !self.conversation.is_live() {
            return Err("peer_scope_mismatch");
        }
        avatar::validate(pixels)?;
        let [sequence, operation] = self.begin(avatar::WRITE)?;
        avatar::send(self.conversation, pixels, &|| Ok(()))
            .map_err(|_| "account_avatar_unknown")?;
        let reply = self
            .conversation
            .receive()
            .map_err(|_| "account_avatar_unknown")?;
        let published = match reply.strip_prefix(&[sequence, operation]) {
            Some([0]) => None,
            Some([1]) => Some(true),
            Some([2]) => Some(false),
            _ => return Err("account_avatar_unknown"),
        };
        self.closed = false;
        Ok(published)
    }

    pub fn withdraw_avatar(&mut self, id: &[u8; 16]) -> Result<bool, &'static str> {
        if !self.conversation.is_live() {
            return Err("peer_scope_mismatch");
        }
        let prefix = self.begin(profile::WITHDRAW_AVATAR)?;
        let unknown = "account_avatar_unknown";
        self.conversation.send(id).map_err(|_| unknown)?;
        let reply = self.conversation.receive().map_err(|_| unknown)?;
        let result = match reply.strip_prefix(&prefix) {
            Some([1]) => true,
            Some([0]) => false,
            _ => return Err(unknown),
        };
        self.closed = false;
        Ok(result)
    }

    pub fn announcement(
        &mut self,
        poll: &announcement::Poll,
    ) -> Result<Option<announcement::Delivery>, &'static str> {
        if !self.conversation.is_live() {
            return Ok(None);
        }
        poll.validate()?;
        let body = serde_json::to_vec(poll).map_err(|_| "announcement_invalid")?;
        let prefix = self.begin(announcement::READ)?;
        self.conversation.send(&body)?;
        let frame = self.conversation.receive()?;
        let payload = frame.strip_prefix(&prefix).ok_or("peer_account_protocol")?;
        let value = announcement::parse(payload)?;
        self.closed = false;
        Ok(value)
    }

    pub fn open_plugin(
        &mut self,
        package: &plugins::PackageDigest,
        background: bool,
    ) -> Result<plugins::OpenReply<Zeroizing<plugins::SessionId>>, &'static str> {
        let (prefix, response) =
            self.plugin_exchange(plugins::OPEN, &plugins::open_payload(package, background))?;
        let result = match response.as_slice() {
            [s, op, plugins::OPEN_DENIED] if [*s, *op] == prefix => plugins::OpenReply::Denied,
            [s, op, plugins::OPEN_PACKAGE_NOT_SELECTED] if [*s, *op] == prefix => {
                plugins::OpenReply::PackageNotSelected
            }
            [s, op, plugins::OPEN_SERVICE_UNAVAILABLE] if [*s, *op] == prefix => {
                plugins::OpenReply::ServiceUnavailable
            }
            [s, op, plugins::OPENED, id @ ..]
                if [*s, *op] == prefix && id.len() == 32 && id != [0; 32] =>
            {
                plugins::OpenReply::Opened(Zeroizing::new(
                    id.try_into().expect("checked session ID length"),
                ))
            }
            _ => return Err("account_plugin_protocol"),
        };
        self.closed = false;
        Ok(result)
    }

    pub fn check_plugin(
        &mut self,
        package: &plugins::PackageDigest,
        id: &plugins::SessionId,
    ) -> Result<bool, &'static str> {
        let request = Zeroizing::new(plugins::session_payload(package, id));
        self.plugin_ack(plugins::CHECK, &*request)
    }

    pub fn close_plugin(
        &mut self,
        package: &plugins::PackageDigest,
        id: &plugins::SessionId,
    ) -> Result<bool, &'static str> {
        let request = Zeroizing::new(plugins::session_payload(package, id));
        self.plugin_ack(plugins::CLOSE, &*request)
    }

    pub fn set_plugin_foreground(&mut self, foreground: bool) -> Result<(), &'static str> {
        if !self.plugin_ack(plugins::FOREGROUND, &[u8::from(foreground)])? {
            return Err("account_plugin_protocol");
        }
        Ok(())
    }

    pub fn call_plugin(
        &mut self,
        package: &plugins::PackageDigest,
        id: &plugins::SessionId,
        value: &str,
    ) -> Result<plugins::CallReply, &'static str> {
        let body = plugins::call_payload(&[], package, id, value)?;
        if !self.conversation.is_live() {
            return Err("peer_scope_mismatch");
        }
        let prefix = self.begin(plugins::CALL)?;
        self.conversation
            .send(&body)
            .map_err(|_| "account_plugin_call_unknown")?;
        let reply = self
            .conversation
            .receive()
            .map_err(|_| "account_plugin_call_unknown")?;
        let result =
            plugins::CallReply::parse(&reply, prefix).map_err(|_| "account_plugin_call_unknown")?;
        self.closed = false;
        Ok(result)
    }

    pub fn call_attachment(
        &mut self,
        package: &plugins::PackageDigest,
        id: &plugins::SessionId,
        value: &str,
    ) -> Result<plugins::CallReply, &'static str> {
        if self.closed {
            return Err("peer_account_session_closed");
        }
        if !self.conversation.supports_attachment_calls() {
            if value.len() > plugins::MAX_CALL_BYTES
                || self.sequence + 4 >= self.conversation.command_limit()
                || !self.conversation.can_send_regular_call()
            {
                return Ok(plugins::CallReply::Rejected);
            }
            return self.call_plugin(package, id, value);
        }
        let sequence = self.attachment_sequence.next()?;
        let header = attachment_header(sequence);
        let request = plugins::call_payload(&header, package, id, value)?;
        self.attachment_sequence.0 = sequence;
        self.closed = true;
        let reply = self
            .conversation
            .exchange_attachment(&request)
            .map_err(|_| "account_plugin_call_unknown")?;
        let result =
            plugins::CallReply::parse(&reply, header).map_err(|_| "account_plugin_call_unknown")?;
        self.closed = false;
        Ok(result)
    }

    fn plugin_ack(&mut self, opcode: u8, body: &[u8]) -> Result<bool, &'static str> {
        let (prefix, response) = self.plugin_exchange(opcode, body)?;
        let accepted = match response.as_slice() {
            [s, op, flag] if [*s, *op] == prefix => plugins::flag(*flag)?,
            _ => return Err("account_plugin_protocol"),
        };
        self.closed = false;
        Ok(accepted)
    }

    fn plugin_exchange(
        &mut self,
        opcode: u8,
        body: &[u8],
    ) -> Result<([u8; 2], zeroize::Zeroizing<Vec<u8>>), &'static str> {
        if !self.conversation.is_live() {
            return Err("peer_scope_mismatch");
        }
        let prefix = self.begin(opcode)?;
        self.conversation.send(body)?;
        let response = self.conversation.receive()?;
        Ok((prefix, response))
    }
}
pub fn login<T>(
    conversation: &mut Conversation<'_, '_>,
    expected: &DeviceSelection,
    sign: impl FnOnce(&[u8]) -> Result<[u8; 64], &'static str>,
    operation: impl FnOnce(&mut AccountSession<'_, '_, '_>) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    conversation.send(&expected.to_bytes()?)?;
    let message = conversation.receive()?;
    check_challenge(&message, expected, &conversation.account_binding()?)?;
    conversation.check_release()?;
    let signature = sign(&message)?;
    conversation.send(&signature)?;
    if *conversation.receive()? != identity(expected)? {
        return Err("peer_account_protocol");
    }
    authenticated(conversation, identity(expected)?, operation)
}

// Only the authentication protocols may enter this state machine after checking
// the exact server identity. It never authenticates a caller or grants rights.
pub(super) fn authenticated<T>(
    conversation: &mut Conversation<'_, '_>,
    identity: Vec<u8>,
    operation: impl FnOnce(&mut AccountSession<'_, '_, '_>) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let mut session = AccountSession {
        conversation,
        identity,
        sequence: 0,
        attachment_sequence: AttachmentSequence::default(),
        closed: false,
        logged_out: false,
    };
    let result = operation(&mut session)?;
    if !session.logged_out {
        return Err("peer_account_logout_required");
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_requests_and_replies_match_across_sequence_boundaries() {
        let mut received = AttachmentSequence::default();
        for sequence in 1..=65_537 {
            received.accept(&attachment_header(sequence)).unwrap();
        }
        let header = attachment_header(65_538);
        assert_eq!(header, [0, 0, 0, 0, 0, 0, 1, 0, 2, plugins::CALL]);
        assert!(received.accept(&attachment_header(65_537)).is_err());
        assert!(received.accept(&attachment_header(65_539)).is_err());
        assert!(received.accept(&header[..9]).is_err());
        let mut invalid = header;
        invalid[9] = plugins::CLOSE;
        assert!(received.accept(&invalid).is_err());
        received.accept(&header).unwrap();
        let reply = plugins::CallReply::Read(Zeroizing::new("part".into()))
            .encode(header)
            .unwrap();
        assert!(plugins::CallReply::parse(&reply, header).is_ok());
        assert!(plugins::CallReply::parse(&reply, attachment_header(2)).is_err());
        assert!(AttachmentSequence(u64::MAX).next().is_err());
    }
}
