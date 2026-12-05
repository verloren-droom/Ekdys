//! Canonical bounded segment encoding and authenticated encrypted envelopes.
//! File transactions and transition authority remain with the state owner.

use super::{
    AuthorizationDecision, AuthorizationState, MAX_DECISIONS, MAX_HISTORY_ENTRIES, PermissionKey,
    StateCandidate, hash, permission_dictionary,
};
use crate::{
    authorization::sealed::AuthorizationKey,
    encoding::{encode_hex, parse_hex},
};
use zeroize::Zeroizing;

pub(super) const DOMAIN: &[u8] = b"Ekdys segmented authorization history\0\x01";
pub(super) const PLAINTEXT_BYTES: usize = 1024;
pub(super) const ENVELOPE_BYTES: usize = 32 + PLAINTEXT_BYTES + 16;
pub(super) const DICTIONARY_OFFSET: usize = 80;
pub(super) const BASELINE_OFFSET: usize = DICTIONARY_OFFSET + MAX_DECISIONS * 32;
pub(super) const HISTORY_OFFSET: usize = BASELINE_OFFSET + MAX_DECISIONS;
/// Exact lowercase hex length, excluding any protocol delimiter.
pub const CIPHERTEXT_CHARS: usize = ENVELOPE_BYTES * 2;

pub(super) fn seal(
    state: AuthorizationState,
    key: &AuthorizationKey,
    binding: &[u8; 32],
) -> Result<StateCandidate, &'static str> {
    if state.history.len() > MAX_HISTORY_ENTRIES {
        return Err("authorization_history_capacity");
    }
    require_state_shape(&state)?;
    let dictionary = permission_dictionary(&state)?;
    let mut plaintext = Zeroizing::new([0; PLAINTEXT_BYTES]);
    plaintext[0] = 1;
    plaintext[1] = dictionary.len() as u8;
    plaintext[2..4].copy_from_slice(&(state.history.len() as u16).to_be_bytes());
    plaintext[4..36].copy_from_slice(&state.previous_hash);
    plaintext[36..44].copy_from_slice(&state.base_revision.to_be_bytes());
    plaintext[44..76].copy_from_slice(&state.previous_segment_hash);
    plaintext[76] = u8::from(!state.baseline_locked);
    plaintext[77] = state.baseline_decisions.len() as u8;
    for (bytes, permission) in plaintext[DICTIONARY_OFFSET..BASELINE_OFFSET]
        .as_chunks_mut::<32>()
        .0
        .iter_mut()
        .zip(&dictionary)
    {
        bytes.copy_from_slice(&permission.0);
    }
    for (byte, (_, allowed)) in plaintext[BASELINE_OFFSET..HISTORY_OFFSET]
        .iter_mut()
        .zip(&state.baseline_decisions)
    {
        *byte = u8::from(*allowed);
    }
    for (byte, decision) in plaintext[HISTORY_OFFSET..].iter_mut().zip(&state.history) {
        *byte = match decision {
            AuthorizationDecision::Locked => 0,
            AuthorizationDecision::Unlocked => 1,
            AuthorizationDecision::Permission { key, allowed } => {
                let index = dictionary
                    .iter()
                    .position(|entry| entry == key)
                    .ok_or("invalid_authorization_state")?;
                (if *allowed { 0x10 } else { 0x20 }) + index as u8
            }
        };
    }
    let mut envelope = [0; ENVELOPE_BYTES];
    key.seal_payload(DOMAIN, binding, &mut *plaintext, &mut envelope)
        .map_err(|_| "authorization_state_encryption_failed")?;
    let ciphertext = encode_hex(&envelope);
    Ok(StateCandidate {
        hash: encode_hex(&hash(&ciphertext)),
        ciphertext,
        state,
    })
}

fn require_state_shape(state: &AuthorizationState) -> Result<(), &'static str> {
    let initial_segment = state.base_revision == 1;
    if state.base_revision == 0
        || !(state.base_revision - 1).is_multiple_of(MAX_HISTORY_ENTRIES as u64)
        || initial_segment != (state.previous_segment_hash == [0; 32])
        || (initial_segment && (!state.baseline_locked || !state.baseline_decisions.is_empty()))
        || ((initial_segment && state.history.is_empty()) != (state.previous_hash == [0; 32]))
        || (!initial_segment
            && state.history.is_empty()
            && state.previous_hash != state.previous_segment_hash)
    {
        return Err("invalid_authorization_state");
    }
    state
        .base_revision
        .checked_add(state.history.len() as u64)
        .ok_or("authorization_revision_capacity")?;
    Ok(())
}

