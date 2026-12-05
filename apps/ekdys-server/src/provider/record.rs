//! Immutable encrypted provider records selected by an independent whole-file hash.
//!
//! The external random master key remains outside this file. One record binds a
//! signing seed, Ready root or explicit refusal, deployment, exact snapshot,
//! caller and purposes. Caller proof and independently selected policy do not
//! provide OS master-key custody or prove a selected record is globally current.

mod call;
mod identity;
mod snapshot;
pub use crate::bootstrap::provider::ProviderRefusal;
pub use call::{
    AuthorizedProviderCall, CALL_CHALLENGE_BYTES, PendingProviderCall, ProviderCallPlan,
    ProviderCallPolicy,
};
pub use identity::ProviderIdentityPlan;
pub use snapshot::{ProviderRootPlan, ProviderSnapshotPlan};

use crate::{
    authorization::sealed::AuthorizationKey,
    bootstrap::provider::{self, bind_deployment},
    encoding::{encode_hex, parse_hex},
    private_file::{Role, Target},
};
use ring::{
    digest::{SHA256, digest},
    signature::{Ed25519KeyPair, KeyPair},
};
use std::path::Path;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

const DOMAIN: &[u8] = b"Ekdys encrypted provider record\0\x01";
const PLAINTEXT_BYTES: usize = 160;
const ENVELOPE_BYTES: usize = 32 + PLAINTEXT_BYTES + 16;
pub const CIPHERTEXT_CHARS: usize = ENVELOPE_BYTES * 2;
const DEPLOYMENT: std::ops::Range<usize> = 0..16;
const SNAPSHOT: std::ops::Range<usize> = 16..48;
const PURPOSES: usize = 48;
const STATUS: usize = 49;
const RESERVED: std::ops::Range<usize> = 50..64;
const SEED: std::ops::Range<usize> = 64..96;
const ROOT: std::ops::Range<usize> = 96..128;
const CALLER: std::ops::Range<usize> = 128..160;
const RECOVERY: u8 = 1 << 4;

#[derive(Clone, Copy)]
enum RecordStatus {
    Ready,
    Refusal(ProviderRefusal),
}

enum RecordChange {
    Rewrap,
    Identity(identity::IdentityChange),
    Snapshot([u8; 32]),
    Root {
        snapshot: [u8; 32],
        root: Zeroizing<[u8; 32]>,
    },
}

impl RecordStatus {
    fn parse(status: u8) -> Result<Self, &'static str> {
        match status {
            1 => Ok(Self::Ready),
            2 => Ok(Self::Refusal(ProviderRefusal::Locked)),
            3 => Ok(Self::Refusal(ProviderRefusal::Missing)),
            4 => Ok(Self::Refusal(ProviderRefusal::Unavailable)),
            _ => Err("invalid_provider_record"),
        }
    }

    fn encode(self) -> u8 {
        match self {
            Self::Ready => 1,
            Self::Refusal(refusal) => refusal as u8,
        }
    }
}

/// Independently chosen public selection and allowed uses; it owns no secret.
pub struct ProviderRecordPlan {
    deployment: [u8; 16],
    snapshot: [u8; 32],
    purposes: u8,
    binding: [u8; 32],
    caller: [u8; 32],
}

/// Public installation receipt. Neither value replaces independent trust.
pub struct ProviderRecordReceipt {
    pub record_hash: String,
    pub provider_public_key: String,
}

