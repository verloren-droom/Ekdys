//! One fixed password construction for both account roles; no file parameters.
use crate::encoding::encode_hex;
use ring::{
    pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use std::num::NonZeroU32;
use zeroize::Zeroizing;
const ITERATIONS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();

pub(super) fn generate() -> Result<(Zeroizing<String>, Zeroizing<[u8; 64]>), &'static str> {
    let mut random = Zeroizing::new([0; 32]);
    SystemRandom::new()
        .fill(random.as_mut())
        .map_err(|_| "account_random_failed")?;
    let password = Zeroizing::new(encode_hex(random.as_ref()));
    let material = derive(&password)?;
    Ok((password, material))
}

pub(super) fn derive(password: &str) -> Result<Zeroizing<[u8; 64]>, &'static str> {
    let mut material = Zeroizing::new([0; 64]);
    SystemRandom::new()
        .fill(&mut material[..32])
        .map_err(|_| "account_random_failed")?;
    let (salt, verifier) = material.split_at_mut(32);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        ITERATIONS,
        salt,
        password.as_bytes(),
        verifier,
    );
    Ok(material)
}

pub(super) fn verify(salt: &[u8], verifier: &[u8], password: &str) -> bool {
    // Generated passwords have exactly this encoding. Invalid encodings cannot
    // succeed; valid unknown/disabled identities still pay the full fixed KDF.
    password.len() == 64
        && password
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && pbkdf2::verify(
            pbkdf2::PBKDF2_HMAC_SHA256,
            ITERATIONS,
            salt,
            password.as_bytes(),
            verifier,
        )
        .is_ok()
}
