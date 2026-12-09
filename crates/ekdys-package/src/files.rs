//! Bounded package reads against a held installation directory.

#[cfg(windows)]
use ekdys_private::files::{FILE_FLAG_OPEN_REPARSE_POINT, is_reparse_point};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::Read,
    path::Path,
};

pub(super) struct Directory {
    #[cfg(unix)]
    file: File,
    #[cfg(windows)]
    file: File,
    #[cfg(not(unix))]
    path: std::path::PathBuf,
}

#[cfg(windows)]
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
#[cfg(windows)]
const FILE_SHARE_READ_WRITE: u32 = 0x0000_0001 | 0x0000_0002;

impl Directory {
    pub(super) fn open(path: &Path) -> Result<Self, &'static str> {
        // Remove only ignorable trailing directory syntax before no-follow;
        // keep the OS meaning of empty paths, ancestor links and `..`.
        let path = path.components().as_path();
        let metadata = fs::symlink_metadata(path).map_err(|_| "package_unreadable")?;
        if !metadata.is_dir() {
            return Err("package_directory_rejected");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;

            let file = OpenOptions::new()
                .read(true)
                .custom_flags(
                    nix::libc::O_DIRECTORY
                        | nix::libc::O_NOFOLLOW
                        | nix::libc::O_NONBLOCK
                        | nix::libc::O_CLOEXEC,
                )
                .open(path)
                .map_err(|error| match error.raw_os_error() {
                    Some(nix::libc::ELOOP | nix::libc::ENOTDIR) => "package_directory_rejected",
                    _ => "package_unreadable",
                })?;
            if !file.metadata().map_err(|_| "package_unreadable")?.is_dir() {
                return Err("package_directory_rejected");
            }
            Ok(Self { file })
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            if is_reparse_point(&metadata) {
                return Err("package_directory_rejected");
            }
            // Hold the final directory open without delete sharing while reading
            // its fixed entries. The caller still owns ancestor path selection.
            let directory = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ_WRITE)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)
                .map_err(|_| "package_unreadable")?;
            let metadata = directory.metadata().map_err(|_| "package_unreadable")?;
            if !metadata.is_dir() || is_reparse_point(&metadata) {
                return Err("package_directory_rejected");
            }
            Ok(Self {
                file: directory,
                path: path.into(),
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            Ok(Self { path: path.into() })
        }
    }

    #[cfg(any(unix, windows))]
    pub(super) fn open_private(path: &Path) -> Result<Self, &'static str> {
        let directory = Self::open(path)?;
        directory.require_private()?;
        Ok(directory)
    }

    #[cfg(unix)]
    pub(super) fn require_private(&self) -> Result<(), &'static str> {
        use std::os::unix::fs::MetadataExt;

        let metadata = self.file.metadata().map_err(|_| "package_unreadable")?;
        if metadata.uid() != nix::unistd::geteuid().as_raw() || metadata.mode() & 0o077 != 0 {
            return Err("package_destination_private_required");
        }
        Ok(())
    }

    #[cfg(windows)]
    pub(super) fn require_private(&self) -> Result<(), &'static str> {
        ekdys_private::files::has_private_access(&self.file)
            .then_some(())
            .ok_or("package_destination_private_required")
    }

    pub(super) fn has_install_receipt(&self) -> Result<bool, &'static str> {
        #[cfg(unix)]
        let metadata = {
            use nix::{fcntl::AtFlags, sys::stat::fstatat};

            fstatat(
                &self.file,
                crate::INSTALL_RECEIPT_FILE,
                AtFlags::AT_SYMLINK_NOFOLLOW,
            )
            .map_err(std::io::Error::from)
        };
        #[cfg(not(unix))]
        let metadata = fs::symlink_metadata(self.path.join(crate::INSTALL_RECEIPT_FILE));

        match metadata {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err("package_receipt_invalid"),
        }
    }

    pub(super) fn read(&self, name: &str, max: usize) -> Result<String, &'static str> {
        let (file, metadata) = self.open_regular(name, max)?;
        read_text(&file, &metadata, max)
    }

    pub(super) fn read_bytes(&self, name: &str, max: usize) -> Result<Vec<u8>, &'static str> {
        let (file, metadata) = self.open_regular(name, max)?;
        read_bytes(&file, &metadata, max)
    }

    pub(super) fn open_regular(
        &self,
        name: &str,
        max: usize,
    ) -> Result<(File, Metadata), &'static str> {
        // Package readers open only fixed filenames relative to the held directory.
        if !matches!(
            name,
            crate::PLUGIN_MANIFEST_FILE
                | ekdys_core::PLUGIN_RESOURCES_FILE
                | crate::INSTALL_RECEIPT_FILE
        ) && ekdys_core::PluginEntry::from_filename(name).is_none()
        {
            return Err("package_file_rejected");
        }
        #[cfg(unix)]
        let file = {
            use nix::{
                fcntl::{AtFlags, OFlag, openat},
                sys::stat::{Mode, SFlag, fstatat},
            };

            let metadata = fstatat(&self.file, name, AtFlags::AT_SYMLINK_NOFOLLOW)
                .map_err(|_| "package_unreadable")?;
            if SFlag::from_bits_truncate(metadata.st_mode) & SFlag::S_IFMT != SFlag::S_IFREG
                || metadata.st_size < 0
                || metadata.st_size as u64 > max as u64
            {
                return Err("package_file_rejected");
            }
            File::from(
                openat(
                    &self.file,
                    name,
                    OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|error| {
                    if error == nix::errno::Errno::ELOOP {
                        "package_file_rejected"
                    } else {
                        "package_unreadable"
                    }
                })?,
            )
        };
        #[cfg(not(unix))]
        let file = {
            let path = self.path.join(name);
            let metadata = fs::symlink_metadata(&path).map_err(|_| "package_unreadable")?;
            #[cfg(windows)]
            if is_reparse_point(&metadata) {
                return Err("package_file_rejected");
            }
            if !metadata.is_file() || metadata.len() > max as u64 {
                return Err("package_file_rejected");
            }
            let mut options = OpenOptions::new();
            options.read(true);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
            }
            options.open(path).map_err(|_| "package_unreadable")?
        };
        let metadata = file.metadata().map_err(|_| "package_unreadable")?;
        #[cfg(windows)]
        if is_reparse_point(&metadata) {
            return Err("package_file_rejected");
        }
        if !metadata.is_file() || metadata.len() > max as u64 {
            return Err("package_file_rejected");
        }
        Ok((file, metadata))
    }
}

