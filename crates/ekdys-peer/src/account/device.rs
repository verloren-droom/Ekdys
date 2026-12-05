//! The single wire layout for local device enrollment and login challenges.
use super::DeviceSelection;
const DOMAIN: &[u8] = b"Ekdys ordinary account device\0\x01";
pub(super) const BYTES: usize = DOMAIN.len() + 121;
pub struct DeviceChallenge(Vec<u8>);
impl DeviceChallenge {
    pub fn new(
        selection: &DeviceSelection,
        purpose: u8,
        nonce: [u8; 32],
    ) -> Result<Self, &'static str> {
        selection.validate()?;
        if !matches!(purpose, 1 | 2) {
            return Err("peer_account_protocol");
        }
        let mut bytes = Vec::with_capacity(BYTES);
        bytes.extend_from_slice(DOMAIN);
        bytes.push(purpose);
        bytes.extend_from_slice(&selection.deployment);
        bytes.extend_from_slice(&selection.user);
        bytes.extend_from_slice(&selection.generation.to_be_bytes());
        bytes.extend_from_slice(&selection.key);
        bytes.extend_from_slice(&nonce);
        Ok(Self(bytes))
    }
    pub fn message(&self) -> &[u8] {
        &self.0
    }
    pub(super) fn login_matches(bytes: &[u8], selection: &DeviceSelection) -> bool {
        Self::matches(bytes, selection, 2)
    }
    pub(super) fn matches(bytes: &[u8], selection: &DeviceSelection, purpose: u8) -> bool {
        if bytes.len() != BYTES || !bytes.starts_with(DOMAIN) {
            return false;
        }
        let mut nonce = [0; 32];
        nonce.copy_from_slice(&bytes[BYTES - 32..]);
        Self::new(selection, purpose, nonce).is_ok_and(|challenge| challenge.message() == bytes)
    }
}
