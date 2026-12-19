//! Bounded ordinary identities, activated only by the registration proof owner.
//! The caller retains independent current/candidate selections. This directory
//! grants no administrator role or Host capability; trusted assembly owns routes.
use super::{
    hash_matches,
    mail::{MailControl, valid_recipient},
    record_hash,
    verification::VerifiedRegistration,
};
use crate::{
    encoding::{encode_hex, parse_hex},
    private_file::{Role, Target},
};
use ekdys_core::encoding::{encode_user_id, parse_user_id};
use ekdys_private::envelope::ConfidentialKey;
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    fs::File,
    io::Write,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};
use zeroize::Zeroizing;

mod admin_devices;
pub mod authority;
pub(crate) mod budget;
mod client_approval;
mod connections;
mod current;
mod deletion;
pub use connections::{ConnectionSnapshot, Connections};
pub use deletion::DeletionStatus;
mod devices;
pub use admin_devices::PreparedUserDeviceChange;
pub use client_approval::ClientCertificateStatus;
mod email;
mod inspection;
#[cfg(any(feature = "sqlcipher", test))]
pub use inspection::ApplicationAccounts;
pub use inspection::UserInspection;
mod limits;
pub use limits::{PreparedUserLimits, UserLimits};
mod management;
pub(crate) mod media_history;
mod password;
mod permissions;
pub(crate) mod profile;
pub use media_history::PreparedMediaArchive;
#[cfg(feature = "media")]
pub use permissions::media::{MediaPermissionChange, PreparedMediaPermission, SharedMediaObject};
mod recovery;
mod remote;
mod rotation;
mod session;
pub use devices::{DeviceLogin, DeviceRegistration, PreparedDeviceChange};
pub use email::{EmailChange, PreparedEmailChange};
pub use management::{PreparedUserActivation, PreparedUserDirectory, PreparedUserDisablement};
pub use recovery::{PreparedUserRecovery, SelfRecovery};
pub use remote::{
    AccountData, DeviceChangePhase, PasswordChangePhase, PluginApplication, PluginSessionPolicy,
    email_workflow_rejected, password_workflow_rejected,
};
#[cfg(feature = "media")]
pub use remote::{MediaAccess, PluginMediaAccess, PluginMediaEndpoint, SharedMediaAccess};
pub use rotation::PreparedPasswordRotation;
pub use session::{UserIdentity, UserSession};

const DOMAIN: &[u8] = b"Ekdys ordinary account directory\0\x01";
pub(super) const CAPACITY: usize = 64;
const HEADER: usize = 88;
const ROW: usize = 672;
const DEVICES: usize = 8;
const USERS_END: usize = HEADER + CAPACITY * ROW;
const PLAINTEXT_BYTES: usize = USERS_END + permissions::CAPACITY * permissions::ROW;
const ENVELOPE_BYTES: usize = 32 + PLAINTEXT_BYTES + 16;
pub(crate) const CIPHERTEXT_CHARS: usize = ENVELOPE_BYTES * 2;
const DELETION_ROW_BYTES: usize = 17;
const DELETION_CAPACITY: usize = 4096;
pub(crate) const MAX_DIRECTORY_CIPHERTEXT_CHARS: usize =
    CIPHERTEXT_CHARS + 2 * DELETION_CAPACITY * DELETION_ROW_BYTES;

pub(crate) fn valid_directory_ciphertext_length(bytes: usize) -> bool {
    (CIPHERTEXT_CHARS..=MAX_DIRECTORY_CIPHERTEXT_CHARS).contains(&bytes)
        && (bytes - CIPHERTEXT_CHARS).is_multiple_of(2 * DELETION_ROW_BYTES)
}

/// Separate externally protected directory root. No Clone, Debug or raw getter.
pub struct UserDirectoryKey(Arc<ConfidentialKey>);
impl UserDirectoryKey {
    pub fn new(bytes: Zeroizing<[u8; 32]>) -> Result<Self, &'static str> {
        let key = ConfidentialKey::new(bytes);
        if key.matches_key(&[0; 32]) {
            return Err("user_directory_key_invalid");
        }
        Ok(Self(Arc::new(key)))
    }
}

