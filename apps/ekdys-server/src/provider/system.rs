//! One Linux TPM-only systemd credential, sealed and opened by a trusted tool.
//! Private anonymous process channels carry keys; only ciphertext reaches files.
//! The system backend, its custody policy and recovery remain deployment duties.

use std::{
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Instant,
};
#[cfg(any(target_os = "linux", test))]
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

mod write;
pub use write::{SystemCredentialReceipt, SystemCredentialWritePlan};

#[cfg(any(target_os = "linux", test))]
const SUPPLY_BYTES: usize = 96;
#[cfg(any(target_os = "linux", test))]
pub(crate) const MAX_ENCRYPTED_BYTES: u64 = 64 * 1024;

#[cfg(any(target_os = "linux", test))]
const TPM_PINNED_SRK: [u8; 16] = [
    0xd4, 0x06, 0x2d, 0xfb, 0x71, 0xad, 0x4c, 0x86, 0x80, 0x4b, 0x40, 0xef, 0x11, 0x80, 0xf1, 0xfc,
];

/// Independently selected helper, encrypted file and authenticated credential name.
/// Construction checks the helper's file type, without executing it or opening
/// the credential. Deployment protects the helper and ancestor directories.
pub struct SystemCredentialPlan {
    helper: PathBuf,
    encrypted: PathBuf,
    name: String,
}

/// One consumed supply: the caller seed and record master have separate owners.
pub struct ProviderKeys<'a> {
    caller_seed: Zeroizing<[u8; 32]>,
    master: Zeroizing<[u8; 32]>,
    selection: CurrentSelection<'a>,
}

/// The selected public record and the independently held source observation.
/// This token has no public constructor and does not retain a file or a key.
pub struct CurrentSelection<'a> {
    plan: &'a SystemCredentialPlan,
    record_hash: [u8; 32],
    fingerprint: [u8; 32],
}

impl CurrentSelection<'_> {
    pub fn record_hash(&self) -> &[u8; 32] {
        &self.record_hash
    }

    pub fn record_hash_hex(&self) -> String {
        crate::encoding::encode_hex(&self.record_hash)
    }

    /// Recheck the same private source before delivering any response bytes.
    /// The caller supervises its operation deadline; ordinary file I/O cannot
    /// be preempted. This observation cannot revoke an already delivered root.
    pub fn verify_current(&self) -> Result<(), &'static str> {
        #[cfg(target_os = "linux")]
        {
            verify_source(self.plan, &self.fingerprint)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (&self.plan, &self.fingerprint);
            Err("system_credentials_unsupported")
        }
    }
}

impl<'a> ProviderKeys<'a> {
    pub fn into_parts(
        self,
    ) -> (
        Zeroizing<[u8; 32]>,
        Zeroizing<[u8; 32]>,
        CurrentSelection<'a>,
    ) {
        (self.caller_seed, self.master, self.selection)
    }
}

#[cfg(any(target_os = "linux", test))]
struct DecodedKeys {
    caller_seed: Zeroizing<[u8; 32]>,
    master: Zeroizing<[u8; 32]>,
    selected_record_hash: [u8; 32],
}

#[cfg(any(target_os = "linux", test))]
impl DecodedKeys {
    fn from_frame(frame: &[u8]) -> Result<Self, &'static str> {
        validate_frame(frame)?;
        let caller = &frame[..32];
        let master = &frame[32..64];
        let selected_record_hash = &frame[64..];
        let mut caller_seed = Zeroizing::new([0; 32]);
        caller_seed.copy_from_slice(caller);
        let mut master_key = Zeroizing::new([0; 32]);
        master_key.copy_from_slice(master);
        Ok(Self {
            caller_seed,
            master: master_key,
            selected_record_hash: selected_record_hash
                .try_into()
                .map_err(|_| "invalid_system_credentials")?,
        })
    }
}

#[cfg(any(target_os = "linux", test))]
fn validate_frame(frame: &[u8]) -> Result<(), &'static str> {
    if frame.len() != SUPPLY_BYTES {
        return Err("invalid_system_credentials");
    }
    let caller = &frame[..32];
    let master = &frame[32..64];
    let selected_record_hash = &frame[64..];
    if bool::from(caller.ct_eq(&[0; 32]))
        || bool::from(master.ct_eq(&[0; 32]))
        || bool::from(caller.ct_eq(master))
        || bool::from(selected_record_hash.ct_eq(&[0; 32]))
        || bool::from(selected_record_hash.ct_eq(caller))
        || bool::from(selected_record_hash.ct_eq(master))
    {
        return Err("invalid_system_credentials");
    }
    Ok(())
}