impl ProviderRecordPlan {
    pub fn from_hex(
        deployment_id: &str,
        snapshot_hash: &str,
        purposes: &str,
        caller_public_key: &str,
    ) -> Result<Self, &'static str> {
        let deployment = parse_hex(deployment_id)
            .filter(|value| *value != [0; 16])
            .ok_or("invalid_provider_record_deployment")?;
        let snapshot = parse_hex(snapshot_hash)
            .filter(|value| *value != [0; 32])
            .ok_or("invalid_provider_record_snapshot")?;
        let purposes = parse_purposes(purposes)?;
        let caller = parse_caller(caller_public_key)?;
        Ok(Self {
            deployment,
            snapshot,
            purposes,
            binding: bind_deployment(&deployment),
            caller,
        })
    }

    /// Create a new immutable record, or authenticate and synchronize the exact
    /// same plaintext without rewriting it. All three secret roles are distinct.
    pub fn store(
        &self,
        path: &Path,
        master: &AuthorizationKey,
        seed: Zeroizing<[u8; 32]>,
        root: Zeroizing<[u8; 32]>,
    ) -> Result<ProviderRecordReceipt, &'static str> {
        self.store_content(path, master, seed, root, RecordStatus::Ready)
    }

    /// Create or confirm an independently selected encrypted refusal policy.
    /// No supplied root is accepted or retained in this record.
    pub fn store_refusal(
        &self,
        path: &Path,
        master: &AuthorizationKey,
        seed: Zeroizing<[u8; 32]>,
        refusal: ProviderRefusal,
    ) -> Result<ProviderRecordReceipt, &'static str> {
        self.store_content(
            path,
            master,
            seed,
            Zeroizing::new([0; 32]),
            RecordStatus::Refusal(refusal),
        )
    }

    fn store_content(
        &self,
        path: &Path,
        master: &AuthorizationKey,
        seed: Zeroizing<[u8; 32]>,
        root: Zeroizing<[u8; 32]>,
        status: RecordStatus,
    ) -> Result<ProviderRecordReceipt, &'static str> {
        validate_keys(master, &seed, &root, status)?;
        let mut plaintext = Zeroizing::new([0; PLAINTEXT_BYTES]);
        plaintext[DEPLOYMENT].copy_from_slice(&self.deployment);
        plaintext[SNAPSHOT].copy_from_slice(&self.snapshot);
        plaintext[PURPOSES] = self.purposes;
        plaintext[STATUS] = status.encode();
        plaintext[SEED].copy_from_slice(seed.as_ref());
        plaintext[ROOT].copy_from_slice(root.as_ref());
        plaintext[CALLER].copy_from_slice(&self.caller);
        let provider_public_key = public_key(&seed)?;
        if provider_public_key == encode_hex(&self.caller) {
            return Err("provider_record_key_reuse");
        }
        drop(seed);
        drop(root);

        let target = Target::open(path, Role::ProviderRecord)?;
        target.lock()?;
        let record_hash = retain(&target, master, &self.binding, &mut plaintext)?;
        Ok(ProviderRecordReceipt {
            record_hash,
            provider_public_key,
        })
    }
}

/// Validate independent public selection before a controller supplies secrets.
pub fn validate_reference(record_hash: &str, deployment_id: &str) -> Result<(), &'static str> {
    parse_reference(record_hash, deployment_id).map(|_| ())
}

/// Preserve one independently selected authenticated record under a different
/// external master. Its complete policy, signer and root or refusal stay unchanged.
/// This does not publish a current selection or retire the original record/key.
pub fn rewrap(
    source: &Path,
    expected_source_hash: &str,
    deployment_id: &str,
    source_master: &AuthorizationKey,
    destination: &Path,
    destination_master: Zeroizing<[u8; 32]>,
) -> Result<ProviderRecordReceipt, &'static str> {
    let (expected, deployment) = parse_reference(expected_source_hash, deployment_id)?;
    transfer(
        source,
        (&expected, &deployment),
        source_master,
        destination,
        destination_master,
        RecordChange::Rewrap,
    )
}