pub(super) fn read_text(
    file: &File,
    metadata: &Metadata,
    max: usize,
) -> Result<String, &'static str> {
    String::from_utf8(read_bytes(file, metadata, max)?).map_err(|_| "package_encoding")
}

fn read_bytes(file: &File, metadata: &Metadata, max: usize) -> Result<Vec<u8>, &'static str> {
    // Allocate from the opened object's checked length, not an earlier path
    // observation. A growing file still cannot cross the original limit + 1.
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "package_unreadable")?;
    if bytes.len() > max {
        return Err("package_file_rejected");
    }
    Ok(bytes)
}

#[cfg(any(unix, windows))]
pub(super) fn verify_resource_file(
    directory: &Directory,
    resources: &[ekdys_core::PluginResource],
    size: usize,
) -> Result<(), &'static str> {
    use std::io::{BufRead, BufReader, ErrorKind};

    let (file, _) = directory.open_regular(ekdys_core::PLUGIN_RESOURCES_FILE, size)?;
    let mut reader = BufReader::with_capacity(32 * 1024, file.take(size as u64 + 1));
    for resource in resources {
        let expected =
            ekdys_core::encoding::parse_hex::<32>(&resource.sha256).ok_or("invalid_manifest")?;
        let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
        let mut remaining = resource.bytes;
        while remaining != 0 {
            let bytes = reader.fill_buf().map_err(|_| "package_unreadable")?;
            if bytes.is_empty() {
                return Err("package_resources_missing");
            }
            let count = bytes.len().min(remaining);
            digest.update(&bytes[..count]);
            reader.consume(count);
            remaining -= count;
        }
        if digest.finish().as_ref() != expected {
            return Err("package_resource_mismatch");
        }
    }
    match reader.read_exact(&mut [0]) {
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => Ok(()),
        Err(_) => Err("package_unreadable"),
        Ok(()) => Err("package_file_rejected"),
    }
}

#[cfg(unix)]
pub(super) fn validate_installed_manifest(
    file: &File,
    metadata: &Metadata,
) -> Result<(), &'static str> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    const FAILED: &str = "package_manifest_protection_failed";
    if metadata.nlink() != 1 || metadata.uid() != nix::unistd::geteuid().as_raw() {
        return Err(FAILED);
    }
    if metadata.mode() & 0o7777 != 0o400 {
        file.set_permissions(fs::Permissions::from_mode(0o400))
            .and_then(|()| file.sync_all())
            .map_err(|_| FAILED)?;
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn validate_installed_manifest(
    file: &File,
    metadata: &Metadata,
) -> Result<(), &'static str> {
    use ekdys_private::files::{has_private_access, has_single_link};

    (metadata.permissions().readonly() && has_private_access(file) && has_single_link(file))
        .then_some(())
        .ok_or("package_manifest_protection_failed")
}

#[cfg(unix)]
pub(super) fn read_range(file: File, offset: u64, output: &mut [u8]) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(output, offset)
}

#[cfg(windows)]
pub(super) fn read_range(mut file: File, offset: u64, output: &mut [u8]) -> std::io::Result<()> {
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(output)
}
