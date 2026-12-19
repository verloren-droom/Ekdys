//! Account identity, verification and local administrator sessions, independent of Host grants.
//! The account owner authenticates one independently selected encrypted record.
//! Credential changes retain its identity; recovery requires an external signer.
use crate::{
    encoding::{encode_hex, parse_hex},
    private_file::{Role, Target},
};
use ekdys_private::envelope::ConfidentialKey;
use ring::{
    digest::{SHA256, digest},
    rand::{SecureRandom, SystemRandom},
    signature::{ED25519, UnparsedPublicKey},
};
use serde::Serialize;
use std::{fs::File, io::Write, path::Path};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub mod announcements;
mod change;
mod current;
mod presence;
mod remote;
pub use current::AdministratorOwner;
pub mod mail;
mod page;
mod password;
pub mod registration;
mod resume;
mod session;
pub mod users;
pub mod verification;
pub use change::{AdministratorChange, PreparedAdministratorChange};
pub use session::{
    ADMINISTRATOR_SESSION_COMMANDS, ADMINISTRATOR_SESSION_TTL, AdministratorSession,
};

const DOMAIN: &[u8] = b"Ekdys administrator account\0\x01";
const ENROLLMENT_DOMAIN: &[u8] = b"Ekdys administrator recovery enrollment\0\x01";
const PLAINTEXT_BYTES: usize = 128;
const ENVELOPE_BYTES: usize = 32 + PLAINTEXT_BYTES + 16;
pub(crate) const CIPHERTEXT_CHARS: usize = ENVELOPE_BYTES * 2;
const ID: std::ops::Range<usize> = 2..18;
const SALT: std::ops::Range<usize> = 18..50;
const VERIFIER: std::ops::Range<usize> = 50..82;
const RECOVERY: std::ops::Range<usize> = 82..114;
const REVISION: std::ops::Range<usize> = 114..122;
const PADDING: std::ops::Range<usize> = 122..PLAINTEXT_BYTES;

/// Independent externally supplied account root; no cloning, formatting or getter.
pub struct AccountKey(ConfidentialKey);
impl AccountKey {
    pub fn new(bytes: Zeroizing<[u8; 32]>) -> Result<Self, &'static str> {
        let key = ConfidentialKey::new(bytes);
        if key.matches_key(&[0; 32]) {
            return Err("account_key_invalid");
        }
        Ok(Self(key))
    }
}

/// Public recovery authority, parsed before requesting secrets. Its private key
/// stays with an independently trusted signer, never with the account owner.
pub struct RecoveryKey([u8; 32]);
impl RecoveryKey {
    pub fn new(value: &str) -> Result<Self, &'static str> {
        let bytes = parse_hex(value).ok_or("account_recovery_key_invalid")?;
        if bytes == [0; 32] {
            return Err("account_recovery_key_invalid");
        }
        Ok(Self(bytes))
    }
}

/// Public identity and exact record selection, never a bearer proof.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Administrator {
    version: u8,
    name: &'static str,
    id: String,
    record_hash: String,
    credential_revision: u64,
}
impl Administrator {
    /// Public metadata only; callers must retain their own authenticated context.
    pub fn deliver(&self, mut output: impl Write) -> Result<(), &'static str> {
        let mut encoded = serde_json::to_vec(self).map_err(|_| "account_channel_io")?;
        encoded.push(b'\n');
        output
            .write_all(&encoded)
            .and_then(|()| output.flush())
            .map_err(|_| "account_channel_io")
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn record_hash(&self) -> &str {
        &self.record_hash
    }
}

/// Own the initial password until one explicit secret delivery or destruction.
/// Debug/Serialize and password getters are intentionally absent.
pub struct InitializedAdministrator {
    administrator: Administrator,
    password: Zeroizing<String>,
}
impl InitializedAdministrator {
    /// Consume the only password owner through a caller's trusted secret channel.
    /// A failed write cannot undo initialization; reconcile instead of replaying.
    pub fn deliver(self, output: impl Write) -> Result<Administrator, &'static str> {
        deliver_credentials(
            output,
            &self.administrator,
            Some(&self.password),
            None,
            None,
            None,
            "account_delivery_unknown",
        )?;
        Ok(self.administrator)
    }
}