fn validate_path(path: &Path) -> Result<(), &'static str> {
    let raw = path.as_os_str().as_bytes();
    if !path.is_absolute()
        || path.file_name().is_none()
        || raw.contains(&0)
        || raw.ends_with(b"/")
        || raw.ends_with(b"/.")
        || raw.ends_with(b"/..")
    {
        return Err("invalid_system_credentials_path");
    }
    Ok(())
}

impl SystemCredentialPlan {
    pub fn new(helper: &Path, encrypted: &Path, name: &str) -> Result<Self, &'static str> {
        for path in [helper, encrypted] {
            validate_path(path)?;
        }
        if name.is_empty()
            || name.len() > 255
            || matches!(name, "." | "..")
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
        {
            return Err("invalid_system_credentials_name");
        }
        if !helper.is_file() {
            return Err("invalid_system_credentials_path");
        }
        Ok(Self {
            helper: helper.to_owned(),
            encrypted: encrypted.to_owned(),
            name: name.to_owned(),
        })
    }

    /// Load once without interactive authentication, null-key credentials,
    /// fallback, cached keys or retries. Requires systemd-creds >= 259.
    /// Filesystem I/O and process creation/reaping are not hard real time.
    pub fn load(
        &self,
        deadline: Instant,
        cancelled: &AtomicBool,
    ) -> Result<ProviderKeys<'_>, &'static str> {
        #[cfg(target_os = "linux")]
        {
            self.load_once(deadline, cancelled)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (
                &self.helper,
                &self.encrypted,
                &self.name,
                deadline,
                cancelled,
            );
            Err("system_credentials_unsupported")
        }
    }

    #[cfg(any(target_os = "linux", test))]
    fn load_once(
        &self,
        deadline: Instant,
        cancelled: &AtomicBool,
    ) -> Result<ProviderKeys<'_>, &'static str> {
        process::check_control(deadline, cancelled)?;
        let encrypted = read_encrypted(&self.encrypted)?;
        validate_encryption(&encrypted)?;
        let fingerprint = ring::digest::digest(&ring::digest::SHA256, &encrypted);
        process::check_control(deadline, cancelled)?;
        let keys = process::load(self.decrypt_command(), &encrypted, deadline, cancelled)?;
        Ok(ProviderKeys {
            caller_seed: keys.caller_seed,
            master: keys.master,
            selection: CurrentSelection {
                plan: self,
                record_hash: keys.selected_record_hash,
                fingerprint: fingerprint
                    .as_ref()
                    .try_into()
                    .map_err(|_| "system_credentials_io")?,
            },
        })
    }

    #[cfg(any(target_os = "linux", test))]
    fn decrypt_command(&self) -> std::process::Command {
        let mut command = std::process::Command::new(&self.helper);
        command
            .args([
                "--no-ask-password",
                "--refuse-null",
                "--quiet",
                "--no-pager",
            ])
            .arg(format!("--name={}", self.name))
            .args(["decrypt", "-", "-"])
            .env_clear()
            .current_dir("/");
        command
    }
}

#[cfg(any(target_os = "linux", test))]
fn read_encrypted(path: &Path) -> Result<Vec<u8>, &'static str> {
    let current = crate::current::files::active()
        .map(|files| files.target(path, crate::private_file::Role::SystemCredentials))
        .transpose()?;
    let encrypted = read_selected_encrypted(path).inspect_err(|_| {
        if let Some(current) = &current {
            current.retire();
        }
    })?;
    if let Some(current) = current {
        current.verify(Some(&encrypted))?;
    }
    Ok(encrypted)
}

