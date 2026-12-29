//! A single ordered stream for a signed-in account and its plugin leases.
use crate::account::{announcement, avatar, plugins, presence, profile, rotation};

const INVALID: &str = "peer_account_command_invalid";
pub const HEADER_BYTES: usize = 1 + size_of::<u64>();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandHeader([u8; HEADER_BYTES]);

impl CommandHeader {
    pub(in crate::account) fn new(sequence: u64, opcode: u8) -> Self {
        let mut bytes = [0; HEADER_BYTES];
        bytes[0] = opcode;
        bytes[1..].copy_from_slice(&sequence.to_be_bytes());
        Self(bytes)
    }

    pub fn opcode(self) -> u8 {
        self.0[0]
    }

    pub fn attachment(self) -> bool {
        self.opcode() == plugins::ATTACHMENT
    }

    pub fn bytes(&self) -> &[u8; HEADER_BYTES] {
        &self.0
    }

    pub fn status(self, status: u8) -> [u8; HEADER_BYTES + 1] {
        let mut reply = [0; HEADER_BYTES + 1];
        reply[..HEADER_BYTES].copy_from_slice(&self.0);
        reply[HEADER_BYTES] = status;
        reply
    }
}

#[derive(Default)]
pub struct CommandSequence(u64);

impl CommandSequence {
    pub(in crate::account) fn issue(
        &mut self,
        opcode: u8,
        live: bool,
    ) -> Result<CommandHeader, &'static str> {
        let next = self.0.checked_add(1).ok_or(INVALID)?;
        if !live && next > u64::from(super::MAX_COMMANDS) {
            return Err(INVALID);
        }
        if !matches!(opcode, 1 | 2)
            && !(live
                && matches!(
                    opcode,
                    profile::READ
                        | profile::WITHDRAW_AVATAR
                        | profile::WRITE_NICKNAME
                        | plugins::PROFILE
                        | avatar::WRITE
                        | plugins::OPEN
                        | plugins::CHECK
                        | plugins::CLOSE
                        | plugins::FOREGROUND
                        | announcement::READ
                        | rotation::REPLACE
                        | presence::COMMAND
                        | presence::CONNECTION
                        | plugins::CALL
                        | plugins::ATTACHMENT
                ))
        {
            return Err(INVALID);
        }
        self.0 = next;
        Ok(CommandHeader::new(next, opcode))
    }

    pub fn accept<'a>(
        &mut self,
        frame: &'a [u8],
        live: bool,
    ) -> Result<(CommandHeader, &'a [u8]), &'static str> {
        let (prefix, body) = frame.split_first_chunk::<HEADER_BYTES>().ok_or(INVALID)?;
        let opcode = prefix[0];
        let inline = matches!(opcode, plugins::CALL | plugins::ATTACHMENT);
        if inline == body.is_empty() {
            return Err(INVALID);
        }
        let header = self.issue(opcode, live)?;
        if prefix != header.bytes() {
            return Err(INVALID);
        }
        Ok((header, body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_order_across_commands_calls_and_fragments_without_wraparound() {
        let mut received = CommandSequence::default();
        let mut sent = CommandSequence::default();
        for seq in 1..=65_538 {
            let op = [plugins::CALL, plugins::ATTACHMENT, 1][seq % 3];
            let header = sent.issue(op, true).unwrap();
            let mut frame = header.bytes().to_vec();
            if op != 1 {
                frame.push(7);
            }
            assert_eq!(received.accept(&frame, true).unwrap().0, header);
        }
        assert_eq!(sent.0, 65_538);
        assert_eq!(
            CommandHeader::new(sent.0, plugins::CALL).0,
            [plugins::CALL, 0, 0, 0, 0, 0, 1, 0, 2]
        );
        assert!(CommandSequence(u64::MAX).issue(1, true).is_err());
        assert!(
            CommandSequence(u64::MAX)
                .accept(&CommandHeader::new(0, 1).0, true)
                .is_err()
        );
    }

    #[test]
    fn invalid_order_payload_scope_or_opcode_closes_the_exchange() {
        for frame in [
            CommandHeader::new(0, 1).0.to_vec(),
            CommandHeader::new(2, 1).0.to_vec(),
            CommandHeader::new(1, 0).0.to_vec(),
            CommandHeader::new(1, plugins::CALL).0.to_vec(),
            CommandHeader::new(1, plugins::ATTACHMENT).0.to_vec(),
            CommandHeader::new(1, 1).status(1).to_vec(),
            vec![1, 1],
        ] {
            assert!(CommandSequence::default().accept(&frame, true).is_err());
        }
        let mut seq = CommandSequence::default();
        let frame = CommandHeader::new(1, 1);
        seq.accept(&frame.0, true).unwrap();
        assert!(seq.accept(&frame.0, true).is_err());
        assert!(
            CommandSequence::default()
                .issue(plugins::OPEN, false)
                .is_err()
        );
        assert!(
            CommandSequence::default()
                .issue(plugins::ATTACHMENT, false)
                .is_err()
        );
        assert!(
            CommandSequence(u64::from(super::super::MAX_COMMANDS))
                .issue(1, false)
                .is_err()
        );
    }
}
