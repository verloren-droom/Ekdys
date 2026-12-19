//! Private directory lease and atomic page publication for the supervisor.
use ekdys_private::{
    envelope::OVERHEAD_BYTES,
    files::file_identity,
    publication::{Policy, ReadFailure, Target},
};
use std::{
    fs, io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

use super::{MAX_BYTES, UNAVAILABLE};

#[derive(Clone, Copy)]
pub(super) struct PageFile;

impl Policy for PageFile {
    fn invalid_target(self) -> &'static str {
        UNAVAILABLE
    }
    fn unavailable(self) -> &'static str {
        UNAVAILABLE
    }
    fn busy(self) -> &'static str {
        "management_log_busy"
    }
    fn failed(self, _: bool, unknown: bool) -> &'static str {
        if unknown {
            "management_log_write_unknown"
        } else {
            UNAVAILABLE
        }
    }
    fn already_exists(self) -> &'static str {
        UNAVAILABLE
    }
    fn read_error(self, _: ReadFailure) -> &'static str {
        UNAVAILABLE
    }
    fn max_bytes(self) -> usize {
        (MAX_BYTES + OVERHEAD_BYTES) * 2
    }
    fn validate_write(self, bytes: &[u8]) -> Result<(), &'static str> {
        (bytes.len() <= self.max_bytes())
            .then_some(())
            .ok_or(UNAVAILABLE)
    }
    fn removal_errors(self) -> Option<(&'static str, &'static str)> {
        Some((UNAVAILABLE, "management_log_write_unknown"))
    }
}

pub(super) struct Directory {
    path: PathBuf,
    lease: Target<PageFile>,
}

impl Directory {
    pub(super) fn open(record: &Path) -> Result<Self, &'static str> {
        let mut path = record.as_os_str().to_owned();
        path.push(".logs");
        let path = PathBuf::from(path);
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(UNAVAILABLE),
        }
        // The private publication adapter locks the directory, including all its pages.
        let lease = Target::open(&path.join("owner"), PageFile)?;
        lease.lock()?;
        Ok(Self { path, lease })
    }

    pub(super) fn range(&self) -> Result<(u64, u64), &'static str> {
        let mut first = u64::MAX;
        let mut last = 0;
        let mut count = 0;
        for entry in fs::read_dir(&self.path).map_err(|_| UNAVAILABLE)? {
            let name = entry.map_err(|_| UNAVAILABLE)?.file_name();
            let Some(number) = name.to_str().and_then(|s| s.strip_suffix(".enc")) else {
                continue;
            };
            let page = number.parse::<u64>().map_err(|_| UNAVAILABLE)?;
            if page == 0 || page.to_string() != number {
                return Err(UNAVAILABLE);
            }
            first = first.min(page);
            last = last.max(page);
            count += 1;
        }
        if count == 0 {
            return Ok((1, 0));
        }
        if last - first + 1 != count {
            return Err(UNAVAILABLE);
        }
        Ok((first, last))
    }

    pub(super) fn page(&self, number: u64) -> Result<Target<PageFile>, &'static str> {
        let target = Target::open(&self.path.join(format!("{number}.enc")), PageFile)?;
        if file_identity(&target.directory).map_err(|_| UNAVAILABLE)?
            != file_identity(&self.lease.directory).map_err(|_| UNAVAILABLE)?
        {
            return Err(UNAVAILABLE);
        }
        Ok(target)
    }

    pub(super) fn close(&self) -> Result<(), &'static str> {
        self.lease.release()
    }
}
