//! Current-state gate around the existing private-file implementation.
use super::Role;
use crate::current::files::{self, FileGuard};
use std::{fs::File, ops::Deref, path::Path};

type FileTarget = ekdys_private::publication::Target<Role>;
pub(crate) struct Target {
    inner: FileTarget,
    current: Option<FileGuard>,
}
impl Deref for Target {
    type Target = FileTarget;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}
impl Target {
    pub fn open(path: &Path, role: Role) -> Result<Self, &'static str> {
        let current = files::active()
            .map(|files| files.target(path, role))
            .transpose()?;
        Self::open_with_guard(path, role, current)
    }

    /// A derived record belongs to its directory owner, even if the caller
    /// currently runs within a different deployment's control-file scope.
    pub fn open_related(&self, path: &Path, role: Role) -> Result<Self, &'static str> {
        let current = self
            .current
            .as_ref()
            .map(|guard| guard.related(path, role))
            .transpose()?;
        Self::open_with_guard(path, role, current)
    }

    fn open_with_guard(
        path: &Path,
        role: Role,
        current: Option<FileGuard>,
    ) -> Result<Self, &'static str> {
        let inner = FileTarget::open(path, role).inspect_err(|_| {
            if let Some(current) = &current {
                current.retire();
            }
        })?;
        Ok(Self { inner, current })
    }
    pub fn read(&self) -> Result<(File, String), &'static str> {
        self.verify(self.inner.read())
    }
    pub fn read_optional(&self) -> Result<Option<(File, String)>, &'static str> {
        if self.inner.exists().inspect_err(|_| {
            if let Some(current) = &self.current {
                current.retire();
            }
        })? {
            return self.read().map(Some);
        }
        if let Some(current) = &self.current {
            current.verify(None)?;
        }
        Ok(None)
    }
    pub fn read_for_loading(&self) -> Result<(File, String), &'static str> {
        self.verify(self.inner.read_for_loading())
    }
    /// Revalidate the owner's selected path from any trusted caller thread.
    /// Keep its captured guard when the caller belongs to another file scope.
    pub fn read_reopened(
        &self,
        path: &Path,
        role: Role,
        check_directory: impl FnOnce(&File) -> Result<(), &'static str>,
    ) -> Result<(File, String), &'static str> {
        let observed = FileTarget::open(path, role)?;
        check_directory(&observed.directory)?;
        self.verify(observed.read())
    }
    fn verify(
        &self,
        result: Result<(File, String), &'static str>,
    ) -> Result<(File, String), &'static str> {
        let (file, bytes) = result.inspect_err(|_| {
            if let Some(current) = &self.current {
                current.retire();
            }
        })?;
        if let Some(current) = &self.current {
            current.verify(Some(bytes.as_bytes()))?;
        }
        Ok((file, bytes))
    }
    pub fn exists(&self) -> Result<bool, &'static str> {
        let exists = self.inner.exists().inspect_err(|_| {
            if let Some(current) = &self.current {
                current.retire();
            }
        })?;
        if self.current.is_some() {
            if exists {
                self.read()?;
            } else if let Some(current) = &self.current {
                current.verify(None)?;
            }
        }
        Ok(exists)
    }
    pub fn replace(&self, bytes: &[u8]) -> Result<(), &'static str> {
        self.replace_checked(bytes, &|| Ok(()))
    }
    pub fn replace_checked(
        &self,
        bytes: &[u8],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        if let Some(current) = &self.current {
            self.read()?;
            current.publish(Some(bytes), check, |current| {
                self.inner.replace_checked(bytes, current)
            })
        } else {
            self.inner.replace_checked(bytes, check)
        }
    }
    pub fn create(&self, bytes: &[u8]) -> Result<(), &'static str> {
        self.create_checked(bytes, &|| Ok(()))
    }
    pub fn create_checked(
        &self,
        bytes: &[u8],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        if let Some(current) = &self.current {
            if self.exists()? {
                return self.inner.create_checked(bytes, check);
            }
            current.publish(Some(bytes), check, |current| {
                self.inner.create_checked(bytes, current)
            })
        } else {
            self.inner.create_checked(bytes, check)
        }
    }
    pub fn remove_verified(&self, file: &File) -> Result<(), &'static str> {
        self.remove_verified_checked(file, &|| Ok(()))
    }

    pub fn remove_verified_checked(
        &self,
        file: &File,
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        if let Some(current) = &self.current {
            self.read()?;
            current.publish(None, check, |check| {
                check()?;
                self.inner.remove_verified(file)
            })
        } else {
            check()?;
            self.inner.remove_verified(file)
        }
    }
}
