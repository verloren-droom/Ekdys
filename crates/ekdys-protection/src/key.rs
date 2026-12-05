use crate::{MAX_ENCODED_BYTES, ProtectedRecord, ProtectionError};
use ring::{
    aead::{self, Aad, LessSafeKey, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use zeroize::Zeroizing;

const MAX_SEALS: u64 = 1_048_576;
const NONCE_BYTES: usize = 12;

/// Own one process-local key and its never-reset sealing sequence.
/// No raw key, import, clone, or reconstruction operation leaves this module.
pub(crate) struct MemoryKey {
    key: LessSafeKey,
    next_nonce: u64,
}

impl MemoryKey {
    pub(crate) fn new() -> Result<Self, ProtectionError> {
        let mut bytes = Zeroizing::new([0_u8; 32]);
        SystemRandom::new()
            .fill(bytes.as_mut())
            .map_err(|_| ProtectionError::KeyUnavailable)?;
        let key = UnboundKey::new(&aead::CHACHA20_POLY1305, bytes.as_ref())
            .map_err(|_| ProtectionError::KeyUnavailable)?;
        Ok(Self {
            key: LessSafeKey::new(key),
            next_nonce: 0,
        })
    }

    fn consume_nonce(&mut self) -> Result<[u8; NONCE_BYTES], ProtectionError> {
        if self.next_nonce >= MAX_SEALS {
            return Err(ProtectionError::NonceExhausted);
        }
        let counter = self.next_nonce;
        self.next_nonce += 1;
        let mut nonce = [0; NONCE_BYTES];
        nonce[4..].copy_from_slice(&counter.to_be_bytes());
        Ok(nonce)
    }

    pub(crate) fn seal(
        &mut self,
        aad: &[u8],
        mut plaintext: Zeroizing<Vec<u8>>,
    ) -> Result<ProtectedRecord, ProtectionError> {
        // Reserve before any failure: no attempt can reuse a previous nonce.
        let nonce = self.consume_nonce()?;
        if plaintext.len() > MAX_ENCODED_BYTES {
            return Err(ProtectionError::InvalidInput);
        }
        let tag = self
            .key
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad),
                &mut plaintext,
            )
            .map_err(|_| ProtectionError::Encryption)?;
        // Any growth now moves ciphertext, never an extra plaintext copy.
        plaintext.reserve_exact(tag.as_ref().len());
        plaintext.extend_from_slice(tag.as_ref());
        // Do not retain a worst-case compression buffer as the current record.
        // Shrinking now moves only ciphertext; codec already wiped unused bytes.
        plaintext.shrink_to_fit();
        Ok(ProtectedRecord {
            nonce,
            ciphertext: std::mem::take(&mut *plaintext),
        })
    }

    pub(crate) fn open(
        &self,
        aad: &[u8],
        record: &ProtectedRecord,
    ) -> Result<Zeroizing<Vec<u8>>, ProtectionError> {
        let tag_bytes = aead::CHACHA20_POLY1305.tag_len();
        if record.ciphertext.len() < tag_bytes
            || record.ciphertext.len() > MAX_ENCODED_BYTES + tag_bytes
        {
            return Err(ProtectionError::Integrity);
        }
        // Authentication may change the buffer before returning an error.
        // Keep every temporary byte under zeroizing ownership on both paths.
        let mut plaintext = Zeroizing::new(record.ciphertext.clone());
        let length = self
            .key
            .open_in_place(
                Nonce::assume_unique_for_key(record.nonce),
                Aad::from(aad),
                &mut plaintext,
            )
            .map_err(|_| ProtectionError::Integrity)?
            .len();
        plaintext.truncate(length);
        Ok(plaintext)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_seal_consumes_its_nonce_before_the_next_legal_record() {
        let mut key = MemoryKey::new().unwrap();
        let before = key
            .seal(
                b"synthetic scope",
                Zeroizing::new(b"before failure".to_vec()),
            )
            .unwrap();
        assert_eq!(before.nonce, [0; NONCE_BYTES]);
        assert!(matches!(
            key.seal(
                b"synthetic scope",
                Zeroizing::new(vec![0; MAX_ENCODED_BYTES + 1])
            ),
            Err(ProtectionError::InvalidInput)
        ));
        let after = key
            .seal(
                b"synthetic scope",
                Zeroizing::new(b"after failure".to_vec()),
            )
            .unwrap();
        let mut expected = [0; NONCE_BYTES];
        expected[4..].copy_from_slice(&2_u64.to_be_bytes());
        assert_eq!(after.nonce, expected);
        assert_eq!(
            key.open(b"synthetic scope", &before).unwrap().as_slice(),
            b"before failure"
        );
        assert_eq!(
            key.open(b"synthetic scope", &after).unwrap().as_slice(),
            b"after failure"
        );
    }

    #[test]
    fn exhausted_key_preserves_existing_reads_and_only_a_new_owner_can_seal_again() {
        let mut key = MemoryKey::new().unwrap();
        let first = key
            .seal(b"synthetic scope", Zeroizing::new(b"first record".to_vec()))
            .unwrap();
        key.next_nonce = MAX_SEALS - 1;
        let last = key
            .seal(b"synthetic scope", Zeroizing::new(b"last record".to_vec()))
            .unwrap();
        let mut expected = [0; NONCE_BYTES];
        expected[4..].copy_from_slice(&(MAX_SEALS - 1).to_be_bytes());
        assert_eq!(last.nonce, expected);
        for _ in 0..2 {
            assert!(matches!(
                key.seal(
                    b"synthetic scope",
                    Zeroizing::new(b"must not be sealed".to_vec())
                ),
                Err(ProtectionError::NonceExhausted)
            ));
        }
        assert_eq!(key.next_nonce, MAX_SEALS);
        for (record, expected) in [
            (&first, b"first record".as_slice()),
            (&last, b"last record".as_slice()),
        ] {
            assert_eq!(
                key.open(b"synthetic scope", record).unwrap().as_slice(),
                expected
            );
        }
        let mut replacement = MemoryKey::new().unwrap();
        let fresh = replacement
            .seal(
                b"synthetic scope",
                Zeroizing::new(b"new owner record".to_vec()),
            )
            .unwrap();
        assert_eq!(fresh.nonce, first.nonce);
        assert!(matches!(
            replacement.open(b"synthetic scope", &first),
            Err(ProtectionError::Integrity)
        ));
        assert!(matches!(
            key.open(b"synthetic scope", &fresh),
            Err(ProtectionError::Integrity)
        ));
        assert_eq!(
            replacement
                .open(b"synthetic scope", &fresh)
                .unwrap()
                .as_slice(),
            b"new owner record"
        );
    }
}