/// Public selection only, never an authentication token or current authority.
pub struct DirectorySelection {
    record_hash: String,
    revision: u64,
}
impl DirectorySelection {
    pub fn record_hash(&self) -> &str {
        &self.record_hash
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

/// Activated ordinary identity with an optional generated credential.
pub struct ActivatedUser {
    id: String,
    selection: DirectorySelection,
    password: Option<Zeroizing<String>>,
}
impl ActivatedUser {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn role(&self) -> &'static str {
        "user"
    }
    pub fn selection(&self) -> &DirectorySelection {
        &self.selection
    }
    /// Consume the activation receipt through a trusted channel only.
    /// Output failure cannot undo activation. Reconcile the saved selections.
    pub fn deliver_credentials(self, mut output: impl Write) -> Result<(), &'static str> {
        write_credentials(
            &self.id,
            &self.selection,
            self.password.as_ref().map(|password| password.as_str()),
            &mut output,
        )
        .map_err(|()| "user_activation_unknown")
    }
}

// Shared secret encoding for activation and rotation; neither exposes a getter.
fn write_credentials(
    id: &str,
    selection: &DirectorySelection,
    password: Option<&str>,
    mut output: impl Write,
) -> Result<(), ()> {
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Delivery<'a> {
        id: &'a str,
        role: &'a str,
        record_hash: &'a str,
        revision: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        password: Option<&'a str>,
    }
    let mut encoded = Zeroizing::new(Vec::with_capacity(320));
    serde_json::to_writer(
        &mut *encoded,
        &Delivery {
            id,
            role: "user",
            record_hash: &selection.record_hash,
            revision: selection.revision,
            password,
        },
    )
    .map_err(|_| ())?;
    encoded.push(b'\n');
    output
        .write_all(&encoded)
        .and_then(|()| output.flush())
        .map_err(|_| ())
}

struct User {
    id: [u8; 16],
    email: Zeroizing<String>,
    enabled: bool,
    material: Zeroizing<[u8; 64]>,
    device_generation: u64,
    devices: Vec<Device>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Device {
    generation: u64,
    key: [u8; 32],
    kind: DeviceKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeviceKind {
    SigningKey,
    PendingCertificate,
    ApprovedCertificate,
}

impl Device {
    fn is_signing_key(&self) -> bool {
        self.kind == DeviceKind::SigningKey
    }

    fn signing_key(generation: u64, key: [u8; 32]) -> Self {
        Self {
            generation,
            key,
            kind: DeviceKind::SigningKey,
        }
    }
}
struct DirectoryHistory {
    directory_id: [u8; 32],
    archive_hash: [u8; 32],
    archived_millis: u64,
    deletions: std::collections::BTreeMap<[u8; 16], DeletionStatus>,
}
impl DirectoryHistory {
    fn new(directory_id: [u8; 32]) -> Self {
        Self {
            directory_id,
            archive_hash: [0; 32],
            archived_millis: 0,
            deletions: Default::default(),
        }
    }
}
struct Active {
    target: Target,
    source: File,
    key: UserDirectoryKey,
    deployment: [u8; 32],
    hash: [u8; 32],
    users: Vec<User>,
    permissions: Vec<permissions::Entry>,
    revision: u64,
    path: PathBuf,
    instance: Arc<()>,
    authority_instance: [u8; 32],
    history: DirectoryHistory,
    budget: budget::Budget,
    current_authority: Option<current::Binding>,
    announcements: Option<super::announcements::Announcements>,
    services: Option<remote::PublishedServices>,
    connections: Connections,
    presence: std::cell::RefCell<super::presence::Directory>,
    avatar_previews: std::cell::RefCell<profile::AvatarPreviews>,
    login_tickets: Vec<session::LoginTicket>,
}

/// One retained owner per selected directory. Retiring destroys all secrets and
/// releases the cooperative lease; reopening always needs independent inputs.
pub struct UserDirectory(Option<Active>);
impl UserDirectory {
    pub fn open_announcements(
        &mut self,
        path: &Path,
        key: Zeroizing<[u8; 32]>,
    ) -> Result<(), &'static str> {
        let active = self.0.as_mut().ok_or("user_directory_retired")?;
        active.announcements = Some(super::announcements::Announcements::open(
            path,
            &encode_hex(&active.deployment),
            key,
        )?);
        Ok(())
    }

    /// Retire this directory instance and observe normal-path lease release.
    pub fn close(mut self) -> Result<(), &'static str> {
        self.retire()
    }

