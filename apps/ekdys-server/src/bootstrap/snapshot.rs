//! Encrypted startup snapshots selected by an independent current hash.
//!
//! This owner binds one public signing root, configuration/state expectations
//! and authorization key, with an optional exact encrypted-store reference.
//! Independent recovery snapshots use a separate purpose and require explicit
//! recovery before any normal startup reader can consume their bootstrap::credentials.
//! Explicit expectation updates create a separate snapshot and never update
//! the selected files, grant a Host permission, or establish global freshness.
//! Storage publication explicitly replaces only the selected startup copy.

use crate::{
    authorization::sealed::AuthorizationKey,
    bootstrap::credentials::BootstrapTrust,
    bootstrap::provider::deployment_binding,
    encoding::{encode_hex, parse_hex},
    private_file::{Role, Target},
};
use ring::digest::{SHA256, digest};
#[cfg(any(test, all(feature = "sqlcipher", unix)))]
use std::path::PathBuf;
use std::{fs::File, path::Path};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

mod publication;
pub use publication::StartupStoragePublication;
mod retirement;
pub use retirement::StartupSnapshotRetirement;

#[cfg(all(feature = "sqlcipher", unix))]
mod storage;
#[cfg(all(feature = "sqlcipher", unix))]
pub use storage::{StartupStorageUpdate, update_storage};

const STARTUP_DOMAIN: &[u8] = b"Ekdys encrypted startup credentials\0\x01";
const RECOVERY_DOMAIN: &[u8] = b"Ekdys encrypted startup recovery\0\x01";
const PLAINTEXT_BYTES: usize = 256;
const ENVELOPE_BYTES: usize = 32 + PLAINTEXT_BYTES + 16;
pub const CIPHERTEXT_CHARS: usize = ENVELOPE_BYTES * 2;
const ROOT: std::ops::Range<usize> = 1..33;
const CONFIGURATION_HASH: std::ops::Range<usize> = 33..65;
const STATE_ID: std::ops::Range<usize> = 65..81;
const STATE_HASH: std::ops::Range<usize> = 81..113;
const AUTHORIZATION_KEY: std::ops::Range<usize> = 113..145;
const STORAGE_TAG: usize = 145;
const STORAGE_REFERENCE: std::ops::Range<usize> = 146..178;
const STORAGE_ROOT: std::ops::Range<usize> = 178..210;
const PADDING: std::ops::Range<usize> = 210..PLAINTEXT_BYTES;

#[derive(Clone, Copy)]
enum Purpose {
    Startup,
    Recovery,
}

impl Purpose {
    fn domain(self) -> &'static [u8] {
        match self {
            Self::Startup => STARTUP_DOMAIN,
            Self::Recovery => RECOVERY_DOMAIN,
        }
    }
}

/// Public metadata validated before either external key is read.
pub struct StartupCredentialsPlan {
    root: [u8; 32],
    configuration_hash: [u8; 32],
    state_id: [u8; 16],
    state_hash: [u8; 32],
    binding: [u8; 32],
    storage_reference: Option<[u8; 32]>,
}

/// Independently selected public expectations for a new immutable snapshot.
/// Parsing does not authenticate the selected files or prove their freshness.
pub struct StartupExpectations {
    configuration_hash: [u8; 32],
    state_hash: [u8; 32],
}

/// One authenticated startup handoff. Its key is consumed into the original
/// control owner rather than exposed, cloned or formatted by this module.
pub struct StartupCredentials {
    trust: BootstrapTrust,
    state_id: [u8; 16],
    state_hash: String,
    authorization_key: AuthorizationKey,
    storage: Option<StorageUnlock>,
}

/// One authenticated startup snapshot selection. Each unlock reopens that exact
/// file and requires the external wrapping key anew, without retaining its root.
pub struct StorageUnlock {
    #[cfg(any(test, all(feature = "sqlcipher", unix)))]
    path: PathBuf,
    #[cfg(any(test, all(feature = "sqlcipher", unix)))]
    expected_hash: [u8; 32],
    #[cfg(any(test, all(feature = "sqlcipher", unix)))]
    binding: [u8; 32],
    reference_hash: [u8; 32],
}