fn transfer(
    source: &Path,
    selection: (&[u8; 32], &[u8; 16]),
    source_master: &AuthorizationKey,
    destination: &Path,
    destination_master: Zeroizing<[u8; 32]>,
    change: RecordChange,
) -> Result<ProviderRecordReceipt, &'static str> {
    let (expected, deployment) = selection;
    let zero = source_master.matches_key(&[0; 32])
        | bool::from(destination_master.as_ref().ct_eq(&[0; 32]));
    if zero {
        return Err("provider_record_key_invalid");
    }
    if source_master.matches_key(&destination_master) {
        return Err("provider_record_key_unchanged");
    }
    let destination_master_public_key = if let RecordChange::Root { root, .. } = &change {
        if bool::from(root.as_ref().ct_eq(&[0; 32])) {
            return Err("provider_record_key_invalid");
        }
        if source_master.matches_key(root)
            | bool::from(destination_master.as_ref().ct_eq(root.as_ref()))
        {
            return Err("provider_record_key_reuse");
        }
        Some(public_key(&destination_master)?)
    } else {
        None
    };
    let source = Target::open(source, Role::ProviderRecord)?;
    let destination = Target::open(destination, Role::ProviderRecord)?;
    source.require_separate_directory(&destination.directory)?;
    source.lock()?;
    destination.lock()?;
    let binding = bind_deployment(deployment);
    let mut plaintext = read(&source, expected, source_master, &binding)?;
    let destination_master = AuthorizationKey::new(destination_master);
    validate_keys(
        &destination_master,
        array(&plaintext[SEED])?,
        array(&plaintext[ROOT])?,
        RecordStatus::parse(plaintext[STATUS])?,
    )?;
    let payload: &mut [u8; PLAINTEXT_BYTES] = (&mut plaintext[..PLAINTEXT_BYTES])
        .try_into()
        .map_err(|_| "invalid_provider_record")?;
    let provider_public_key = match change {
        RecordChange::Identity(identity) => {
            identity.apply(source_master, &destination_master, payload)?
        }
        RecordChange::Snapshot(snapshot) => {
            if bool::from(payload[SNAPSHOT].ct_eq(&snapshot)) {
                return Err("provider_record_snapshot_unchanged");
            }
            payload[SNAPSHOT].copy_from_slice(&snapshot);
            public_key(array(&payload[SEED])?)?
        }
        RecordChange::Root { snapshot, root } => {
            if !matches!(RecordStatus::parse(payload[STATUS])?, RecordStatus::Ready) {
                return Err("provider_record_root_unavailable");
            }
            validate_keys(
                &destination_master,
                array(&payload[SEED])?,
                &root,
                RecordStatus::Ready,
            )?;
            let caller = encode_hex(&payload[CALLER]);
            if public_key(&root)? == caller
                || destination_master_public_key.as_deref() == Some(caller.as_str())
            {
                return Err("provider_record_key_reuse");
            }
            if bool::from(payload[ROOT].ct_eq(root.as_ref())) {
                return Err("provider_record_root_unchanged");
            }
            if bool::from(payload[SNAPSHOT].ct_eq(&snapshot)) {
                return Err("provider_record_snapshot_unchanged");
            }
            payload[ROOT].copy_from_slice(root.as_ref());
            payload[SNAPSHOT].copy_from_slice(&snapshot);
            public_key(array(&payload[SEED])?)?
        }
        RecordChange::Rewrap => public_key(array(&payload[SEED])?)?,
    };
    let record_hash = retain(&destination, &destination_master, &binding, payload)?;
    Ok(ProviderRecordReceipt {
        record_hash,
        provider_public_key,
    })
}

/// Authenticate one externally selected record, match its exact request policy,
/// and return only the existing signed response. No seed or raw-root getter exists.
pub fn respond(
    path: &Path,
    master: &AuthorizationKey,
    call: AuthorizedProviderCall,
) -> Result<Zeroizing<[u8; provider::RESPONSE_BYTES]>, &'static str> {
    let AuthorizedProviderCall {
        expected,
        deployment,
        caller,
        query,
    } = call;
    let binding = bind_deployment(&deployment);
    if master.matches_key(&[0; 32]) {
        return Err("provider_record_key_invalid");
    }
    let target = Target::open(path, Role::ProviderRecord)?;
    target.lock()?;
    let plaintext = read(&target, &expected, master, &binding)?;
    if !bool::from(plaintext[CALLER].ct_eq(&caller)) {
        return Err("provider_record_caller_denied");
    }
    let requested = 1 << (query.purpose as u8 - 1);
    if plaintext[PURPOSES] & requested == 0
        || !bool::from(plaintext[SNAPSHOT].ct_eq(&query.expected_hash))
        || !bool::from(plaintext[DEPLOYMENT].ct_eq(&deployment))
    {
        return Err("provider_record_request");
    }
    let seed = array(&plaintext[SEED])?;
    crate::current::files::check()?;
    match RecordStatus::parse(plaintext[STATUS])? {
        RecordStatus::Ready => query.response(&deployment, seed, array(&plaintext[ROOT])?),
        RecordStatus::Refusal(refusal) => query.refusal(&deployment, seed, refusal),
    }
}