    /// Release the write lease even when read-only consumers still hold a handle.
    pub fn retire(&mut self) -> Result<(), &'static str> {
        if let Some(active) = self.0.take() {
            active.target.release()?;
        }
        Ok(())
    }

    fn retire_on_failure<T>(&mut self, result: Result<T, &'static str>) -> Result<T, &'static str> {
        match result {
            Err(error) => match self.retire() {
                Ok(()) => Err(error),
                Err(_) if error.contains("unknown") => Err("account_unknown_cleanup_failed"),
                Err(_) => Err("account_cleanup_failed"),
            },
            success => success,
        }
    }
    /// Explicit initialization only; keep its candidate hash before committing.
    pub fn prepare_initialization<'c>(
        path: &Path,
        deployment: &str,
        key: UserDirectoryKey,
        control: &'c MailControl<'c>,
    ) -> Result<PreparedDirectory<'c>, &'static str> {
        check(control)?;
        let deployment = parse_hex(deployment).ok_or("user_directory_deployment_invalid")?;
        let target = Target::open(path, Role::UserDirectory)?;
        target.lock()?;
        if target.exists()? {
            return Err("account_exists");
        }
        let directory_id = authority::fresh_instance()?;
        budget::Budget::ensure_missing(path)?;
        let ciphertext = seal(
            &key,
            &deployment,
            &DirectoryHistory::new(directory_id),
            &[],
            &[],
            Edit::None,
            0,
        )?;
        check(control)?;
        let selection = DirectorySelection {
            record_hash: record_hash(&ciphertext),
            revision: 0,
        };
        Ok(PreparedDirectory {
            control,
            target,
            key,
            deployment,
            directory_id,
            ciphertext,
            selection,
            path: path.to_path_buf(),
        })
    }

    pub fn open(
        path: &Path,
        deployment: &str,
        expected_hash: &str,
        key: UserDirectoryKey,
        control: &MailControl<'_>,
    ) -> Result<Self, &'static str> {
        Self::open_checked(
            path,
            deployment,
            expected_hash,
            key,
            control,
            false,
            &|_, _| Ok(()),
        )
    }

    fn open_checked(
        path: &Path,
        deployment: &str,
        expected_hash: &str,
        key: UserDirectoryKey,
        control: &MailControl<'_>,
        finish_initialization: bool,
        authority: &impl Fn(&Target, &[u8; 32]) -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        check(control)?;
        let deployment = parse_hex(deployment).ok_or("user_directory_deployment_invalid")?;
        let hash = parse_hex(expected_hash).ok_or("user_directory_hash_invalid")?;
        let target = Target::open(path, Role::UserDirectory)?;
        target.lock()?;
        let (source, ciphertext) = target.read()?;
        if !hash_matches(&ciphertext, &hash) {
            return Err("user_directory_hash_mismatch");
        }
        let DecodedDirectory {
            users,
            permissions,
            revision,
            history,
        } = decode_record(&ciphertext, &key, &deployment)?;
        let current = || {
            check_record(&target, &source, path, &hash, Role::UserDirectory, &|| {
                check(control)?;
                authority(&target, &deployment)
            })
        };
        current()?;
        let authority_instance = authority::fresh_instance()?;
        let budget = if finish_initialization {
            if revision != 0 || !users.is_empty() || !permissions.is_empty() {
                return Err("user_directory_not_initial");
            }
            budget::Budget::finish_initialization(
                path,
                &target,
                &key,
                &deployment,
                &history.directory_id,
                &current,
            )?
        } else {
            budget::Budget::open(path, &target, &key, &deployment, &history.directory_id)?
        };
        let mut owner = Self(Some(Active {
            target,
            source,
            key,
            deployment,
            hash,
            users,
            permissions,
            revision,
            path: path.to_path_buf(),
            instance: Arc::new(()),
            authority_instance,
            history,
            budget,
            current_authority: None,
            announcements: None,
            services: None,
            connections: Connections::default(),
            presence: Default::default(),
            avatar_previews: Default::default(),
            login_tickets: Vec::new(),
        }));
        let result = owner.active()?.current(&|| {
            authority(&owner.active()?.target, &deployment).and_then(|()| check(control))
        });
        owner.retire_on_failure(result).map_err(|error| {
            if finish_initialization {
                initialization_error(error)
            } else {
                error
            }
        })?;
        Ok(owner)
    }

    pub fn selection(&self) -> Result<DirectorySelection, &'static str> {
        let active = self.active()?;
        Ok(DirectorySelection {
            record_hash: encode_hex(&active.hash),
            revision: active.revision,
        })
    }

    /// Takes the only proof by value, even on rejection. Preparation writes no
    /// file. Persist the candidate selection before committing, never from disk.
    pub fn prepare_activation<'a, 'c>(
        &'a mut self,
        verified: VerifiedRegistration,
        control: &'c MailControl<'c>,
    ) -> Result<PreparedActivation<'a, 'c>, &'static str> {
        Ok(PreparedActivation {
            activation: self.prepare_registration(verified, control)?,
            control,
            owner: self,
        })
    }

    fn prepare_registration(
        &mut self,
        verified: VerifiedRegistration,
        control: &MailControl<'_>,
    ) -> Result<RegistrationActivation, &'static str> {
        self.prepare_registration_with_password(verified, None, control)
    }

    fn prepare_registration_with_password(
        &mut self,
        verified: VerifiedRegistration,
        chosen: Option<Zeroizing<String>>,
        control: &MailControl<'_>,
    ) -> Result<RegistrationActivation, &'static str> {
        self.require_current(control)?;
        let active = self.active()?;
        let email = verified
            .recipient(&active.deployment, control)
            .map_err(|_| "user_directory_proof_rejected")?;
        if active.users.iter().any(|user| user.email.as_str() == email) {
            return Err("user_directory_duplicate");
        }
        if active.users.len() >= CAPACITY {
            return Err("user_directory_full");
        }
        let revision = active
            .revision
            .checked_add(1)
            .ok_or("user_directory_exhausted")?;
        let mut id = [0; 16];
        SystemRandom::new()
            .fill(&mut id)
            .map_err(|_| "user_directory_random")?;
        if id == [0; 16]
            || active.users.iter().any(|user| user.id == id)
            || active.history.deletions.contains_key(&id)
        {
            return Err("user_directory_random");
        }
        let (password, material) = if let Some(chosen) = chosen {
            (None, super::password::derive(&chosen)?)
        } else {
            let (generated, material) = super::password::generate()?;
            (Some(generated), material)
        };
        let user = User {
            id,
            email: Zeroizing::new(email.into()),
            enabled: true,
            material,
            device_generation: 0,
            devices: Vec::new(),
        };
        let ciphertext = active.seal(Edit::Add(&user), revision)?;
        let candidate = ActivatedUser {
            id: encode_user_id(&id),
            selection: DirectorySelection {
                record_hash: record_hash(&ciphertext),
                revision,
            },
            password,
        };
        check(control)?;
        Ok(RegistrationActivation {
            instance: active.authority_instance,
            base_revision: active.revision,
            base_hash: active.hash,
            verified,
            user,
            ciphertext,
            candidate,
        })
    }

    fn active(&self) -> Result<&Active, &'static str> {
        self.0.as_ref().ok_or("user_directory_retired")
    }

    fn require_current(&mut self, control: &MailControl<'_>) -> Result<(), &'static str> {
        let result = self.active().and_then(|a| a.current(&|| check(control)));
        self.retire_on_failure(result)
    }

    // The only replacement path for activation, credentials and device changes.
    // Preserve the caller's proof/administrator checks around fsync and rename.
    fn publish(
        &mut self,
        ciphertext: &str,
        selection: &DirectorySelection,
        check: &dyn Fn(&Active) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let active = self.active()?;
        active.prepare_current(selection, &|| check(active))?;
        active
            .target
            .replace_checked(ciphertext.as_bytes(), &|| active.current(&|| check(active)))?;
        let (source, current) = active
            .path_target()
            .and_then(|target| target.read())
            .map_err(|_| "user_activation_unknown")?;
        if current != ciphertext || check(active).is_err() {
            return Err("user_activation_unknown");
        }
        active.complete_current(&|| check(active))?;
        let active = self.0.as_mut().expect("retained active owner");
        active.hash = parse_hex(&selection.record_hash).expect("own digest");
        active.source = source;
        active.revision = selection.revision;
        Ok(())
    }
}
fn identity(file: &File) -> Result<(u64, u64), &'static str> {
    let m = file.metadata().map_err(|_| "account_unavailable")?;
    Ok((m.dev(), m.ino()))
}
impl Active {
    fn require_administrator_target(
        &self,
        target: &Target,
        deployment: &[u8; 32],
    ) -> Result<(), &'static str> {
        if deployment != &self.deployment {
            return Err("user_directory_deployment_invalid");
        }
        self.target.require_separate_directory(&target.directory)
    }

    fn seal(&self, edit: Edit<'_>, revision: u64) -> Result<String, &'static str> {
        seal(
            &self.key,
            &self.deployment,
            &self.history,
            &self.users,
            &self.permissions,
            edit,
            revision,
        )
    }
    fn path_target(&self) -> Result<Target, &'static str> {
        // Reopen for identity/permissions only, never to learn freshness. This
        // owner retains the original lease; do not attempt a second lock.
        let target = Target::open(&self.path, Role::UserDirectory)?;
        if identity(&target.directory)? != identity(&self.target.directory)? {
            return Err("account_source_changed");
        }
        Ok(target)
    }
    fn current(&self, check: &dyn Fn() -> Result<(), &'static str>) -> Result<(), &'static str> {
        check_record(
            &self.target,
            &self.source,
            &self.path,
            &self.hash,
            Role::UserDirectory,
            check,
        )?;
        self.budget.current(check)?;
        self.check_authority(check)
    }
}

