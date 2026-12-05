//! Finite recovery-key envelope proof, separate from product key provisioning.
use crate::{Result, STORAGE_PLUGIN, authorization_journey, end_of_input, output};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use serde_json::json;
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};
use zeroize::Zeroizing;

const DOMAIN: &[u8] = b"Ekdys storage recovery key\0";
const HEADER: &[u8; 8] = b"EKDYSRK1";
const ENVELOPE_BYTES: usize = 68;

fn read_root(input: &mut impl Read) -> Result<Zeroizing<[u8; 32]>> {
    let mut root = Zeroizing::new([0; 32]);
    input
        .read_exact(&mut *root)
        .map_err(|_| "storage_recovery_root_input")?;
    Ok(root)
}

fn read_context(input: &mut impl Read) -> Result<([u8; 16], [u8; 8])> {
    let mut store_id = [0; 16];
    input
        .read_exact(&mut store_id)
        .map_err(|_| "storage_recovery_context_input")?;
    let mut epoch = [0; 8];
    input
        .read_exact(&mut epoch)
        .map_err(|_| "storage_recovery_epoch_input")?;
    end_of_input(input)?;
    if u64::from_be_bytes(epoch) == 0 {
        return Err("storage_recovery_epoch_invalid");
    }
    Ok((store_id, epoch))
}

fn aad(store_id: &[u8; 16], epoch: &[u8; 8]) -> Vec<u8> {
    let mut value = Vec::with_capacity(DOMAIN.len() + HEADER.len() + STORAGE_PLUGIN.len() + 24);
    // Both prefixes are fixed and the remaining fields have fixed lengths.
    value.extend_from_slice(DOMAIN);
    value.extend_from_slice(HEADER);
    value.extend_from_slice(STORAGE_PLUGIN.as_bytes());
    value.extend_from_slice(store_id);
    value.extend_from_slice(epoch);
    value
}

fn protection(root: Zeroizing<[u8; 32]>) -> Result<LessSafeKey> {
    // Zeroizing covers our raw buffers, not ring's expanded key or OS copies.
    let key =
        UnboundKey::new(&AES_256_GCM, &*root).map_err(|_| "storage_recovery_integrity_failed")?;
    Ok(LessSafeKey::new(key))
}

fn private_regular(file: &File) -> Result<()> {
    let metadata = file
        .metadata()
        .map_err(|_| "storage_recovery_file_failed")?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o077 != 0 {
        return Err("storage_recovery_file_failed");
    }
    Ok(())
}

pub(super) fn seal(path: &Path, input: &mut impl Read) -> Result<()> {
    let root = read_root(input)?;
    let mut key = Zeroizing::new([0; 32]);
    input
        .read_exact(&mut *key)
        .map_err(|_| "storage_recovery_key_input")?;
    let (store_id, epoch) = read_context(input)?;
    let mut nonce = [0; 12];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| "storage_recovery_random_failed")?;
    // The trusted controller must use each root for one seal across processes,
    // including failed calls; this one-shot command has no retry or rotation.
    let tag = protection(root)?
        .seal_in_place_separate_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad(&store_id, &epoch)),
            &mut *key,
        )
        .map_err(|_| "storage_recovery_integrity_failed")?;
    let mut envelope = [0; ENVELOPE_BYTES];
    envelope[..8].copy_from_slice(HEADER);
    envelope[8..20].copy_from_slice(&nonce);
    envelope[20..52].copy_from_slice(&*key);
    envelope[52..].copy_from_slice(tag.as_ref());
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "storage_recovery_file_failed")?;
    private_regular(&file)?;
    // Partial failures remain visible and are removed only by the controller.
    file.write_all(&envelope)
        .and_then(|()| file.sync_all())
        .map_err(|_| "storage_recovery_file_failed")?;
    output(json!({"stage": "recovery_sealed"}))
}

pub(super) fn recover(database: &Path, envelope: &Path, input: &mut impl Read) -> Result<()> {
    let root = read_root(input)?;
    let (store_id, epoch) = read_context(input)?;
    let key = {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
            .open(envelope)
            .map_err(|_| "storage_recovery_file_failed")?;
        private_regular(&file)?;
        let mut encoded = Zeroizing::new(Vec::with_capacity(ENVELOPE_BYTES + 1));
        file.take((ENVELOPE_BYTES + 1) as u64)
            .read_to_end(&mut encoded)
            .map_err(|_| "storage_recovery_file_failed")?;
        if encoded.len() != ENVELOPE_BYTES || encoded[..8] != *HEADER {
            return Err("storage_recovery_format_invalid");
        }
        let mut nonce = [0; 12];
        nonce.copy_from_slice(&encoded[8..20]);
        let protection = protection(root)?;
        let plaintext = protection
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad(&store_id, &epoch)),
                &mut encoded[20..],
            )
            .map_err(|_| "storage_recovery_integrity_failed")?;
        if plaintext.len() != 32 {
            return Err("storage_recovery_integrity_failed");
        }
        let mut key = Zeroizing::new([0; 32]);
        key.copy_from_slice(plaintext);
        key
    };
    // No database open, Host or authorization fallback exists before AEAD success.
    authorization_journey::run(database, &key, &store_id)
}
