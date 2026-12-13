//! Frontend framing for a trusted adapter's already-admitted local channel.

use super::{server_frames::input_error, validate_binding};
use crate::server_channel::{ENVELOPE_OVERHEAD, LocalCipher, MAX_MESSAGE_BYTES};
use ring::rand::{SecureRandom, SystemRandom};
use std::io::{Read, Write};
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum ReplyKind {
    Challenge = 1,
    Result = 2,
}

impl ReplyKind {
    fn decode(tag: u8) -> Result<Self, &'static str> {
        match tag {
            1 => Ok(Self::Challenge),
            2 => Ok(Self::Result),
            _ => Err("server_channel_invalid"),
        }
    }
}

/// Owns the ephemeral frame key. The adapter retains its operating-system
/// handles and supplies I/O already bounded by the operation's absolute deadline.
pub struct FrontendFrames(LocalCipher);

impl FrontendFrames {
    pub fn begin(binding: &str, output: &mut impl Write) -> Result<Self, &'static str> {
        validate_binding(binding)?;
        let mut root = Zeroizing::new([0; 32]);
        SystemRandom::new()
            .fill(root.as_mut())
            .map_err(|_| "server_channel_failed")?;
        let cipher = LocalCipher::new(root.clone(), binding)?;
        output
            .write_all(root.as_ref())
            .and_then(|()| output.flush())
            .map_err(input_error)?;
        Ok(Self(cipher))
    }

    pub fn send(
        &self,
        output: &mut impl Write,
        plaintext: Zeroizing<Vec<u8>>,
    ) -> Result<(), &'static str> {
        let envelope = self.0.seal(0, plaintext)?;
        let length = (envelope.len() as u32).to_be_bytes();
        output
            .write_all(&length)
            .and_then(|()| output.write_all(&envelope))
            .and_then(|()| output.flush())
            .map_err(input_error)
    }

    pub fn receive(
        &self,
        input: &mut impl Read,
        expected: Option<ReplyKind>,
        max_plaintext: usize,
    ) -> Result<(ReplyKind, Zeroizing<Vec<u8>>), &'static str> {
        let mut header = [0; 5];
        input.read_exact(&mut header).map_err(input_error)?;
        let kind = ReplyKind::decode(header[0])?;
        let length =
            u32::from_be_bytes(header[1..].try_into().expect("fixed frame header")) as usize;
        let limit = max_plaintext.min(MAX_MESSAGE_BYTES) + ENVELOPE_OVERHEAD;
        if expected.is_some_and(|expected| expected != kind)
            || !(ENVELOPE_OVERHEAD + 1..=limit).contains(&length)
        {
            return Err("server_channel_invalid");
        }
        let mut envelope = vec![0; length];
        input.read_exact(&mut envelope).map_err(input_error)?;
        self.0.open(kind as u8, &envelope).map(|body| (kind, body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account_channel::server_frames;

    #[test]
    fn frontend_and_cli_share_framing_and_enforce_reply_bounds() {
        let mut request_wire = Vec::new();
        let binding = "ab".repeat(32);
        let frontend = FrontendFrames::begin(&binding, &mut request_wire).unwrap();
        frontend
            .send(&mut request_wire, Zeroizing::new(b"request".to_vec()))
            .unwrap();

        let mut request = request_wire.as_slice();
        let cipher =
            LocalCipher::new(server_frames::read_root(&mut request).unwrap(), &binding).unwrap();
        assert_eq!(
            &*server_frames::request(&mut request, &cipher).unwrap(),
            b"request"
        );
        assert!(request.is_empty());

        let mut wire = Vec::new();
        server_frames::deliver_bytes(&mut wire, &cipher, 1, Zeroizing::new(b"reply".to_vec()))
            .unwrap();
        let mut header = &wire[..5];
        assert_eq!(
            frontend.receive(&mut header, None, 4),
            Err("server_channel_invalid")
        );
        assert_eq!(
            frontend.receive(&mut &wire[..5], Some(ReplyKind::Result), 5),
            Err("server_channel_invalid")
        );
        let mut response = wire.as_slice();
        let (kind, reply) = frontend.receive(&mut response, None, 5).unwrap();
        assert_eq!(kind, ReplyKind::Challenge);
        assert_eq!(&*reply, b"reply");
        assert!(response.is_empty());

        *wire.last_mut().unwrap() ^= 1;
        assert_eq!(
            frontend.receive(&mut wire.as_slice(), None, 5),
            Err("server_channel_authentication")
        );
    }
}
