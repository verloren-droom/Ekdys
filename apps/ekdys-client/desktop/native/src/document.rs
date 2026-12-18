//! Local documents selected by the trusted desktop picker.
use ekdys_core::encoding::encode_hex;
use ekdys_private::files::{file_identity, open_public};
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

#[cfg_attr(unix, path = "document/unix.rs")]
#[cfg_attr(windows, path = "document/windows.rs")]
mod platform;
use platform::publish;

pub const LIMIT: usize = 1024 * 1024;

pub struct Snapshot {
    pub bytes: Zeroizing<Vec<u8>>,
    pub revision: String,
}

pub const CHANGED: &str = "document_changed";
pub const UNKNOWN: &str = "document_unknown";
pub const UNAVAILABLE: &str = "document_unavailable";

pub fn snapshot(path: &Path) -> io::Result<Snapshot> {
    if !path.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let (file, metadata) = open_public(path).map_err(|_| io::ErrorKind::InvalidInput)?;
    let length = metadata.len();
    if length == 0 || length > LIMIT as u64 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Zeroizing::new(vec![0; length as usize]);
    let mut input = &file;
    input.read_exact(&mut bytes)?;
    if input.read(&mut [0])? != 0 || str::from_utf8(&bytes).is_err() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let revision = if platform::can_replace(path, &file, &metadata) {
        let (device, id) = file_identity(&file)?;
        format!(
            "{device}.{id}.{}",
            encode_hex(digest(&SHA256, &bytes).as_ref())
        )
    } else {
        String::new()
    };
    Ok(Snapshot { bytes, revision })
}

pub fn save(path: &Path, expected: &str, data: &[u8]) -> Result<String, &'static str> {
    if expected.is_empty() {
        return Err(UNAVAILABLE);
    }
    let candidate = candidate(path, data).map_err(|_| UNAVAILABLE)?;
    platform::replace(&candidate, path, data, expected)?;
    let saved = snapshot(path).map_err(|_| UNKNOWN)?;
    if saved.bytes.as_slice() != data || saved.revision.is_empty() {
        return Err(UNKNOWN);
    }
    Ok(saved.revision)
}

fn check_revision(path: &Path, expected: &str) -> Result<(), &'static str> {
    let original = snapshot(path).map_err(|_| CHANGED)?;
    if original.revision != expected {
        return Err(CHANGED);
    }
    Ok(())
}

fn candidate(destination: &Path, data: &[u8]) -> io::Result<PathBuf> {
    if !destination.is_absolute()
        || destination.file_name().is_none()
        || data.is_empty()
        || data.len() > LIMIT
        || str::from_utf8(data).is_err()
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut random = [0; 16];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| io::ErrorKind::Other)?;
    Ok(destination.with_file_name(format!(".ekdys-{}.tmp", encode_hex(&random))))
}

pub fn create(destination: &Path, data: &[u8]) -> io::Result<()> {
    let candidate = candidate(destination, data)?;
    publish(&candidate, destination, |mut file| {
        file.write_all(data)?;
        file.sync_all()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn replaces_only_the_reviewed_revision_and_preserves_conflicts() {
        let dir = std::env::temp_dir().join(format!("ekdys-original-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("文档.txt");
        let initial = "\u{feff}original\r\n".as_bytes();
        fs::write(&path, initial).unwrap();
        let before = snapshot(&path).unwrap();
        assert_eq!(before.bytes.as_slice(), initial);
        assert!(!before.revision.is_empty());
        let after = save(&path, &before.revision, b"replacement").unwrap();
        assert_ne!(after, before.revision);
        assert_eq!(save(&path, &before.revision, b"stale"), Err(CHANGED));
        assert_eq!(fs::read(&path).unwrap(), b"replacement");
        let restored = save(&path, &after, initial).unwrap();
        fs::write(&path, b"external").unwrap();
        assert_eq!(save(&path, &restored, b"outdated"), Err(CHANGED));
        assert_eq!(fs::read(&path).unwrap(), b"external");
        let same_bytes = snapshot(&path).unwrap();
        let sibling = dir.join("original");
        fs::rename(&path, &sibling).unwrap();
        fs::write(&path, b"external").unwrap();
        assert_eq!(
            save(&path, &same_bytes.revision, b"wrong file"),
            Err(CHANGED)
        );
        fs::remove_file(&sibling).unwrap();
        fs::hard_link(&path, &sibling).unwrap();
        assert!(snapshot(&path).unwrap().revision.is_empty());
        fs::remove_file(&sibling).unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn publishes_one_copy_and_preserves_a_conflicting_target() {
        let directory = std::env::temp_dir().join(format!("ekdys-review-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let file = directory.join("文档.txt");
        assert!(create(&file, &[0xff]).is_err());
        assert!(create(&file, &vec![b'a'; LIMIT + 1]).is_err());
        assert!(!file.exists());
        let original = "第一版\r\n".as_bytes();
        create(&file, original).unwrap();
        assert_eq!(
            create(&file, b"other").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&file).unwrap(), original);
        let failed = publish(
            &directory.join("temporary"),
            &directory.join("copy"),
            |mut pending| {
                pending.write_all(b"partial")?;
                Err(io::ErrorKind::WriteZero.into())
            },
        );
        assert!(failed.is_err());
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
        fs::remove_file(file).unwrap();
        fs::remove_dir(directory).unwrap();
    }
}
