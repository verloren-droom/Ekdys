//! Shared bounded envelope primitive. Callers keep independent keys, domains and state.
use ring::{
    aead::{self, Aad, LessSafeKey, Nonce, UnboundKey},
    hkdf,
    rand::{SecureRandom, SystemRandom},
};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

#[derive(Debug)]
pub struct EnvelopeError;

pub const SALT_BYTES: usize = 32;
pub(crate) const TAG_BYTES: usize = 16;
pub const OVERHEAD_BYTES: usize = SALT_BYTES + TAG_BYTES;

pub struct ConfidentialKey {
    bytes: Zeroizing<[u8; 32]>,
}

impl ConfidentialKey {
    pub fn new(bytes: Zeroizing<[u8; 32]>) -> Self {
        Self { bytes }
    }
    pub fn matches_key(&self, candidate: &[u8; 32]) -> bool {
        bool::from(self.bytes.as_ref().ct_eq(candidate))
    }
    pub fn seal_payload(
        &self,
        domain: &[u8],
        binding: &[u8; 32],
        plaintext: &mut [u8],
        envelope: &mut [u8],
    ) -> Result<(), EnvelopeError> {
        if envelope.len() != SALT_BYTES + plaintext.len() + TAG_BYTES {
            return Err(EnvelopeError);
        }
        let (salt, tag) = self.seal_block(domain, binding, plaintext)?;
        // Assembly starts only after encryption; this buffer never owns
        // plaintext. Each caller fixes its purpose's padded envelope length.
        envelope[..SALT_BYTES].copy_from_slice(&salt);
        envelope[SALT_BYTES..SALT_BYTES + plaintext.len()].copy_from_slice(plaintext);
        envelope[SALT_BYTES + plaintext.len()..].copy_from_slice(tag.as_ref());
        Ok(())
    }

    fn seal_block(
        &self,
        domain: &[u8],
        binding: &[u8; 32],
        plaintext: &mut [u8],
    ) -> Result<([u8; SALT_BYTES], aead::Tag), EnvelopeError> {
        let mut salt = [0; SALT_BYTES];
        SystemRandom::new()
            .fill(&mut salt)
            .map_err(|_| EnvelopeError)?;
        let key = self.protection(domain, &salt, binding)?;
        let tag = key
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key([0; 12]),
                Aad::from(associated_data(domain, &salt, binding)),
                plaintext,
            )
            .map_err(|_| EnvelopeError)?;
        Ok((salt, tag))
    }

    /// The private staging buffer owns plaintext until encryption completes.
    pub fn seal_record(
        &self,
        domain: &[u8],
        binding: &[u8; 32],
        record: &mut [u8],
    ) -> Result<(), EnvelopeError> {
        let size = record
            .len()
            .checked_sub(OVERHEAD_BYTES)
            .ok_or(EnvelopeError)?;
        let (prefix, body) = record.split_at_mut(SALT_BYTES);
        let (data, suffix) = body.split_at_mut(size);
        let (salt, tag) = self.seal_block(domain, binding, data)?;
        prefix.copy_from_slice(&salt);
        suffix.copy_from_slice(tag.as_ref());
        Ok(())
    }

    /// Authenticate a caller-owned record and expose only its plaintext body.
    pub fn open_record<'a>(
        &self,
        domain: &[u8],
        binding: &[u8; 32],
        record: &'a mut [u8],
    ) -> Result<&'a [u8], EnvelopeError> {
        let (salt, data) = record
            .split_first_chunk_mut::<SALT_BYTES>()
            .ok_or(EnvelopeError)?;
        let length = self.open_block(domain, binding, salt, data)?;
        Ok(&data[..length])
    }

    fn open_block(
        &self,
        domain: &[u8],
        binding: &[u8; 32],
        salt: &[u8; SALT_BYTES],
        data: &mut [u8],
    ) -> Result<usize, EnvelopeError> {
        let result = self.protection(domain, salt, binding).and_then(|key| {
            key.open_in_place(
                Nonce::assume_unique_for_key([0; 12]),
                Aad::from(associated_data(domain, salt, binding)),
                data,
            )
            .map(|authenticated| authenticated.len())
            .map_err(|_| EnvelopeError)
        });
        if result.is_err() {
            data.zeroize();
        }
        result
    }

    pub fn open_payload<'a>(
        &self,
        domain: &[u8],
        binding: &[u8; 32],
        envelope: &[u8],
        plaintext: &'a mut [u8],
    ) -> Result<&'a [u8], EnvelopeError> {
        let Some((salt, ciphertext)) = envelope.split_first_chunk::<SALT_BYTES>() else {
            plaintext.zeroize();
            return Err(EnvelopeError);
        };
        if ciphertext.len() < TAG_BYTES || ciphertext.len() != plaintext.len() {
            plaintext.zeroize();
            return Err(EnvelopeError);
        }
        plaintext.copy_from_slice(ciphertext);
        let length = self.open_block(domain, binding, salt, plaintext)?;
        Ok(&plaintext[..length])
    }

    fn protection(
        &self,
        domain: &[u8],
        salt: &[u8; SALT_BYTES],
        binding: &[u8; 32],
    ) -> Result<LessSafeKey, EnvelopeError> {
        struct KeyBytes;
        impl hkdf::KeyType for KeyBytes {
            fn len(&self) -> usize {
                32
            }
        }
        let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, salt);
        let pseudorandom = salt.extract(self.bytes.as_ref());
        let mut derived = Zeroizing::new([0; 32]);
        pseudorandom
            .expand(&[domain, binding], KeyBytes)
            .and_then(|output| output.fill(derived.as_mut()))
            .map_err(|_| EnvelopeError)?;
        let key = UnboundKey::new(&aead::CHACHA20_POLY1305, derived.as_ref())
            .map_err(|_| EnvelopeError)?;
        Ok(LessSafeKey::new(key))
    }
}