fn check_record(
    target: &Target,
    source: &File,
    path: &Path,
    hash: &[u8; 32],
    role: Role,
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    check()?;
    let (file, bytes) = target.read_reopened(path, role, |directory| {
        if identity(directory)? == identity(&target.directory)? {
            Ok(())
        } else {
            Err("account_source_changed")
        }
    })?;
    if identity(&file)? != identity(source)? || !hash_matches(&bytes, hash) {
        return Err("account_source_changed");
    }
    check()
}

pub struct PreparedDirectory<'c> {
    control: &'c MailControl<'c>,
    target: Target,
    key: UserDirectoryKey,
    deployment: [u8; 32],
    directory_id: [u8; 32],
    ciphertext: String,
    selection: DirectorySelection,
    path: PathBuf,
}
impl PreparedDirectory<'_> {
    pub fn selection(&self) -> &DirectorySelection {
        &self.selection
    }
    pub fn commit(self) -> Result<UserDirectory, &'static str> {
        self.commit_checked(&|| Ok(()))
    }

    fn commit_checked(
        self,
        authority: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<UserDirectory, &'static str> {
        let control = self.control;
        let current = || {
            check(control)?;
            authority()
        };
        current()?;
        self.target
            .create_checked(self.ciphertext.as_bytes(), &current)?;
        let (source, actual) = self.target.read().map_err(|_| "user_activation_unknown")?;
        if actual != self.ciphertext || check(control).is_err() || authority().is_err() {
            return Err("user_activation_unknown");
        }
        let budget = budget::Budget::create(
            &self.path,
            &self.target,
            &self.key,
            &self.deployment,
            &self.directory_id,
            &|| {
                check_record(
                    &self.target,
                    &source,
                    &self.path,
                    &parse_hex(&self.selection.record_hash).expect("own hash"),
                    Role::UserDirectory,
                    &current,
                )
            },
        )
        .map_err(initialization_error)?;
        Ok(UserDirectory(Some(Active {
            target: self.target,
            source,
            key: self.key,
            deployment: self.deployment,
            hash: parse_hex(&self.selection.record_hash).expect("own digest"),
            users: Vec::with_capacity(CAPACITY),
            permissions: Vec::new(),
            revision: 0,
            path: self.path,
            instance: Arc::new(()),
            authority_instance: authority::fresh_instance()
                .map_err(|_| "user_activation_unknown")?,
            history: DirectoryHistory::new(self.directory_id),
            budget,
            current_authority: None,
            announcements: None,
            services: None,
            connections: Connections::default(),
            presence: Default::default(),
            avatar_previews: Default::default(),
            login_tickets: Vec::new(),
        })))
    }
}

