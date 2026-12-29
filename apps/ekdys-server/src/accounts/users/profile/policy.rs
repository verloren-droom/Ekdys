//! Preserve explicit deployment policy across restarts and fail closed on missing records.
use super::*;
use nix::{
    errno::Errno,
    fcntl::AtFlags,
    sys::stat::{Mode, SFlag, fstatat, mkdirat},
};

pub(super) struct PolicyRecord {
    pub(super) record: Record,
    pub(super) marker: String,
    unavailable: &'static str,
    unknown: &'static str,
}

impl PolicyRecord {
    pub(super) fn new(profiles: &Profiles<'_>, field: Field) -> Result<Self, &'static str> {
        let (prefix, unavailable, unknown) = match field {
            Field::Network => (
                "network-policy",
                "network_policy_unavailable",
                "network_policy_unknown",
            ),
            Field::Runtime => (
                "runtime-policy",
                "runtime_policy_unavailable",
                "runtime_policy_unknown",
            ),
            _ => unreachable!("only deployment policies have a publication marker"),
        };
        let record = profiles.record("", field)?;
        let marker = format!("{prefix}-{}.configured", encode_hex(&record.binding));
        Ok(Self {
            record,
            marker,
            unavailable,
            unknown,
        })
    }

    // A durable marker records the first successful policy publication.
    // A missing ciphertext after that point must never restore permissive defaults.
    pub(super) fn unpublished(&self) -> Result<(), &'static str> {
        match fstatat(
            &self.record.target.directory,
            self.marker.as_str(),
            AtFlags::AT_SYMLINK_NOFOLLOW,
        ) {
            Err(Errno::ENOENT) => Ok(()),
            _ => Err(self.unavailable),
        }
    }

    pub(super) fn confirm_publication(&self) -> Result<(), &'static str> {
        let directory = &self.record.target.directory;
        match mkdirat(directory, self.marker.as_str(), Mode::S_IRWXU) {
            Ok(()) => (),
            Err(Errno::EEXIST) => {
                let entry = fstatat(
                    directory,
                    self.marker.as_str(),
                    AtFlags::AT_SYMLINK_NOFOLLOW,
                )
                .map_err(|_| self.unknown)?;
                if SFlag::from_bits_truncate(entry.st_mode) & SFlag::S_IFMT != SFlag::S_IFDIR {
                    return Err(self.unknown);
                }
            }
            Err(_) => return Err(self.unknown),
        }
        directory.sync_all().map_err(|_| self.unknown)
    }

    pub(super) fn load<T: Default>(
        &self,
        decode: fn(&[u8]) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        match self.record.target.read_optional()? {
            Some((_, ciphertext)) => decode(&self.record.decrypt(&ciphertext)?),
            None => {
                self.unpublished()?;
                Ok(T::default())
            }
        }
    }
}
