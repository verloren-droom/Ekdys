//! Wait on the original overlapped input and background exit notifications.

use super::InputSource;
use ekdys_private::inherited_pipes::{ExitNotification, InheritedInput};
use std::io;

impl InputSource for InheritedInput {
    type Owner<'a> = &'a ExitNotification;

    fn owner_exited(&self, owners: &[Self::Owner<'_>]) -> io::Result<bool> {
        Self::owner_exited(owners)
    }

    fn read(&self, bytes: &mut [u8], owners: &[Self::Owner<'_>]) -> io::Result<Option<usize>> {
        self.read_until_owner_exit(bytes, owners)
    }
}

#[cfg(test)]
#[path = "windows/tests.rs"]
mod tests;
