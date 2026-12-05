//! One fixed-purpose encrypted DEK handoff, selected by independent expectations.
//! No plaintext DEK can be imported, exported, cloned or formatted by this API.

use crate::{Context, Result};
use ring::{
    aead::{self, Aad, LessSafeKey, Nonce, UnboundKey},
    digest::{self, SHA256},
    hkdf,
    rand::{SecureRandom, SystemRandom},
};
use zeroize::Zeroizing;

const HEADER: &[u8; 8] = b"EKDYSKEY";
const DOMAIN: &[u8] = b"Ekdys sealed SQLCipher data key\0\x01";
const CONTEXT_DOMAIN: &[u8] = b"Ekdys SQLCipher data key context\0\x01";
const SALT_BYTES: usize = 32;
const KEY_BYTES: usize = 32;
const TAG_BYTES: usize = 16;
const SALT_START: usize = HEADER.len();
const KEY_START: usize = SALT_START + SALT_BYTES;
const TAG_START: usize = KEY_START + KEY_BYTES;
const AAD_BYTES: usize = DOMAIN.len() + HEADER.len() + SALT_BYTES + 32 + 8;

/// Exact handoff length; it contains no plaintext Context or DEK.
pub const SEALED_KEY_BYTES: usize = TAG_START + TAG_BYTES;

/// A consumed SQLCipher key handle bound to its independently selected Context.
/// Only random generation followed by authenticated unsealing can produce it.
pub struct DataKey {
    bytes: Zeroizing<[u8; KEY_BYTES]>,
    context_binding: [u8; 32],
}

impl DataKey {
    pub(crate) fn into_bytes(self, context: &Context) -> Result<Zeroizing<[u8; KEY_BYTES]>> {
        if self.context_binding != context_binding(context)? {
            return Err("storage_key_context_failed");
        }
        Ok(self.bytes)
    }
}

/// Immutable ciphertext. Its hash selects this handoff, not database freshness.
pub struct SealedKey {
    bytes: [u8; SEALED_KEY_BYTES],
}

impl SealedKey {
    /// Generate a fresh DEK and seal it under an independent high-entropy root.
    /// The caller must retain this ciphertext and its independent expectation
    /// before creating a database. Generation does not publish either of them.
    pub fn generate(
        wrapping_root: Zeroizing<[u8; KEY_BYTES]>,
        context: &Context,
        epoch: u64,
    ) -> Result<Self> {
        validate_epoch(epoch)?;
        let binding = context_binding(context)?;
        let random = SystemRandom::new();
        let mut salt = [0; SALT_BYTES];
        let mut plaintext = Zeroizing::new([0; KEY_BYTES]);
        random
            .fill(&mut salt)
            .and_then(|()| random.fill(plaintext.as_mut()))
            .map_err(|_| "storage_key_random_failed")?;
        seal(&wrapping_root, &binding, epoch, &salt, plaintext)
    }

