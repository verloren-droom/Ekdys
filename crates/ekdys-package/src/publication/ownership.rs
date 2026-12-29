//! Catalog selection is a separate commit. Keep a durable record of objects
//! created by this publication, without holding a handle or a path per pack.
use super::{PENDING_MANIFEST, publication_error};
use crate::{
    INSTALL_RECEIPT_FILE, PLUGIN_MANIFEST_FILE, RESOURCE_INDEX,
    files::Directory,
    payload::{CHUNK, check_space, temporary_file},
    resources::{Layout, is_pack},
};
use ekdys_core::{
    Manifest, PluginEntry,
    encoding::{encode_hex, parse_hex},
};
use ekdys_private::files::{file_identity, open_public};
use std::{
    fs::{self, File},
    io::{self, BufReader, Read, Seek, Write},
    path::Path,
};

pub(super) const CLEANUP: &str = "package_publication_cleanup_failed";
const NAME: usize = 32;
pub(super) type Id = [u8; 32];
const HEADER: usize = 3 * size_of::<Id>();
const RECORD: usize = NAME + size_of::<Id>();

pub(super) fn identity(file: &File) -> io::Result<Id> {
    let (volume, index) = file_identity(file)?;
    // Birth time, where available, distinguishes reused inode/file numbers.
    let created = file
        .metadata()?
        .created()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_nanos());
    let mut id = [0; 32];
    id[..8].copy_from_slice(&volume.to_le_bytes());
    id[8..16].copy_from_slice(&index.to_le_bytes());
    id[16..].copy_from_slice(&created.to_le_bytes());
    Ok(id)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Installation {
    digest: Id,
    directory: Id,
    record: Id,
}

pub(super) struct Tracking<'a> {
    pub records: &'a Path,
    pub created: &'a mut Option<Installation>,
}

#[derive(Default)]
pub(super) struct Created {
    // Small exports need no journal. When streaming records only the file
    // whose record failed to write needs an in-memory fallback.
    local: Vec<(String, Id)>,
    journal: Option<File>,
    temporary: Option<File>,
}

impl Created {
    pub(super) fn bytes(layout: Layout) -> Result<usize, &'static str> {
        // Script, receipt and manifest are present even without resources.
        let count = 3 + layout.pack_count() + usize::from(layout.total() > 0);
        count
            .checked_mul(RECORD)
            .and_then(|n| HEADER.checked_add(n))
            .ok_or("package_length_invalid")
    }

    pub(super) fn start(
        &mut self,
        plan: &mut super::Plan<'_>,
        directory: &File,
    ) -> Result<(), &'static str> {
        if let Some(tracking) = &mut plan.tracking {
            self.journal = Some(tracking.start(directory, *plan.package.sha256())?);
        } else {
            self.prepare_export(Self::bytes(plan.package.resources.layout)? - HEADER)?;
        }
        Ok(())
    }

    fn prepare_export(&mut self, bytes: usize) -> Result<(), &'static str> {
        if bytes > CHUNK {
            let file = temporary_file().map_err(publication_error)?;
            check_space(&file, bytes)?;
            self.temporary = Some(file);
        }
        Ok(())
    }

    pub(super) fn record(&mut self, name: String, file: &File) -> Result<(), &'static str> {
        let id = identity(file).map_err(publication_error)?;
        let durable = self.journal.is_some();
        if let Some(journal) = self.journal.as_mut().or(self.temporary.as_mut()) {
            let mut record = [0; RECORD];
            record[..NAME]
                .get_mut(..name.len())
                .ok_or(CLEANUP)?
                .copy_from_slice(name.as_bytes());
            record[NAME..].copy_from_slice(&id);
            if let Err(error) = journal
                .write_all(&record)
                .and_then(|()| if durable { journal.sync_data() } else { Ok(()) })
            {
                self.local.push((name, id));
                return Err(publication_error(error));
            }
        } else {
            self.local.push((name, id));
        }
        Ok(())
    }

    pub(super) fn cleanup(
        &mut self,
        directory: &File,
        remove_directory: impl FnOnce() -> bool,
    ) -> bool {
        let mut clean = true;
        for (name, id) in self.local.iter().rev() {
            clean &= super::remove_member(directory, name, id);
        }
        if let Some(mut file) = self.temporary.take() {
            let Ok(bytes) = file.stream_position() else {
                return false;
            };
            clean &= file.rewind().is_ok()
                && remove_recorded(directory, &mut BufReader::new(file), bytes).is_ok();
        }
        // The durable journal owner reclaims the recorded files and directory.
        clean && (self.journal.is_some() || remove_directory())
    }
}