pub(crate) fn parse_reference(
    record_hash: &str,
    deployment_id: &str,
) -> Result<([u8; 32], [u8; 16]), &'static str> {
    let expected = parse_hex(record_hash)
        .filter(|value| *value != [0; 32])
        .ok_or("invalid_provider_record_hash")?;
    let deployment = parse_hex(deployment_id)
        .filter(|value| *value != [0; 16])
        .ok_or("invalid_provider_record_deployment")?;
    Ok((expected, deployment))
}

/// Check the exact record and known caller credentials before system custody
/// seals them. This administrative check never exports a root or response.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn verify_supply(
    path: &Path,
    expected: &[u8; 32],
    deployment: &[u8; 16],
    caller_seed: &[u8; 32],
    master: &AuthorizationKey,
) -> Result<(), &'static str> {
    let target = Target::open(path, Role::ProviderRecord)?;
    target.lock()?;
    let plaintext = read(&target, expected, master, &bind_deployment(deployment))?;
    if bool::from(caller_seed.ct_eq(array(&plaintext[SEED])?))
        | bool::from(caller_seed.ct_eq(array(&plaintext[ROOT])?))
        | master.matches_key(caller_seed)
    {
        return Err("provider_record_key_reuse");
    }
    let caller = Ed25519KeyPair::from_seed_unchecked(caller_seed)
        .map_err(|_| "invalid_provider_call_key")?;
    if !bool::from(plaintext[CALLER].ct_eq(caller.public_key().as_ref())) {
        return Err("provider_record_caller_denied");
    }
    Ok(())
}

fn valid_purposes(mask: u8) -> bool {
    mask != 0 && mask & !0x1f == 0 && (mask & RECOVERY == 0 || mask == RECOVERY)
}

fn parse_purposes(purposes: &str) -> Result<u8, &'static str> {
    let mut mask = 0;
    for purpose in purposes.split(',') {
        let bit = match purpose {
            "startup" => 1,
            "storage" => 1 << 1,
            "state-recovery" => 1 << 2,
            "maintenance" => 1 << 3,
            "recovery" => RECOVERY,
            _ => return Err("invalid_provider_record_purposes"),
        };
        if mask & bit != 0 {
            return Err("invalid_provider_record_purposes");
        }
        mask |= bit;
    }
    if !valid_purposes(mask) {
        return Err("invalid_provider_record_purposes");
    }
    Ok(mask)
}

fn parse_caller(caller_public_key: &str) -> Result<[u8; 32], &'static str> {
    parse_hex(caller_public_key)
        .filter(|value| *value != [0; 32])
        .ok_or("invalid_provider_call_key")
}

fn record_hash(ciphertext: &str) -> [u8; 32] {
    let mut result = [0; 32];
    result.copy_from_slice(digest(&SHA256, ciphertext.as_bytes()).as_ref());
    result
}

fn array(bytes: &[u8]) -> Result<&[u8; 32], &'static str> {
    bytes.try_into().map_err(|_| "invalid_provider_record")
}