fn credentials_hash(ciphertext: &str) -> [u8; 32] {
    let mut hash = [0; 32];
    hash.copy_from_slice(digest(&SHA256, ciphertext.as_bytes()).as_ref());
    hash
}

/// Reject a known invalid external key before opening any snapshot path.
/// This sentinel check cannot establish that a nonzero key has sufficient entropy.
fn validate_wrapping_key(key: &AuthorizationKey) -> Result<(), &'static str> {
    if key.matches_key(&[0; 32]) {
        return Err("startup_credentials_key_invalid");
    }
    Ok(())
}

/// Validate the independent reference before requesting its wrapping key.
pub fn validate_reference(expected_hash: &str, deployment_id: &str) -> Result<(), &'static str> {
    parse_hex::<32>(expected_hash).ok_or("invalid_startup_credentials_hash")?;
    deployment_binding(deployment_id)?;
    Ok(())
}

/// The startup credentials has a separate owner and directory from each file it
/// selects. Compare actual opened directory identities before requesting keys.
pub fn validate_location(
    credentials: &Path,
    configuration: &Path,
    checkpoint: &Path,
    state: &Path,
) -> Result<(), &'static str> {
    let target = Target::open(credentials, Role::StartupCredentials)?;
    for other in [configuration, checkpoint, state] {
        target.require_separate_from(other)?;
    }
    Ok(())
}

impl StartupExpectations {
    pub fn from_hex(configuration_hash: &str, state_hash: &str) -> Result<Self, &'static str> {
        Ok(Self {
            configuration_hash: parse_hex(configuration_hash)
                .ok_or("invalid_configuration_hash")?,
            state_hash: parse_hex(state_hash).ok_or("invalid_authorization_state_hash")?,
        })
    }
}

impl StartupCredentialsPlan {
    pub fn from_hex(
        root: &str,
        configuration_hash: &str,
        state_id: &str,
        state_hash: &str,
        deployment_id: &str,
    ) -> Result<Self, &'static str> {
        Ok(Self {
            root: parse_hex(root).ok_or("invalid_bootstrap_key")?,
            configuration_hash: parse_hex(configuration_hash)
                .ok_or("invalid_configuration_hash")?,
            state_id: parse_hex(state_id)
                .filter(|value| *value != [0; 16])
                .ok_or("invalid_startup_credentials_state")?,
            state_hash: parse_hex(state_hash).ok_or("invalid_authorization_state_hash")?,
            binding: deployment_binding(deployment_id)?,
            storage_reference: None,
        })
    }

    pub fn with_storage_reference(mut self, reference_hash: &str) -> Result<Self, &'static str> {
        self.storage_reference = Some(
            parse_hex(reference_hash)
                .filter(|hash| *hash != [0; 32])
                .ok_or("invalid_startup_credentials_storage")?,
        );
        Ok(self)
    }

    /// Create one encrypted handoff, or explicitly confirm the same existing
    /// authenticated payload without rewriting it. A different payload is never
    /// installed over an old file, even when the wrapping key is correct.
    pub fn store(
        &self,
        path: &Path,
        wrapping_key: &AuthorizationKey,
        authorization_key: Zeroizing<[u8; 32]>,
        storage_root: Option<Zeroizing<[u8; 32]>>,
    ) -> Result<String, &'static str> {
        validate_wrapping_key(wrapping_key)?;
        if bool::from(authorization_key.as_ref().ct_eq(&[0; 32])) {
            return Err("startup_credentials_key_invalid");
        }
        if wrapping_key.matches_key(&authorization_key) {
            return Err("startup_credentials_key_reuse");
        }
        match (&self.storage_reference, &storage_root) {
            (Some(_), None) => return Err("startup_credentials_storage_required"),
            (None, Some(_)) => return Err("unexpected_startup_credentials_storage"),
            _ => {}
        }
        if let Some(root) = storage_root.as_ref()
            && **root == [0; 32]
        {
            return Err("invalid_startup_credentials_storage");
        }
        if let Some(root) = storage_root.as_ref()
            && (wrapping_key.matches_key(root)
                || bool::from(authorization_key.as_ref().ct_eq(root.as_ref())))
        {
            return Err("startup_credentials_key_reuse");
        }
        let target = Target::open(path, Role::StartupCredentials)?;
        target.lock()?;
        let mut plaintext = Zeroizing::new([0; PLAINTEXT_BYTES]);
        plaintext[0] = 1;
        plaintext[ROOT].copy_from_slice(&self.root);
        plaintext[CONFIGURATION_HASH].copy_from_slice(&self.configuration_hash);
        plaintext[STATE_ID].copy_from_slice(&self.state_id);
        plaintext[STATE_HASH].copy_from_slice(&self.state_hash);
        plaintext[AUTHORIZATION_KEY].copy_from_slice(authorization_key.as_ref());
        if let (Some(reference), Some(root)) = (&self.storage_reference, &storage_root) {
            plaintext[STORAGE_TAG] = 1;
            plaintext[STORAGE_REFERENCE].copy_from_slice(reference);
            plaintext[STORAGE_ROOT].copy_from_slice(root.as_ref());
        }
        retain(
            &target,
            wrapping_key,
            &self.binding,
            plaintext,
            Purpose::Startup,
        )
    }
}