impl Tracking<'_> {
    pub(super) fn start(&mut self, directory: &File, digest: Id) -> Result<File, &'static str> {
        let parent = Directory::open_private(self.records)?;
        let owner = identity(directory).map_err(publication_error)?;
        let name = encode_hex(&digest);
        #[cfg(unix)]
        let file = super::unix::create_record(&parent.file, &name);
        #[cfg(windows)]
        let file = ekdys_private::files::PrivateSecurity::current_user()
            .and_then(|security| security.create_publication_file(&self.records.join(&name)));
        let mut file = file.map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => "package_destination_exists",
            _ => publication_error(error),
        })?;
        let mut prepare = || {
            let record = identity(&file)?;
            file.write_all(&digest)?;
            file.write_all(&owner)?;
            file.write_all(&record)?;
            file.sync_all()?;
            #[cfg(unix)]
            parent.file.sync_all()?;
            #[cfg(windows)]
            let _ = &parent;
            Ok::<_, io::Error>(Installation {
                digest,
                directory: owner,
                record,
            })
        };
        match prepare() {
            Ok(installation) => {
                *self.created = Some(installation);
                Ok(file)
            }
            Err(error) => {
                #[cfg(windows)]
                let removed = ekdys_private::files::delete_owned(&file);
                #[cfg(unix)]
                let removed = super::unix::unlink_file(&parent.file, &name, &file);
                Err(if removed {
                    publication_error(error)
                } else {
                    CLEANUP
                })
            }
        }
    }
}

fn require_id(file: &File, expected: &Id) -> Result<(), &'static str> {
    (identity(file).map_err(|_| CLEANUP)? == *expected)
        .then_some(())
        .ok_or(CLEANUP)
}

fn read_member<'a>(
    reader: &mut impl Read,
    record: &'a mut [u8; RECORD],
) -> Result<(&'a str, Id), &'static str> {
    reader.read_exact(record).map_err(|_| CLEANUP)?;
    let name = std::str::from_utf8(&record[..NAME])
        .map_err(|_| CLEANUP)?
        .trim_end_matches('\0');
    let id = record[NAME..].try_into().expect("fixed identity");
    Ok((name, id))
}

fn remove_recorded(
    directory: &File,
    reader: &mut impl Read,
    bytes: u64,
) -> Result<(), &'static str> {
    let mut clean = true;
    // A partial final record cannot authorize deleting the file.
    for _ in 0..bytes / RECORD as u64 {
        let mut record = [0; RECORD];
        let (name, id) = read_member(reader, &mut record)?;
        if !matches!(
            name,
            INSTALL_RECEIPT_FILE | PENDING_MANIFEST | RESOURCE_INDEX
        ) && PluginEntry::from_filename(name).is_none()
            && !is_pack(name)
        {
            return Err(CLEANUP);
        }
        clean &= super::remove_member(directory, name, &id);
        if name == PENDING_MANIFEST {
            clean &= super::remove_member(directory, PLUGIN_MANIFEST_FILE, &id);
        }
    }
    if !clean {
        return Err(CLEANUP);
    }
    Ok(())
}