#[cfg(any(target_os = "linux", test))]
fn read_selected_encrypted(path: &Path) -> Result<Vec<u8>, &'static str> {
    use nix::{
        fcntl::{OFlag, openat},
        sys::stat::Mode,
    };
    use std::{
        fs::{File, OpenOptions},
        io::Read,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
    };

    let parent = path.parent().ok_or("invalid_system_credentials_path")?;
    let name = path.file_name().ok_or("invalid_system_credentials_path")?;
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(
            nix::libc::O_DIRECTORY
                | nix::libc::O_NOFOLLOW
                | nix::libc::O_NONBLOCK
                | nix::libc::O_CLOEXEC,
        )
        .open(parent)
        .map_err(source_error)?;
    let directory_metadata = directory
        .metadata()
        .map_err(|_| "system_credentials_unavailable")?;
    if !directory_metadata.is_dir()
        || directory_metadata.uid() != nix::unistd::geteuid().as_raw()
        || directory_metadata.mode() & 0o777 != 0o700
    {
        return Err("system_credentials_permissions");
    }
    let file = File::from(
        openat(
            &directory,
            name,
            OFlag::O_RDONLY | OFlag::O_NONBLOCK | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| source_error(std::io::Error::from_raw_os_error(error as i32)))?,
    );
    let metadata = file
        .metadata()
        .map_err(|_| "system_credentials_unavailable")?;
    if !metadata.is_file()
        || metadata.len() == 0
        || metadata.len() > MAX_ENCRYPTED_BYTES
        || metadata.nlink() != 1
    {
        return Err("invalid_system_credentials_file");
    }
    if metadata.uid() != nix::unistd::geteuid().as_raw() || metadata.mode() & 0o077 != 0 {
        return Err("system_credentials_permissions");
    }
    let mut encrypted = Vec::new();
    encrypted
        .try_reserve_exact(metadata.len() as usize + 1)
        .map_err(|_| "system_credentials_unavailable")?;
    file.take(MAX_ENCRYPTED_BYTES + 1)
        .read_to_end(&mut encrypted)
        .map_err(|_| "system_credentials_unavailable")?;
    if encrypted.is_empty() || encrypted.len() as u64 > MAX_ENCRYPTED_BYTES {
        return Err("invalid_system_credentials_file");
    }
    Ok(encrypted)
}

#[cfg(any(target_os = "linux", test))]
fn source_error(error: std::io::Error) -> &'static str {
    match error.kind() {
        std::io::ErrorKind::NotFound => "system_credentials_missing",
        std::io::ErrorKind::PermissionDenied => "system_credentials_permissions",
        _ if matches!(
            error.raw_os_error(),
            Some(nix::libc::ELOOP | nix::libc::ENOTDIR)
        ) =>
        {
            "invalid_system_credentials_path"
        }
        _ => "system_credentials_unavailable",
    }
}

#[cfg(any(target_os = "linux", test))]
fn verify_source(plan: &SystemCredentialPlan, expected: &[u8; 32]) -> Result<(), &'static str> {
    let encrypted = read_encrypted(&plan.encrypted)?;
    let fingerprint = ring::digest::digest(&ring::digest::SHA256, &encrypted);
    if !bool::from(fingerprint.as_ref().ct_eq(expected)) {
        return Err("system_credentials_changed");
    }
    Ok(())
}

#[cfg(any(target_os = "linux", test))]
fn validate_encryption(encrypted: &[u8]) -> Result<(), &'static str> {
    // Public format IDs from systemd v262.2 src/shared/creds-util.h. This
    // checks the TPM-only mode, never authenticates or decrypts the payload.
    // Keep --refuse-null too; all ciphertext validation stays with systemd.
    const TPM_ONLY: [[u8; 16]; 4] = [
        [
            0x0c, 0x7c, 0xc0, 0x7b, 0x11, 0x76, 0x45, 0x91, 0x9c, 0x4b, 0x0b, 0xea, 0x08, 0xbc,
            0x20, 0xfe,
        ],
        [
            0xfa, 0xf7, 0xeb, 0x93, 0x41, 0xe3, 0x41, 0x2c, 0xa1, 0xa4, 0x36, 0xf9, 0x5a, 0x29,
            0x36, 0x2f,
        ],
        TPM_PINNED_SRK,
        [
            0x5e, 0x2d, 0x5c, 0x76, 0x03, 0x72, 0x4e, 0xaf, 0x84, 0x3c, 0x6f, 0xb5, 0xf6, 0x40,
            0x98, 0xf5,
        ],
    ];
    if TPM_ONLY.contains(&decode_prefix::<16>(encrypted)?) {
        Ok(())
    } else {
        Err("system_credentials_encryption")
    }
}

#[cfg(any(target_os = "linux", test))]
fn decode_prefix<const N: usize>(encrypted: &[u8]) -> Result<[u8; N], &'static str> {
    let (mut bits, mut accumulator, mut size) = (0_u8, 0_u16, 0_usize);
    let mut prefix = [0; N];
    for byte in encrypted
        .iter()
        .copied()
        .filter(|byte| !byte.is_ascii_whitespace())
    {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("system_credentials_encryption"),
        };
        accumulator = (accumulator << 6) | u16::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            prefix[size] = (accumulator >> bits) as u8;
            size += 1;
            if size == prefix.len() {
                return Ok(prefix);
            }
            accumulator &= (1 << bits) - 1;
        }
    }
    Err("system_credentials_encryption")
}

#[cfg(any(target_os = "linux", test))]
mod process;

#[cfg(test)]
mod tests;