fn associated_data(domain: &[u8], salt: &[u8; SALT_BYTES], binding: &[u8; 32]) -> Vec<u8> {
    let mut aad = Vec::with_capacity(domain.len() + SALT_BYTES + binding.len());
    aad.extend_from_slice(domain);
    aad.extend_from_slice(binding);
    aad.extend_from_slice(salt);
    aad
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_place_records_interoperate_with_separate_buffers() {
        let key = ConfidentialKey::new(Zeroizing::new([5; 32]));
        let binding = [3; 32];
        let original = b"binary transfer fixture";
        let mut record = vec![0; OVERHEAD_BYTES + original.len()];
        let body = SALT_BYTES..SALT_BYTES + original.len();
        record[body.clone()].copy_from_slice(original);
        key.seal_record(b"fixture", &binding, &mut record).unwrap();
        let mut scratch = vec![0; original.len() + TAG_BYTES];
        assert_eq!(
            key.open_payload(b"fixture", &binding, &record, &mut scratch)
                .unwrap(),
            original
        );

        key.seal_payload(b"fixture", &binding, &mut original.to_vec(), &mut record)
            .unwrap();
        key.open_record(b"fixture", &binding, &mut record).unwrap();
        assert_eq!(&record[body], original);
    }

    #[test]
    fn failed_open_wipes_scratch_and_allows_authenticated_reuse() {
        let key = ConfidentialKey::new(Zeroizing::new([3; 32]));
        let binding = [4; 32];
        let original = b"synthetic fixture";
        let mut payload = *original;
        let mut envelope = vec![0; SALT_BYTES + payload.len() + TAG_BYTES];
        key.seal_payload(b"test", &binding, &mut payload, &mut envelope)
            .unwrap();
        let mut corrupt = envelope.clone();
        *corrupt.last_mut().unwrap() ^= 1;
        let mut scratch = vec![0; payload.len() + TAG_BYTES];
        for invalid in [
            &corrupt[..],
            &envelope[..2],
            &envelope[..envelope.len() - 1],
        ] {
            assert_eq!(
                key.open_payload(b"test", &binding, &envelope, &mut scratch)
                    .unwrap(),
                original
            );
            assert!(
                key.open_payload(b"test", &binding, invalid, &mut scratch)
                    .is_err()
            );
            assert!(scratch.iter().all(|&byte| byte == 0));
        }
        assert_eq!(
            key.open_payload(b"test", &binding, &envelope, &mut scratch)
                .unwrap(),
            original
        );
    }
}