    /// Authenticate independently expected material before yielding a typed key.
    /// Epoch is an external material reference, not a database revision or a
    /// claim that the external root, epoch and hash cannot all be rolled back.
    pub fn open(
        ciphertext: &[u8],
        expected_hash: &[u8; 32],
        wrapping_root: Zeroizing<[u8; KEY_BYTES]>,
        context: &Context,
        epoch: u64,
    ) -> Result<DataKey> {
        validate_epoch(epoch)?;
        if ciphertext.len() != SEALED_KEY_BYTES || !ciphertext.starts_with(HEADER) {
            return Err("storage_key_format");
        }
        if ciphertext_hash(ciphertext) != *expected_hash {
            return Err("storage_key_mismatch");
        }
        let binding = context_binding(context)?;
        let mut salt = [0; SALT_BYTES];
        salt.copy_from_slice(&ciphertext[SALT_START..KEY_START]);
        let key = protection(&wrapping_root, &salt, &binding, epoch)?;
        // Authentication may modify the buffer on failure. Own all such bytes
        // under zeroizing storage before calling the AEAD implementation.
        let mut opened = Zeroizing::new([0; KEY_BYTES + TAG_BYTES]);
        opened.copy_from_slice(&ciphertext[KEY_START..]);
        let authenticated = key
            .open_in_place(
                Nonce::assume_unique_for_key([0; 12]),
                Aad::from(associated_data(&salt, &binding, epoch)),
                &mut *opened,
            )
            .map_err(|_| "storage_key_integrity")?;
        if authenticated.len() != KEY_BYTES {
            return Err("storage_key_integrity");
        }
        let mut bytes = Zeroizing::new([0; KEY_BYTES]);
        bytes.copy_from_slice(authenticated);
        Ok(DataKey {
            bytes,
            context_binding: binding,
        })
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn hash(&self) -> [u8; 32] {
        ciphertext_hash(&self.bytes)
    }
}

fn validate_epoch(epoch: u64) -> Result<()> {
    if epoch == 0 {
        return Err("storage_key_epoch_invalid");
    }
    Ok(())
}

fn context_binding(context: &Context) -> Result<[u8; 32]> {
    let plugin_bytes = context.plugin().as_bytes();
    let namespace_bytes = context.namespace().as_bytes();
    let plugin_length =
        u16::try_from(plugin_bytes.len()).map_err(|_| "storage_key_context_failed")?;
    let namespace_length =
        u16::try_from(namespace_bytes.len()).map_err(|_| "storage_key_context_failed")?;
    let mut hash = digest::Context::new(&SHA256);
    hash.update(CONTEXT_DOMAIN);
    hash.update(context.store_id());
    hash.update(&plugin_length.to_be_bytes());
    hash.update(plugin_bytes);
    hash.update(&namespace_length.to_be_bytes());
    hash.update(namespace_bytes);
    hash.update(&context.limits().max_records().to_be_bytes());
    hash.update(&context.limits().max_bytes().to_be_bytes());
    let mut binding = [0; 32];
    binding.copy_from_slice(hash.finish().as_ref());
    Ok(binding)
}

fn ciphertext_hash(ciphertext: &[u8]) -> [u8; 32] {
    let mut hash = [0; 32];
    hash.copy_from_slice(digest::digest(&SHA256, ciphertext).as_ref());
    hash
}

fn protection(
    wrapping_root: &[u8; KEY_BYTES],
    salt: &[u8; SALT_BYTES],
    binding: &[u8; 32],
    epoch: u64,
) -> Result<LessSafeKey> {
    struct KeyBytes;
    impl hkdf::KeyType for KeyBytes {
        fn len(&self) -> usize {
            KEY_BYTES
        }
    }
    let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, salt);
    let pseudorandom = salt.extract(wrapping_root);
    let mut derived = Zeroizing::new([0; KEY_BYTES]);
    pseudorandom
        .expand(&[DOMAIN, binding, &epoch.to_be_bytes()], KeyBytes)
        .and_then(|output| output.fill(derived.as_mut()))
        .map_err(|_| "storage_key_integrity")?;
    let key = UnboundKey::new(&aead::CHACHA20_POLY1305, derived.as_ref())
        .map_err(|_| "storage_key_integrity")?;
    Ok(LessSafeKey::new(key))
}

fn associated_data(salt: &[u8; SALT_BYTES], binding: &[u8; 32], epoch: u64) -> [u8; AAD_BYTES] {
    let mut aad = [0; AAD_BYTES];
    let mut offset = 0;
    for part in [DOMAIN, HEADER, salt, binding, &epoch.to_be_bytes()] {
        aad[offset..offset + part.len()].copy_from_slice(part);
        offset += part.len();
    }
    aad
}

fn seal(
    wrapping_root: &[u8; KEY_BYTES],
    binding: &[u8; 32],
    epoch: u64,
    salt: &[u8; SALT_BYTES],
    mut plaintext: Zeroizing<[u8; KEY_BYTES]>,
) -> Result<SealedKey> {
    let key = protection(wrapping_root, salt, binding, epoch)?;
    let tag = key
        .seal_in_place_separate_tag(
            Nonce::assume_unique_for_key([0; 12]),
            Aad::from(associated_data(salt, binding, epoch)),
            &mut *plaintext,
        )
        .map_err(|_| "storage_key_integrity")?;
    // Assemble only after sealing. The public fixed buffer never owns DEK bytes.
    let mut bytes = [0; SEALED_KEY_BYTES];
    bytes[..SALT_START].copy_from_slice(HEADER);
    bytes[SALT_START..KEY_START].copy_from_slice(salt);
    bytes[KEY_START..TAG_START].copy_from_slice(plaintext.as_ref());
    bytes[TAG_START..].copy_from_slice(tag.as_ref());
    Ok(SealedKey { bytes })
}

#[cfg(test)]
mod tests;
