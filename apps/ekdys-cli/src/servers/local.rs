//! Confidential configuration frames over the existing verified local channel.
//! The independently delivered root is bootstrapped by the OS-private socketpair.
use super::RegistryKey;
use ekdys_core::encoding::parse_hex;
use zeroize::Zeroizing;
const DOMAIN: &[u8] = b"Ekdys server local configuration\0\x01";
pub const MAX_MESSAGE_BYTES: usize = 131072;
/// Separate domain from disk. Tags bind request/candidate/result directions.
pub struct LocalCipher {
    key: RegistryKey,
    profile: [u8; 32],
}
impl LocalCipher {
    pub fn new(key: RegistryKey, profile: &str) -> Result<Self, &'static str> {
        let profile = parse_hex(profile)
            .filter(|v| *v != [0; 32])
            .ok_or("server_registry_profile_invalid")?;
        Ok(Self { key, profile })
    }
    fn domain(tag: u8) -> Result<Vec<u8>, &'static str> {
        if tag > 2 {
            return Err("server_channel_invalid");
        }
        let mut domain = DOMAIN.to_vec();
        domain.push(tag);
        Ok(domain)
    }
    pub fn seal(
        &self,
        tag: u8,
        mut plaintext: Zeroizing<Vec<u8>>,
    ) -> Result<Vec<u8>, &'static str> {
        if plaintext.is_empty() || plaintext.len() > MAX_MESSAGE_BYTES {
            return Err("server_channel_invalid");
        }
        let mut envelope = vec![0; plaintext.len() + 48];
        self.key
            .0
            .seal_payload(
                &Self::domain(tag)?,
                &self.profile,
                &mut plaintext,
                &mut envelope,
            )
            .map_err(|_| "server_channel_invalid")?;
        Ok(envelope)
    }
    pub fn open(&self, tag: u8, envelope: &[u8]) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        if envelope.len() <= 48 || envelope.len() > MAX_MESSAGE_BYTES + 48 {
            return Err("server_channel_invalid");
        }
        let mut plaintext = Zeroizing::new(vec![0; envelope.len() - 32]);
        let size = self
            .key
            .0
            .open_payload(&Self::domain(tag)?, &self.profile, envelope, &mut plaintext)
            .map_err(|_| "server_channel_authentication")?
            .len();
        plaintext.truncate(size);
        Ok(plaintext)
    }
}