fn deliver_credentials(
    mut output: impl Write,
    administrator: &Administrator,
    password: Option<&str>,
    previous_record_hash: Option<&str>,
    recovery_message: Option<&str>,
    replacement_recovery_public_key: Option<&str>,
    error: &'static str,
) -> Result<(), &'static str> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Delivery<'a> {
        #[serde(flatten)]
        administrator: &'a Administrator,
        password: Option<&'a str>,
        previous_record_hash: Option<&'a str>,
        recovery_message: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        replacement_recovery_public_key: Option<&'a str>,
    }
    let mut encoded = Zeroizing::new(Vec::with_capacity(768));
    serde_json::to_writer(
        &mut *encoded,
        &Delivery {
            administrator,
            password,
            previous_record_hash,
            recovery_message,
            replacement_recovery_public_key,
        },
    )
    .map_err(|_| error)?;
    encoded.push(b'\n');
    crate::current::files::check().map_err(|_| error)?;
    output
        .write_all(&encoded)
        .and_then(|()| output.flush())
        .map_err(|_| error)
}

/// Parse independent public expectations before requesting any secret material.
pub struct AdministratorPlan {
    deployment: [u8; 32],
    expected_hash: Option<[u8; 32]>,
}
impl AdministratorPlan {
    pub fn new(deployment: &str, expected_hash: Option<&str>) -> Result<Self, &'static str> {
        Ok(Self {
            deployment: parse_hex(deployment).ok_or("account_deployment_invalid")?,
            expected_hash: expected_hash
                .map(|value| parse_hex(value).ok_or("account_hash_invalid"))
                .transpose()?,
        })
    }

    /// Create-only publication with an external recovery authority's enrollment
    /// proof. `check` preserves the caller's original deadline/cancellation.
    pub fn initialize(
        &self,
        path: &Path,
        key: AccountKey,
        recovery: RecoveryKey,
        enrollment_proof: &[u8; 64],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<InitializedAdministrator, &'static str> {
        if self.expected_hash.is_some() {
            return Err("account_plan_invalid");
        }
        check()?;
        let mut enrollment = Vec::with_capacity(ENROLLMENT_DOMAIN.len() + 64);
        enrollment.extend_from_slice(ENROLLMENT_DOMAIN);
        enrollment.extend_from_slice(&self.deployment);
        enrollment.extend_from_slice(&recovery.0);
        UnparsedPublicKey::new(&ED25519, recovery.0)
            .verify(&enrollment, enrollment_proof)
            .map_err(|_| "account_recovery_unauthorized")?;
        let target = Target::open(path, Role::Accounts)?;
        target.lock()?;
        if target.exists()? {
            return Err("account_exists");
        }
        let mut plaintext = Zeroizing::new([0; PLAINTEXT_BYTES]);
        plaintext[0] = 1;
        plaintext[1] = 1;
        SystemRandom::new()
            .fill(&mut plaintext[ID])
            .map_err(|_| "account_random_failed")?;
        plaintext[RECOVERY].copy_from_slice(&recovery.0);
        plaintext[REVISION].copy_from_slice(&1u64.to_be_bytes());
        let password = replace_password(&mut *plaintext)?;
        check()?;
        let mut administrator = metadata(&*plaintext, String::new());
        let ciphertext = seal(&key, &self.deployment, &mut *plaintext)?;
        administrator.record_hash = record_hash(&ciphertext);
        check()?;
        // Candidate preparation includes filesystem synchronization. Recheck
        // the original control after it, before the create-only publication.
        target.create_checked(ciphertext.as_bytes(), check)?;
        if check().is_err() {
            return Err("account_delivery_unknown");
        }
        Ok(InitializedAdministrator {
            administrator,
            password,
        })
    }

    /// Authenticate before decoding the version, identity, KDF or recovery key.
    pub fn verify(
        &self,
        path: &Path,
        key: AccountKey,
        password: &str,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Administrator, &'static str> {
        validate_password(password)?;
        let loaded = self.load(path, &key, check)?;
        verify_password(&*loaded.plaintext, password, check)?;
        Ok(metadata(&*loaded.plaintext, encode_hex(&loaded.hash)))
    }

    fn load(
        &self,
        path: &Path,
        key: &AccountKey,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Loaded, &'static str> {
        let expected = self.expected_hash.ok_or("account_plan_invalid")?;
        check()?;
        let target = Target::open(path, Role::Accounts)?;
        target.lock()?;
        let (file, ciphertext) = target.read()?;
        if !hash_matches(&ciphertext, &expected) {
            return Err("account_hash_mismatch");
        }
        let envelope: [u8; ENVELOPE_BYTES] =
            parse_hex(&ciphertext).ok_or("account_invalid_record")?;
        let mut plaintext = Zeroizing::new([0; PLAINTEXT_BYTES + 16]);
        let bytes = key
            .0
            .open_payload(DOMAIN, &self.deployment, &envelope, &mut *plaintext)
            .map_err(|_| "account_integrity")?;
        if bytes[0] != 1
            || bytes[1] != 1
            || bytes[PADDING].iter().any(|byte| *byte != 0)
            || bytes[RECOVERY] == [0; 32]
            || revision(bytes) == 0
        {
            return Err("account_invalid_record");
        }
        check()?;
        Ok(Loaded {
            target,
            file,
            plaintext,
            hash: expected,
        })
    }
}

