//! Confidential configuration frames over the existing verified local channel.
//! The operating system protects delivery of the independently supplied root.
use ekdys_core::encoding::parse_hex;
use ekdys_private::envelope::ConfidentialKey;
use zeroize::Zeroizing;
const DOMAINS: [&[u8]; 3] = [
    b"Ekdys server local configuration\0\x01\x00",
    b"Ekdys server local configuration\0\x01\x01",
    b"Ekdys server local configuration\0\x01\x02",
];
pub const MAX_MESSAGE_BYTES: usize = 131072;
pub(crate) const ENVELOPE_OVERHEAD: usize = 48;
/// Separate domain from disk. Tags bind request/candidate/result directions.
pub struct LocalCipher {
    key: ConfidentialKey,
    profile: [u8; 32],
}
impl LocalCipher {
    pub fn new(root: Zeroizing<[u8; 32]>, profile: &str) -> Result<Self, &'static str> {
        let key = ConfidentialKey::new(root);
        if key.matches_key(&[0; 32]) {
            return Err("server_registry_key_invalid");
        }
        let profile = parse_hex(profile)
            .filter(|v| *v != [0; 32])
            .ok_or("server_registry_profile_invalid")?;
        Ok(Self { key, profile })
    }
    pub fn seal(
        &self,
        tag: u8,
        mut plaintext: Zeroizing<Vec<u8>>,
    ) -> Result<Vec<u8>, &'static str> {
        if plaintext.is_empty() || plaintext.len() > MAX_MESSAGE_BYTES {
            return Err("server_channel_invalid");
        }
        let domain = DOMAINS
            .get(usize::from(tag))
            .ok_or("server_channel_invalid")?;
        let mut envelope = vec![0; plaintext.len() + ENVELOPE_OVERHEAD];
        self.key
            .seal_payload(domain, &self.profile, &mut plaintext, &mut envelope)
            .map_err(|_| "server_channel_invalid")?;
        Ok(envelope)
    }
    pub fn open(&self, tag: u8, envelope: &[u8]) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        if !(ENVELOPE_OVERHEAD + 1..=MAX_MESSAGE_BYTES + ENVELOPE_OVERHEAD)
            .contains(&envelope.len())
        {
            return Err("server_channel_invalid");
        }
        let domain = DOMAINS
            .get(usize::from(tag))
            .ok_or("server_channel_invalid")?;
        let mut plaintext = Zeroizing::new(vec![0; envelope.len() - 32]);
        let size = self
            .key
            .open_payload(domain, &self.profile, envelope, &mut plaintext)
            .map_err(|_| "server_channel_authentication")?
            .len();
        plaintext.truncate(size);
        Ok(plaintext)
    }
}
