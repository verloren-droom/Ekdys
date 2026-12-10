//! Fixed encrypted plugin records with Windows owner, ACL and reparse checks.

use super::{Library, MAX_STORAGE_FILE_BYTES, StorageKind};
use ekdys_core::encoding::parse_hex;
use ekdys_private::files::{
    PrivateSecurity, is_reparse_point, local_ntfs_path, open_directory, open_private_file,
    remove_private_file,
};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

const UNAVAILABLE: &str = "plugin_storage_unavailable";
const INVALID: &str = "plugin_storage_invalid";
const UNKNOWN: &str = "plugin_storage_clear_unknown";

impl Library {
    /// Inspect only fixed encrypted record names in the selected package scope.
    /// The caller holds that package's exclusive lease before requesting cleanup.
    pub(crate) fn plugin_storage(
        &self,
        digest: &str,
        clear: Option<StorageKind>,
    ) -> Result<(u64, u64), &'static str> {
        parse_hex::<32>(digest).ok_or("package_reference_invalid")?;
        let security = PrivateSecurity::current_user().map_err(|_| UNAVAILABLE)?;
        let root_path = self.selection.directory_path();
        let Some((storage, storage_path)) =
            private_child(self.selection.directory(), root_path, "storage", &security)?
        else {
            return Ok((0, 0));
        };
        let Some((_directory, directory_path)) =
            private_child(&storage, &storage_path, digest, &security)?
        else {
            return Ok((0, 0));
        };

        let mut data = record_bytes(&directory_path, StorageKind::Data.file(), &security)?;
        let mut cache = record_bytes(&directory_path, StorageKind::Cache.file(), &security)?;
        if let Some(kind) = clear {
            let selected = match kind {
                StorageKind::Data => &mut data,
                StorageKind::Cache => &mut cache,
            };
            if selected.is_some() {
                remove_private_file(&directory_path.join(kind.file()), &security)
                    .map_err(|_| UNKNOWN)?;
                *selected = None;
            }
        }
        Ok((data.unwrap_or(0), cache.unwrap_or(0)))
    }
}

fn private_child(
    parent: &File,
    parent_path: &Path,
    name: &str,
    security: &PrivateSecurity,
) -> Result<Option<(File, PathBuf)>, &'static str> {
    parent.metadata().map_err(|_| UNAVAILABLE)?;
    let path = parent_path.join(name);
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(UNAVAILABLE),
        Ok(metadata) if !metadata.is_dir() || is_reparse_point(&metadata) => {
            return Err(INVALID);
        }
        Ok(_) => {}
    }
    let directory = open_directory(&path, false).map_err(|error| {
        if error.kind() == io::ErrorKind::InvalidData {
            INVALID
        } else {
            UNAVAILABLE
        }
    })?;
    if !security.owns(&directory) {
        return Err(INVALID);
    }
    let directory_path = local_ntfs_path(&directory).map_err(|_| UNAVAILABLE)?;
    Ok(Some((directory, directory_path)))
}

fn record_bytes(
    directory: &Path,
    name: &str,
    security: &PrivateSecurity,
) -> Result<Option<u64>, &'static str> {
    let file = match open_private_file(&directory.join(name), security) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => return Err(INVALID),
        Err(_) => return Err(UNAVAILABLE),
    };
    let size = file.metadata().map_err(|_| UNAVAILABLE)?.len();
    (size <= MAX_STORAGE_FILE_BYTES)
        .then_some(size)
        .map(Some)
        .ok_or(INVALID)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::{SecureRandom, SystemRandom};
    use std::io::Write;

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let mut nonce = [0; 8];
            SystemRandom::new().fill(&mut nonce).unwrap();
            Self(std::env::temp_dir().join(format!(
                "ekdys-plugin-storage-{}",
                ekdys_core::encoding::encode_hex(&nonce)
            )))
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn windows_storage_counts_and_clears_only_the_selected_private_record() {
        let root = TestDirectory::new();
        let library = Library::open(&root.0).unwrap();
        let digest = "a".repeat(64);
        let other_digest = "b".repeat(64);
        let security = PrivateSecurity::current_user().unwrap();
        let storage_path = root.0.join("storage");
        security.create_directory(&storage_path).unwrap();
        security
            .create_directory(&storage_path.join(&digest))
            .unwrap();
        security
            .create_directory(&storage_path.join(&other_digest))
            .unwrap();
        write_private(
            &security,
            &storage_path.join(&digest).join("data.enc"),
            b"data",
        );
        write_private(
            &security,
            &storage_path.join(&digest).join("cache.enc"),
            b"cache",
        );
        write_private(
            &security,
            &storage_path.join(&other_digest).join("data.enc"),
            b"other",
        );

        assert_eq!(library.plugin_storage(&digest, None), Ok((4, 5)));
        assert_eq!(
            library.plugin_storage(&digest, Some(StorageKind::Data)),
            Ok((0, 5))
        );
        assert_eq!(library.plugin_storage(&digest, None), Ok((0, 5)));
        assert_eq!(library.plugin_storage(&other_digest, None), Ok((5, 0)));
        assert_eq!(library.plugin_storage(&"c".repeat(64), None), Ok((0, 0)));
        fs::hard_link(
            storage_path.join(&digest).join("cache.enc"),
            storage_path.join(&digest).join("data.enc"),
        )
        .unwrap();
        assert_eq!(
            library.plugin_storage(&digest, None),
            Err("plugin_storage_invalid")
        );
    }

    fn write_private(security: &PrivateSecurity, path: &Path, bytes: &[u8]) {
        let mut file = security.create_publication_file(path).unwrap();
        file.write_all(bytes).unwrap();
        file.sync_all().unwrap();
    }
}