impl Installation {
    fn read(records: &Path, digest: &str) -> Result<(Self, BufReader<File>, u64), &'static str> {
        let digest_bytes = parse_hex::<32>(digest).ok_or(CLEANUP)?;
        let (file, metadata) = open_public(&records.join(digest)).map_err(|_| CLEANUP)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.uid() != nix::unistd::geteuid().as_raw()
                || metadata.nlink() != 1
                || metadata.mode() & 0o077 != 0
            {
                return Err(CLEANUP);
            }
        }
        #[cfg(windows)]
        if !ekdys_private::files::has_private_access(&file)
            || !ekdys_private::files::has_single_link(&file)
        {
            return Err(CLEANUP);
        }
        let mut reader = BufReader::new(file);
        let mut owner = Self {
            digest: [0; 32],
            directory: [0; 32],
            record: [0; 32],
        };
        for bytes in [&mut owner.digest, &mut owner.directory, &mut owner.record] {
            reader.read_exact(bytes).map_err(|_| CLEANUP)?;
        }
        if owner.digest != digest_bytes {
            return Err(CLEANUP);
        }
        require_id(reader.get_ref(), &owner.record)?;
        let bytes = metadata.len().checked_sub(HEADER as u64).ok_or(CLEANUP)?;
        Ok((owner, reader, bytes))
    }

    /// Before revocation, bind the selected version to its original directory
    /// and the exact journal which will authorize its retirement.
    pub fn selected(
        packages: &Path,
        records: &Path,
        digest: &str,
        manifest: &Manifest,
    ) -> Result<Self, &'static str> {
        let _records = Directory::open_private(records)?;
        let (owner, mut reader, bytes) = Self::read(records, digest)?;
        let layout = Layout::for_manifest(manifest)?;
        if bytes != (Created::bytes(layout)? - HEADER) as u64 {
            return Err(CLEANUP);
        }
        let directory = Directory::open_private(&packages.join(digest))?;
        require_id(&directory.file, &owner.directory)?;
        let mut record = [0; RECORD];
        for (expected, _) in super::members(manifest.main, layout) {
            let (name, _) = read_member(&mut reader, &mut record)?;
            if name != expected {
                return Err(CLEANUP);
            }
        }
        Ok(owner)
    }

    /// The catalog writer checks the unselected digest and takes its workspace
    /// lease before recovery. A missing directory means only the record remains.
    pub fn recover(packages: &Path, records: &Path, digest: &str) -> Result<(), &'static str> {
        Self::remove(packages, records, digest, None)
    }

    pub fn reclaim(self, packages: &Path, records: &Path) -> Result<(), &'static str> {
        Self::remove(packages, records, &encode_hex(&self.digest), Some(self))
    }

    fn remove(
        packages: &Path,
        records: &Path,
        digest: &str,
        expected: Option<Self>,
    ) -> Result<(), &'static str> {
        let record_root = Directory::open_private(records)?;
        let (owner, mut reader, bytes) = Self::read(records, digest)?;
        if expected.is_some_and(|selected| selected != owner) {
            return Err(CLEANUP);
        }
        let package_root = Directory::open_private(packages)?;
        let path = packages.join(digest);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Ok(meta) if meta.is_dir() => {
                #[cfg(unix)]
                let directory = Directory::open_private(&path)?.file;
                #[cfg(windows)]
                let directory = super::windows::retirement_directory(&path)?;
                require_id(&directory, &owner.directory)?;
                remove_recorded(&directory, &mut reader, bytes)?;
                #[cfg(unix)]
                if !super::unix::remove_directory(&package_root.file, digest.as_ref(), &directory) {
                    return Err(CLEANUP);
                }
                #[cfg(windows)]
                if !ekdys_private::files::delete_owned(&directory) {
                    return Err(CLEANUP);
                }
            }
            _ => return Err(CLEANUP),
        }
        drop(package_root);
        drop(reader);
        if !super::remove_member(&record_root.file, digest, &owner.record) {
            return Err(CLEANUP);
        }
        #[cfg(unix)]
        record_root.file.sync_all().map_err(|_| CLEANUP)?;
        Ok(())
    }
}

#[cfg(all(test, unix))]
#[test]
fn large_export_rolls_back_only_its_own_files_from_one_private_stream() {
    use crate::tests::TestPackage;
    let fixture = TestPackage::new();
    let directory = File::open(&fixture.0).unwrap();
    for bytes in [CHUNK, CHUNK + RECORD] {
        let mut created = Created::default();
        created.prepare_export(bytes).unwrap();
        assert_eq!(created.temporary.is_some(), bytes > CHUNK);
        for name in ["resources-0.bin", "resources-1.bin"] {
            let path = fixture.0.join(name);
            created
                .record(name.into(), &File::create_new(&path).unwrap())
                .unwrap();
        }
        if let Some(file) = &mut created.temporary {
            assert!(created.local.is_empty());
            // An interrupted write cannot grant ownership of another file.
            file.write_all(b"plugin.js").unwrap();
        }
        let first = fixture.0.join("resources-0.bin");
        fs::rename(&first, fixture.0.join("retained")).unwrap();
        fs::write(&first, b"other").unwrap();
        assert!(!created.cleanup(&directory, || panic!("directory is not empty")));
        assert_eq!(fs::read(&first).unwrap(), b"other");
        assert!(!fixture.0.join("resources-1.bin").exists());
        assert!(fixture.0.join("plugin.js").exists());
        fs::remove_file(&first).unwrap();
    }
}