/// Exclusive borrow keeps one selected directory and one activation in flight.
/// Dropping this object releases the proof without publishing anything.
pub struct PreparedActivation<'a, 'c> {
    control: &'c MailControl<'c>,
    owner: &'a mut UserDirectory,
    activation: RegistrationActivation,
}
struct RegistrationActivation {
    instance: [u8; 32],
    base_revision: u64,
    base_hash: [u8; 32],
    verified: VerifiedRegistration,
    user: User,
    ciphertext: String,
    candidate: ActivatedUser,
}
impl PreparedActivation<'_, '_> {
    pub fn candidate(&self) -> &ActivatedUser {
        &self.activation.candidate
    }
    pub fn commit(self) -> Result<ActivatedUser, &'static str> {
        self.activation
            .commit(self.owner, self.control, &|| Ok(()), || {})
    }
}

impl RegistrationActivation {
    fn commit(
        self,
        owner: &mut UserDirectory,
        control: &MailControl<'_>,
        authority: &dyn Fn() -> Result<(), &'static str>,
        submitted: impl FnOnce(),
    ) -> Result<ActivatedUser, &'static str> {
        let active = owner.active()?;
        if self.instance != active.authority_instance
            || self.base_revision != active.revision
            || self.base_hash != active.hash
        {
            return Err("user_directory_candidate_stale");
        }
        let deployment = active.deployment;
        let result = (|| {
            let proof = || {
                authority()?;
                self.verified
                    .recipient(&deployment, control)
                    .map(|_| ())
                    .map_err(|_| "user_directory_proof_rejected")
            };
            proof()?;
            submitted();
            owner.publish(&self.ciphertext, &self.candidate.selection, &|_| proof())?;
            // The same proof is retained through publication, not replaced by
            // the copied address used to prepare the authenticated candidate.
            self.verified
                .into_recipient_for(&deployment, control)
                .map_err(|_| "user_activation_unknown")?;
            authority().map_err(|_| "user_activation_unknown")?;
            owner
                .0
                .as_mut()
                .expect("active owner")
                .users
                .push(self.user);
            Ok(self.candidate)
        })();
        owner.retire_on_failure(result)
    }
}