fn validate_keys(
    master: &AuthorizationKey,
    seed: &[u8; 32],
    root: &[u8; 32],
    status: RecordStatus,
) -> Result<(), &'static str> {
    let root_zero = bool::from(root.ct_eq(&[0; 32]));
    let mut zero = master.matches_key(&[0; 32]) | bool::from(seed.ct_eq(&[0; 32]));
    let mut reused = master.matches_key(seed);
    match status {
        RecordStatus::Ready => {
            zero |= root_zero;
            reused |= master.matches_key(root) | bool::from(seed.ct_eq(root));
        }
        RecordStatus::Refusal(_) if !root_zero => return Err("invalid_provider_record"),
        RecordStatus::Refusal(_) => {}
    }
    if zero {
        return Err("provider_record_key_invalid");
    }
    if reused {
        return Err("provider_record_key_reuse");
    }
    Ok(())
}

fn public_key(seed: &[u8; 32]) -> Result<String, &'static str> {
    let key = Ed25519KeyPair::from_seed_unchecked(seed).map_err(|_| "invalid_provider_record")?;
    Ok(encode_hex(key.public_key().as_ref()))
}

fn read(
    target: &Target,
    expected: &[u8; 32],
    master: &AuthorizationKey,
    binding: &[u8; 32],
) -> Result<Zeroizing<[u8; PLAINTEXT_BYTES + 16]>, &'static str> {
    let (_, ciphertext) = target.read()?;
    if !bool::from(record_hash(&ciphertext).ct_eq(expected)) {
        return Err("provider_record_mismatch");
    }
    open(&ciphertext, master, binding)
}

fn retain(
    target: &Target,
    master: &AuthorizationKey,
    binding: &[u8; 32],
    plaintext: &mut [u8; PLAINTEXT_BYTES],
) -> Result<String, &'static str> {
    if target.exists()? {
        let (file, ciphertext) = target.read()?;
        let installed = open(&ciphertext, master, binding)?;
        if !bool::from(plaintext.as_ref().ct_eq(&installed[..PLAINTEXT_BYTES])) {
            return Err("provider_record_exists");
        }
        target
            .synchronize(&file)
            .map_err(|_| "provider_record_unknown")?;
        return Ok(encode_hex(&record_hash(&ciphertext)));
    }
    let mut envelope = [0; ENVELOPE_BYTES];
    master
        .seal_payload(DOMAIN, binding, plaintext, &mut envelope)
        .map_err(|_| "provider_record_encryption_failed")?;
    let ciphertext = encode_hex(&envelope);
    target.create(ciphertext.as_bytes())?;
    Ok(encode_hex(&record_hash(&ciphertext)))
}

fn open(
    ciphertext: &str,
    master: &AuthorizationKey,
    expected_binding: &[u8; 32],
) -> Result<Zeroizing<[u8; PLAINTEXT_BYTES + 16]>, &'static str> {
    let envelope: [u8; ENVELOPE_BYTES] = parse_hex(ciphertext).ok_or("invalid_provider_record")?;
    let mut plaintext = Zeroizing::new([0; PLAINTEXT_BYTES + 16]);
    let authenticated = master
        .open_payload(DOMAIN, expected_binding, &envelope, &mut *plaintext)
        .map_err(|_| "provider_record_integrity")?;
    if authenticated.len() != PLAINTEXT_BYTES
        || authenticated[DEPLOYMENT] == [0; 16]
        || authenticated[SNAPSHOT] == [0; 32]
        || authenticated[CALLER] == [0; 32]
        || !valid_purposes(authenticated[PURPOSES])
        || authenticated[RESERVED].iter().any(|value| *value != 0)
    {
        return Err("invalid_provider_record");
    }
    let deployment: &[u8; 16] = authenticated[DEPLOYMENT]
        .try_into()
        .map_err(|_| "invalid_provider_record")?;
    if !bool::from(bind_deployment(deployment).ct_eq(expected_binding)) {
        return Err("invalid_provider_record");
    }
    validate_keys(
        master,
        array(&authenticated[SEED])?,
        array(&authenticated[ROOT])?,
        RecordStatus::parse(authenticated[STATUS])?,
    )?;
    if public_key(array(&authenticated[SEED])?)? == encode_hex(&authenticated[CALLER]) {
        return Err("provider_record_key_reuse");
    }
    Ok(plaintext)
}

#[cfg(test)]
mod tests;
