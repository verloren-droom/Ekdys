//! Publish only a complete copy, without replacing an existing directory entry.
use ekdys_core::encoding::encode_hex;
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    fs::File,
    io::{self, Write},
    path::Path,
};

pub const LIMIT: usize = 1024 * 1024;

pub fn create(destination: &Path, data: &[u8]) -> io::Result<()> {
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
    let candidate = destination.with_file_name(format!(".ekdys-{}.tmp", encode_hex(&random)));
    publish(&candidate, destination, |mut file| {
        file.write_all(data)?;
        file.sync_all()
    })
}

#[cfg(unix)]
fn publish(
    candidate: &Path,
    target: &Path,
    write: impl FnOnce(&File) -> io::Result<()>,
) -> io::Result<()> {
    use rustix::fs::{AtFlags, Mode, OFlags, RenameFlags, open, openat, renameat_with, unlinkat};
    let directory = open(
        target.parent().ok_or(io::ErrorKind::InvalidInput)?,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::empty(),
    )?;
    let name = candidate.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let target = target.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let file = File::from(openat(
        &directory,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);
    let result = write(&file).and_then(|()| {
        renameat_with(&directory, name, &directory, target, RenameFlags::NOREPLACE)
            .map_err(io::Error::from)
    });
    if result.is_err() {
        unlinkat(&directory, name, AtFlags::empty())?;
    }
    result
}

#[cfg(windows)]
fn publish(
    candidate: &Path,
    target: &Path,
    write: impl FnOnce(&File) -> io::Result<()>,
) -> io::Result<()> {
    use ekdys_private::files::{PrivateSecurity, delete_owned, rename_owned};
    use std::path::{Component, Prefix};
    let mut parts = target.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        || parts
            .as_path()
            .as_os_str()
            .as_encoded_bytes()
            .contains(&b':')
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let file = PrivateSecurity::current_user()?.create_publication_file(candidate)?;
    let result = write(&file).and_then(|()| rename_owned(&file, target, false));
    if result.is_err() && !delete_owned(&file) {
        return Err(io::Error::last_os_error());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