impl StartupCredentials {
    pub fn load(
        path: &Path,
        expected_hash: &str,
        deployment_id: &str,
        wrapping_key: &AuthorizationKey,
    ) -> Result<Self, &'static str> {
        let expected = parse_hex::<32>(expected_hash).ok_or("invalid_startup_credentials_hash")?;
        let binding = deployment_binding(deployment_id)?;
        validate_wrapping_key(wrapping_key)?;
        let target = Target::open(path, Role::StartupCredentials)?;
        target.lock()?;
        let plaintext = read(&target, &expected, wrapping_key, &binding, Purpose::Startup)?;
        let mut authorization_key = Zeroizing::new([0; 32]);
        authorization_key.copy_from_slice(&plaintext[AUTHORIZATION_KEY]);
        let trust = BootstrapTrust::from_hex(
            &encode_hex(&plaintext[ROOT]),
            &encode_hex(&plaintext[CONFIGURATION_HASH]),
        )?;
        let mut state_id = [0; 16];
        state_id.copy_from_slice(&plaintext[STATE_ID]);
        let storage = if plaintext[STORAGE_TAG] == 1 {
            let mut reference_hash = [0; 32];
            reference_hash.copy_from_slice(&plaintext[STORAGE_REFERENCE]);
            Some(StorageUnlock {
                #[cfg(any(test, all(feature = "sqlcipher", unix)))]
                path: std::path::absolute(path)
                    .map_err(|_| "startup_credentials_invalid_target")?,
                #[cfg(any(test, all(feature = "sqlcipher", unix)))]
                expected_hash: expected,
                #[cfg(any(test, all(feature = "sqlcipher", unix)))]
                binding,
                reference_hash,
            })
        } else {
            None
        };
        Ok(Self {
            trust,
            state_id,
            state_hash: encode_hex(&plaintext[STATE_HASH]),
            authorization_key: AuthorizationKey::new(authorization_key),
            storage,
        })
    }

    pub fn into_parts(
        self,
    ) -> (
        BootstrapTrust,
        [u8; 16],
        String,
        AuthorizationKey,
        Option<StorageUnlock>,
    ) {
        (
            self.trust,
            self.state_id,
            self.state_hash,
            self.authorization_key,
            self.storage,
        )
    }
}