struct Loaded {
    target: Target,
    file: File,
    plaintext: Zeroizing<[u8; PLAINTEXT_BYTES + 16]>,
    hash: [u8; 32],
}

fn verify_password(
    plaintext: &[u8],
    password: &str,
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    check()?;
    let verified = password::verify(&plaintext[SALT], &plaintext[VERIFIER], password);
    check()?;
    verified.then_some(()).ok_or("account_unauthorized")
}

fn validate_password(password: &str) -> Result<(), &'static str> {
    if password.is_empty() || password.len() > 1024 {
        return Err("account_password_invalid");
    }
    Ok(())
}

fn replace_password(plaintext: &mut [u8]) -> Result<Zeroizing<String>, &'static str> {
    let (password, material) = password::generate()?;
    plaintext[SALT].copy_from_slice(&material[..32]);
    plaintext[VERIFIER].copy_from_slice(&material[32..]);
    Ok(password)
}

fn seal(
    key: &AccountKey,
    deployment: &[u8; 32],
    plaintext: &mut [u8],
) -> Result<String, &'static str> {
    let mut envelope = [0; ENVELOPE_BYTES];
    key.0
        .seal_payload(
            DOMAIN,
            deployment,
            &mut plaintext[..PLAINTEXT_BYTES],
            &mut envelope,
        )
        .map_err(|_| "account_encryption_failed")?;
    Ok(encode_hex(&envelope))
}

fn revision(plaintext: &[u8]) -> u64 {
    u64::from_be_bytes(
        plaintext[REVISION]
            .try_into()
            .expect("fixed account layout"),
    )
}
fn metadata(plaintext: &[u8], record_hash: String) -> Administrator {
    Administrator {
        version: 1,
        name: "admin",
        id: format!("user:{}", encode_hex(&plaintext[ID])),
        record_hash,
        credential_revision: revision(plaintext),
    }
}
fn hash_matches(ciphertext: &str, expected: &[u8; 32]) -> bool {
    bool::from(
        digest(&SHA256, ciphertext.as_bytes())
            .as_ref()
            .ct_eq(expected),
    )
}
fn record_hash(ciphertext: &str) -> String {
    encode_hex(digest(&SHA256, ciphertext.as_bytes()).as_ref())
}

#[cfg(test)]
mod tests;