pub(super) fn open(
    ciphertext: &str,
    expected_hash: &[u8; 32],
    key: &AuthorizationKey,
    binding: &[u8; 32],
) -> Result<AuthorizationState, &'static str> {
    let envelope = parse_hex::<ENVELOPE_BYTES>(ciphertext).ok_or("invalid_authorization_state")?;
    if hash(ciphertext) != *expected_hash {
        return Err("authorization_state_mismatch");
    }
    let mut plaintext = Zeroizing::new([0; PLAINTEXT_BYTES + 16]);
    let bytes = key
        .open_payload(DOMAIN, binding, &envelope, &mut *plaintext)
        .map_err(|_| "authorization_state_integrity")?;
    let dictionary_count = usize::from(bytes[1]);
    let history_count = usize::from(u16::from_be_bytes(
        bytes[2..4]
            .try_into()
            .map_err(|_| "invalid_authorization_state")?,
    ));
    if bytes[0] != 1 || dictionary_count > MAX_DECISIONS || history_count > MAX_HISTORY_ENTRIES {
        return Err("invalid_authorization_state");
    }
    let previous_hash = bytes[4..36]
        .try_into()
        .map_err(|_| "invalid_authorization_state")?;
    let base_revision = u64::from_be_bytes(
        bytes[36..44]
            .try_into()
            .map_err(|_| "invalid_authorization_state")?,
    );
    let previous_segment_hash = bytes[44..76]
        .try_into()
        .map_err(|_| "invalid_authorization_state")?;
    let baseline_count = usize::from(bytes[77]);
    let dictionary_end = DICTIONARY_OFFSET + dictionary_count * 32;
    let history_end = HISTORY_OFFSET + history_count;
    if bytes[76] > 1
        || baseline_count > dictionary_count
        || bytes[78..DICTIONARY_OFFSET].iter().any(|byte| *byte != 0)
        || bytes[dictionary_end..BASELINE_OFFSET]
            .iter()
            .any(|byte| *byte != 0)
        || bytes[BASELINE_OFFSET..BASELINE_OFFSET + baseline_count]
            .iter()
            .any(|byte| *byte > 1)
        || bytes[BASELINE_OFFSET + baseline_count..HISTORY_OFFSET]
            .iter()
            .any(|byte| *byte != 0)
        || bytes[history_end..].iter().any(|byte| *byte != 0)
    {
        return Err("invalid_authorization_state");
    }
    let mut dictionary = Vec::with_capacity(dictionary_count);
    for entry in bytes[DICTIONARY_OFFSET..dictionary_end].as_chunks::<32>().0 {
        let key = PermissionKey(*entry);
        if dictionary.contains(&key) {
            return Err("invalid_authorization_state");
        }
        dictionary.push(key);
    }
    let baseline_decisions = dictionary[..baseline_count]
        .iter()
        .copied()
        .zip(
            bytes[BASELINE_OFFSET..BASELINE_OFFSET + baseline_count]
                .iter()
                .map(|byte| *byte == 1),
        )
        .collect();
    let mut referenced = baseline_count;
    let mut history = Vec::with_capacity(history_count);
    for code in &bytes[HISTORY_OFFSET..history_end] {
        let decision = match *code {
            0 => AuthorizationDecision::Locked,
            1 => AuthorizationDecision::Unlocked,
            0x10..=0x2f => {
                let index = usize::from(*code & 0x0f);
                let permission = *dictionary.get(index).ok_or("invalid_authorization_state")?;
                if index > referenced {
                    return Err("invalid_authorization_state");
                }
                if index == referenced {
                    referenced += 1;
                }
                AuthorizationDecision::Permission {
                    key: permission,
                    allowed: *code < 0x20,
                }
            }
            _ => return Err("invalid_authorization_state"),
        };
        history.push(decision);
    }
    if referenced != dictionary_count {
        return Err("invalid_authorization_state");
    }
    let state = AuthorizationState {
        previous_hash,
        base_revision,
        previous_segment_hash,
        baseline_locked: bytes[76] == 0,
        baseline_decisions,
        history,
    };
    require_state_shape(&state)?;
    Ok(state)
}