impl StorageUnlock {
    /// Each cold unlock must receive a fresh provider response for this original
    /// deployment and exact startup selection; it cannot hot-switch the owner.
    #[cfg(any(test, all(feature = "sqlcipher", unix)))]
    pub fn provider_request(
        &self,
        trust: crate::bootstrap::provider::StartupProviderTrust,
    ) -> Result<crate::bootstrap::provider::StartupKeyRequest, &'static str> {
        crate::bootstrap::provider::StartupKeyRequest::for_storage(
            self.expected_hash,
            self.binding,
            trust,
        )
    }

    /// The reference is selected by the same authenticated startup snapshot.
    pub fn reference_hash(&self) -> String {
        encode_hex(&self.reference_hash)
    }

    // The storage adapter immediately consumes this temporary into unsealing.
    // No public caller, Host or plugin can obtain a raw storage root.
    #[cfg(any(test, all(feature = "sqlcipher", unix)))]
    pub(crate) fn root(
        &self,
        wrapping_key: &AuthorizationKey,
    ) -> Result<Zeroizing<[u8; 32]>, &'static str> {
        validate_wrapping_key(wrapping_key)?;
        let target = Target::open(&self.path, Role::StartupCredentials)?;
        target.lock()?;
        let plaintext = read(
            &target,
            &self.expected_hash,
            wrapping_key,
            &self.binding,
            Purpose::Startup,
        )?;
        if plaintext[STORAGE_TAG] != 1
            || !bool::from(plaintext[STORAGE_REFERENCE].ct_eq(&self.reference_hash))
        {
            return Err("startup_credentials_storage_mismatch");
        }
        let mut root = Zeroizing::new([0; 32]);
        root.copy_from_slice(&plaintext[STORAGE_ROOT]);
        Ok(root)
    }
}

/// Retain a separate startup snapshot with only its two expectations replaced.
/// The caller independently selects them; normal startup still authenticates
/// the selected configuration and state. No key or current authority changes.
pub fn update_expectations(
    source: &Path,
    expected_hash: &str,
    deployment_id: &str,
    destination: &Path,
    expectations: StartupExpectations,
    wrapping_key: &AuthorizationKey,
) -> Result<String, &'static str> {
    let expected = parse_hex::<32>(expected_hash).ok_or("invalid_startup_credentials_hash")?;
    let binding = deployment_binding(deployment_id)?;
    validate_wrapping_key(wrapping_key)?;
    let source = Target::open(source, Role::StartupCredentials)?;
    let destination = Target::open(destination, Role::StartupCredentials)?;
    source.require_separate_directory(&destination.directory)?;
    source.lock()?;
    destination.lock()?;
    let mut plaintext = read(&source, &expected, wrapping_key, &binding, Purpose::Startup)?;
    plaintext[CONFIGURATION_HASH].copy_from_slice(&expectations.configuration_hash);
    plaintext[STATE_HASH].copy_from_slice(&expectations.state_hash);
    retain(
        &destination,
        wrapping_key,
        &binding,
        plaintext,
        Purpose::Startup,
    )
}

/// Preserve an authenticated handoff under a different external wrapping key.
/// Both directory leases remain held until the immutable destination is saved
/// or confirmed. This never changes the source, data key or current authority.
pub fn rewrap(
    source: &Path,
    expected_hash: &str,
    deployment_id: &str,
    destination: &Path,
    wrapping_key: &AuthorizationKey,
    replacement_key: Zeroizing<[u8; 32]>,
) -> Result<String, &'static str> {
    transfer(
        source,
        expected_hash,
        deployment_id,
        destination,
        wrapping_key,
        replacement_key,
        (Purpose::Startup, Purpose::Startup),
    )
}

/// Retain an independently protected recovery snapshot after authenticating the
/// selected startup credentials. It cannot be used by normal startup readers.
/// Possession and custody of its recovery root and current hash remain external.
pub fn prepare_recovery(
    source: &Path,
    expected_hash: &str,
    deployment_id: &str,
    destination: &Path,
    wrapping_key: &AuthorizationKey,
    recovery_root: Zeroizing<[u8; 32]>,
) -> Result<String, &'static str> {
    transfer(
        source,
        expected_hash,
        deployment_id,
        destination,
        wrapping_key,
        recovery_root,
        (Purpose::Startup, Purpose::Recovery),
    )
}

/// Preserve an authenticated Recovery under a new independent recovery root.
/// No normal startup file or key is needed and no normal snapshot is created.
/// The original Recovery remains valid; publication and revocation stay external.
pub fn rewrap_recovery(
    source: &Path,
    expected_hash: &str,
    deployment_id: &str,
    destination: &Path,
    recovery_root: &AuthorizationKey,
    replacement_root: Zeroizing<[u8; 32]>,
) -> Result<String, &'static str> {
    transfer(
        source,
        expected_hash,
        deployment_id,
        destination,
        recovery_root,
        replacement_root,
        (Purpose::Recovery, Purpose::Recovery),
    )
}