fn initialization_error(error: &'static str) -> &'static str {
    if error.contains("cleanup_failed") {
        "user_directory_initialization_unknown_cleanup_failed"
    } else {
        "user_directory_initialization_unknown"
    }
}

fn check(control: &MailControl<'_>) -> Result<(), &'static str> {
    control
        .check()
        .map_err(|_| "user_directory_cancelled_or_expired")
}

enum Edit<'a> {
    Archive {
        hash: &'a [u8; 32],
        millis: u64,
    },
    #[cfg(feature = "media")]
    Permission(&'a permissions::Entry),
    None,
    Add(&'a User),
    Disable(usize),
    BeginDeletion([u8; 16]),
    CompleteDeletion([u8; 16]),
    Devices {
        index: usize,
        generation: u64,
        devices: &'a [Device],
    },
    Password {
        index: usize,
        material: &'a [u8; 64],
    },
    Email {
        index: usize,
        email: &'a str,
        material: &'a [u8; 64],
    },
}

fn seal(
    key: &UserDirectoryKey,
    deployment: &[u8; 32],
    history: &DirectoryHistory,
    users: &[User],
    permissions: &[permissions::Entry],
    edit: Edit<'_>,
    revision: u64,
) -> Result<String, &'static str> {
    let extra = if let Edit::Add(user) = edit {
        Some(user)
    } else {
        None
    };
    let deleted = match edit {
        Edit::BeginDeletion(id) => Some(id),
        _ => None,
    };
    let count = users.len() + usize::from(extra.is_some()) - usize::from(deleted.is_some());
    let deletion_count = history.deletions.len() + usize::from(deleted.is_some());
    let mut plaintext = Zeroizing::new(vec![
        0;
        PLAINTEXT_BYTES + deletion_count * DELETION_ROW_BYTES
    ]);
    plaintext[0] = 1;
    plaintext[10] = permissions::encode_selected(
        permissions.iter().filter(|row| Some(row.user) != deleted),
        &mut plaintext[USERS_END..PLAINTEXT_BYTES],
    ) as u8;
    #[cfg(feature = "media")]
    if let Edit::Permission(entry) = &edit {
        plaintext[10] += 1;
        permissions::encode(
            std::slice::from_ref(*entry),
            &mut plaintext[USERS_END + permissions.len() * permissions::ROW..PLAINTEXT_BYTES],
        );
    }
    plaintext[16..48].copy_from_slice(&history.directory_id);
    let (archive_hash, archived_millis) = match edit {
        Edit::Archive { hash, millis } => {
            plaintext[10] = 0;
            plaintext[USERS_END..PLAINTEXT_BYTES].fill(0);
            (hash, millis)
        }
        _ => (&history.archive_hash, history.archived_millis),
    };
    plaintext[48..80].copy_from_slice(archive_hash);
    plaintext[80..88].copy_from_slice(&archived_millis.to_be_bytes());
    plaintext[1] = count as u8;
    plaintext[2..10].copy_from_slice(&revision.to_be_bytes());
    for (index, user) in users
        .iter()
        .chain(extra)
        .filter(|user| Some(user.id) != deleted)
        .enumerate()
    {
        let row = &mut plaintext[HEADER + index * ROW..HEADER + (index + 1) * ROW];
        row[..16].copy_from_slice(&user.id);
        let email = match &edit {
            Edit::Email {
                index: i, email, ..
            } if *i == index => *email,
            _ => &user.email,
        };
        row[16..18].copy_from_slice(&(email.len() as u16).to_be_bytes());
        row[18..18 + email.len()].copy_from_slice(email.as_bytes());
        row[272] = if user.enabled && !matches!(edit, Edit::Disable(i) if i == index) {
            1
        } else {
            2
        };
        row[273] = 1;
        let material = match &edit {
            Edit::Password { index: i, material }
            | Edit::Email {
                index: i, material, ..
            } if *i == index => *material,
            _ => &user.material,
        };
        row[274..338].copy_from_slice(material);
        let retained;
        let (generation, devices) = match &edit {
            Edit::Devices {
                index: i,
                generation,
                devices,
            } if *i == index => (*generation, *devices),
            Edit::Password { index: i, .. } | Edit::Email { index: i, .. } if *i == index => {
                (user.device_generation, &[][..])
            }
            Edit::Disable(i) if *i == index => {
                retained = user
                    .devices
                    .iter()
                    .copied()
                    .filter(Device::is_signing_key)
                    .collect::<Vec<_>>();
                (user.device_generation, retained.as_slice())
            }
            _ => (user.device_generation, user.devices.as_slice()),
        };
        row[338..346].copy_from_slice(&generation.to_be_bytes());
        row[346] = devices.len() as u8;
        let mut pending = 0;
        let mut approved = 0;
        for (index, (slot, device)) in row[352..]
            .as_chunks_mut::<40>()
            .0
            .iter_mut()
            .zip(devices)
            .enumerate()
        {
            match device.kind {
                DeviceKind::SigningKey => {}
                DeviceKind::PendingCertificate => pending |= 1 << index,
                DeviceKind::ApprovedCertificate => approved |= 1 << index,
            }
            slot[..8].copy_from_slice(&device.generation.to_be_bytes());
            slot[8..].copy_from_slice(&device.key);
        }
        row[347] = pending;
        row[348] = approved;
    }
    deletion::encode(&history.deletions, &edit, &mut plaintext[PLAINTEXT_BYTES..]);
    let mut envelope = vec![0; plaintext.len() + 48];
    key.0
        .seal_payload(DOMAIN, deployment, &mut plaintext, &mut envelope)
        .map_err(|_| "user_directory_encryption")?;
    Ok(encode_hex(&envelope))
}

struct DecodedDirectory {
    users: Vec<User>,
    permissions: Vec<permissions::Entry>,
    revision: u64,
    history: DirectoryHistory,
}

fn decode_record(
    ciphertext: &str,
    key: &UserDirectoryKey,
    deployment: &[u8; 32],
) -> Result<DecodedDirectory, &'static str> {
    if !valid_directory_ciphertext_length(ciphertext.len()) {
        return Err("user_directory_invalid");
    }
    let mut envelope = vec![0; ciphertext.len() / 2];
    ekdys_core::encoding::decode_hex(ciphertext, &mut envelope).ok_or("user_directory_invalid")?;
    let mut plaintext = Zeroizing::new(vec![0; envelope.len() - 32]);
    let authenticated = key
        .0
        .open_payload(DOMAIN, deployment, &envelope, &mut plaintext)
        .map_err(|_| "user_directory_authentication")?;
    decode(authenticated)
}

fn decode(plaintext: &[u8]) -> Result<DecodedDirectory, &'static str> {
    let invalid = "user_directory_invalid";
    let (plaintext, deletion_rows) = plaintext.split_at_checked(PLAINTEXT_BYTES).ok_or(invalid)?;
    if plaintext[0] != 1 {
        return Err(invalid);
    }
    let count = usize::from(plaintext[1]);
    let revision = u64::from_be_bytes(plaintext[2..10].try_into().map_err(|_| invalid)?);
    if count > CAPACITY
        || revision < count as u64
        || (count == 0 && deletion_rows.is_empty() && revision != 0)
        || plaintext[11..16].iter().any(|byte| *byte != 0)
        || plaintext[16..48] == [0; 32]
        || plaintext[HEADER + count * ROW..USERS_END]
            .iter()
            .any(|byte| *byte != 0)
    {
        return Err(invalid);
    }
    let mut users: Vec<User> = Vec::with_capacity(CAPACITY);
    for row in plaintext[HEADER..HEADER + count * ROW].as_chunks::<ROW>().0 {
        let id: [u8; 16] = row[..16].try_into().map_err(|_| invalid)?;
        let length = usize::from(u16::from_be_bytes(
            row[16..18].try_into().map_err(|_| invalid)?,
        ));
        if id == [0; 16]
            || length > 254
            || row[18 + length..272].iter().any(|byte| *byte != 0)
            || !matches!(row[272], 1 | 2)
            || row[273] != 1
            || row[349..352].iter().any(|b| *b != 0)
        {
            return Err(invalid);
        }
        let email = std::str::from_utf8(&row[18..18 + length]).map_err(|_| invalid)?;
        if !valid_recipient(email)
            || email
                .split_once('@')
                .is_none_or(|(_, domain)| domain.bytes().any(|b| b.is_ascii_uppercase()))
            || users
                .iter()
                .any(|user| user.id == id || user.email.as_str() == email)
        {
            return Err(invalid);
        }
        let device_generation = u64::from_be_bytes(row[338..346].try_into().map_err(|_| invalid)?);
        let count = usize::from(row[346]);
        if count > DEVICES || row[352 + count * 40..].iter().any(|b| *b != 0) {
            return Err(invalid);
        }
        let (pending, approved) = (row[347], row[348]);
        if pending & approved != 0
            || pending.count_ones() > 1
            || (u16::from(pending | approved) >> count) != 0
        {
            return Err(invalid);
        }
        let mut devices: Vec<Device> = Vec::with_capacity(count);
        for (index, slot) in row[352..352 + count * 40]
            .as_chunks::<40>()
            .0
            .iter()
            .enumerate()
        {
            let generation = u64::from_be_bytes(slot[..8].try_into().map_err(|_| invalid)?);
            let key = slot[8..].try_into().map_err(|_| invalid)?;
            if generation == 0
                || generation > device_generation
                || key == [0; 32]
                || devices
                    .iter()
                    .any(|d| d.generation == generation || d.key == key)
            {
                return Err(invalid);
            }
            let kind = if pending & (1 << index) != 0 {
                DeviceKind::PendingCertificate
            } else if approved & (1 << index) != 0 {
                if users.iter().flat_map(|user| &user.devices).any(|device| {
                    device.kind == DeviceKind::ApprovedCertificate && device.key == key
                }) {
                    return Err(invalid);
                }
                DeviceKind::ApprovedCertificate
            } else {
                DeviceKind::SigningKey
            };
            devices.push(Device {
                generation,
                key,
                kind,
            });
        }
        users.push(User {
            id,
            email: Zeroizing::new(email.into()),
            enabled: row[272] == 1,
            material: Zeroizing::new(row[274..338].try_into().map_err(|_| invalid)?),
            device_generation,
            devices,
        });
    }
    let permissions = permissions::decode(
        &plaintext[USERS_END..PLAINTEXT_BYTES],
        usize::from(plaintext[10]),
        revision,
        &|id| users.iter().any(|u| &u.id == id),
    )?;
    let history = DirectoryHistory {
        directory_id: plaintext[16..48].try_into().expect("fixed identity"),
        archive_hash: plaintext[48..80].try_into().expect("fixed digest"),
        archived_millis: u64::from_be_bytes(plaintext[80..88].try_into().expect("fixed time")),
        deletions: deletion::decode(deletion_rows, &users, revision)?,
    };
    if (history.archive_hash == [0; 32]) != (history.archived_millis == 0)
        || (history.archived_millis != 0 && revision < 2)
        || permissions
            .iter()
            .any(|e| e.issued < history.archived_millis)
    {
        return Err(invalid);
    }
    Ok(DecodedDirectory {
        users,
        permissions,
        revision,
        history,
    })
}

#[cfg(test)]
mod tests;