/// Authenticate and synchronize one independently selected Recovery in place.
/// This confirms local readability without creating a normal snapshot, exporting
/// its keys, or proving independent custody, freshness or recovery authorization.
pub fn verify_recovery(
    path: &Path,
    expected_hash: &str,
    deployment_id: &str,
    recovery_root: &AuthorizationKey,
) -> Result<(), &'static str> {
    let expected = parse_hex::<32>(expected_hash).ok_or("invalid_startup_credentials_hash")?;
    let binding = deployment_binding(deployment_id)?;
    validate_wrapping_key(recovery_root)?;
    let target = Target::open(path, Role::StartupCredentials)?;
    target.lock()?;
    let (file, ciphertext) = read_ciphertext(&target, &expected)?;
    let plaintext = open(&ciphertext, recovery_root, &binding, Purpose::Recovery)?;
    drop(plaintext);
    target
        .synchronize(&file)
        .map_err(|_| "startup_credentials_unknown")
}

/// Recover one exact independently selected snapshot under a new startup key.
/// This requires no original startup file or key, grants no Host permission and
/// does not publish a current expectation or revoke any old file or key.
pub fn recover(
    recovery: &Path,
    expected_hash: &str,
    deployment_id: &str,
    destination: &Path,
    recovery_root: &AuthorizationKey,
    replacement_key: Zeroizing<[u8; 32]>,
) -> Result<String, &'static str> {
    transfer(
        recovery,
        expected_hash,
        deployment_id,
        destination,
        recovery_root,
        replacement_key,
        (Purpose::Recovery, Purpose::Startup),
    )
}

fn transfer(
    source: &Path,
    expected_hash: &str,
    deployment_id: &str,
    destination: &Path,
    wrapping_key: &AuthorizationKey,
    replacement_key: Zeroizing<[u8; 32]>,
    (source_purpose, destination_purpose): (Purpose, Purpose),
) -> Result<String, &'static str> {
    let expected = parse_hex::<32>(expected_hash).ok_or("invalid_startup_credentials_hash")?;
    let binding = deployment_binding(deployment_id)?;
    validate_wrapping_key(wrapping_key)?;
    if bool::from(replacement_key.as_ref().ct_eq(&[0; 32])) {
        return Err("startup_credentials_key_invalid");
    }
    if wrapping_key.matches_key(&replacement_key) {
        return Err(match (source_purpose, destination_purpose) {
            (Purpose::Startup, Purpose::Startup) | (Purpose::Recovery, Purpose::Recovery) => {
                "startup_credentials_key_unchanged"
            }
            _ => "startup_credentials_key_reuse",
        });
    }
    let source = Target::open(source, Role::StartupCredentials)?;
    let destination = Target::open(destination, Role::StartupCredentials)?;
    source.require_separate_directory(&destination.directory)?;
    source.lock()?;
    destination.lock()?;
    let plaintext = read(&source, &expected, wrapping_key, &binding, source_purpose)?;
    let replacement_key = AuthorizationKey::new(replacement_key);
    let authorization_key: &[u8; 32] = plaintext[AUTHORIZATION_KEY]
        .try_into()
        .map_err(|_| "invalid_startup_credentials")?;
    if replacement_key.matches_key(authorization_key) {
        return Err("startup_credentials_key_reuse");
    }
    if plaintext[STORAGE_TAG] == 1 {
        let storage_root: &[u8; 32] = plaintext[STORAGE_ROOT]
            .try_into()
            .map_err(|_| "invalid_startup_credentials")?;
        if replacement_key.matches_key(storage_root) {
            return Err("startup_credentials_key_reuse");
        }
    }
    retain(
        &destination,
        &replacement_key,
        &binding,
        plaintext,
        destination_purpose,
    )
}

fn read(
    target: &Target,
    expected_hash: &[u8; 32],
    wrapping_key: &AuthorizationKey,
    binding: &[u8; 32],
    purpose: Purpose,
) -> Result<Zeroizing<[u8; PLAINTEXT_BYTES]>, &'static str> {
    let (_, ciphertext) = read_ciphertext(target, expected_hash)?;
    open(&ciphertext, wrapping_key, binding, purpose)
}

fn read_ciphertext(
    target: &Target,
    expected_hash: &[u8; 32],
) -> Result<(File, String), &'static str> {
    let (file, ciphertext) = target.read()?;
    // An independently retained hash selects the whole handoff before any
    // authentication or parsing. Never discover a usable expectation from it.
    if credentials_hash(&ciphertext) != *expected_hash {
        return Err("startup_credentials_mismatch");
    }
    Ok((file, ciphertext))
}

fn retain(
    target: &Target,
    wrapping_key: &AuthorizationKey,
    binding: &[u8; 32],
    mut plaintext: Zeroizing<[u8; PLAINTEXT_BYTES]>,
    purpose: Purpose,
) -> Result<String, &'static str> {
    if target.exists()? {
        let (file, ciphertext) = target.read()?;
        let installed = open(&ciphertext, wrapping_key, binding, purpose)?;
        if !bool::from(plaintext.as_ref().ct_eq(installed.as_ref())) {
            return Err("startup_credentials_exists");
        }
        target
            .synchronize(&file)
            .map_err(|_| "startup_credentials_unknown")?;
        return Ok(encode_hex(&credentials_hash(&ciphertext)));
    }
    let mut envelope = [0; ENVELOPE_BYTES];
    wrapping_key
        .seal_payload(purpose.domain(), binding, &mut *plaintext, &mut envelope)
        .map_err(|_| "startup_credentials_encryption_failed")?;
    let ciphertext = encode_hex(&envelope);
    target.create(ciphertext.as_bytes())?;
    Ok(encode_hex(&credentials_hash(&ciphertext)))
}

fn open(
    ciphertext: &str,
    wrapping_key: &AuthorizationKey,
    binding: &[u8; 32],
    purpose: Purpose,
) -> Result<Zeroizing<[u8; PLAINTEXT_BYTES]>, &'static str> {
    validate_wrapping_key(wrapping_key)?;
    let envelope: [u8; ENVELOPE_BYTES] =
        parse_hex(ciphertext).ok_or("invalid_startup_credentials")?;
    let mut opened = Zeroizing::new([0; PLAINTEXT_BYTES + 16]);
    let authenticated = wrapping_key
        .open_payload(purpose.domain(), binding, &envelope, &mut *opened)
        .map_err(|_| "startup_credentials_integrity")?;
    if authenticated.len() != PLAINTEXT_BYTES
        || authenticated[0] != 1
        || authenticated[STATE_ID] == [0; 16]
        || authenticated[PADDING].iter().any(|byte| *byte != 0)
        || !matches!(authenticated[STORAGE_TAG], 0 | 1)
        || (authenticated[STORAGE_TAG] == 0
            && authenticated[STORAGE_REFERENCE.start..STORAGE_ROOT.end]
                .iter()
                .any(|byte| *byte != 0))
    {
        return Err("invalid_startup_credentials");
    }
    let authorization_key: &[u8; 32] = authenticated[AUTHORIZATION_KEY]
        .try_into()
        .map_err(|_| "invalid_startup_credentials")?;
    if bool::from(authorization_key.ct_eq(&[0; 32])) {
        return Err("startup_credentials_key_invalid");
    }
    if wrapping_key.matches_key(authorization_key) {
        return Err("startup_credentials_key_reuse");
    }
    if authenticated[STORAGE_TAG] == 1 {
        if authenticated[STORAGE_REFERENCE] == [0; 32] || authenticated[STORAGE_ROOT] == [0; 32] {
            return Err("invalid_startup_credentials_storage");
        }
        let storage_root: &[u8; 32] = authenticated[STORAGE_ROOT]
            .try_into()
            .map_err(|_| "invalid_startup_credentials")?;
        if wrapping_key.matches_key(storage_root)
            || bool::from(authorization_key.ct_eq(storage_root))
        {
            return Err("startup_credentials_key_reuse");
        }
    }
    let mut plaintext = Zeroizing::new([0; PLAINTEXT_BYTES]);
    plaintext.copy_from_slice(authenticated);
    Ok(plaintext)
}

#[cfg(test)]
mod tests;
