//! Shared candidate preparation for password rotation and mailbox recovery.
use super::*;

pub(super) struct PasswordReplacement {
    pub(super) material: Zeroizing<[u8; 64]>,
    pub(super) password: Zeroizing<String>,
    pub(super) ciphertext: String,
    pub(super) selection: DirectorySelection,
}

impl PasswordReplacement {
    pub(super) fn prepare(
        active: &Active,
        index: usize,
        chosen: Option<Zeroizing<String>>,
        current: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        active.current(current)?;
        let (password, material) = match chosen {
            Some(password) => {
                if !ekdys_peer::account::password::valid_password(&password) {
                    return Err("peer_account_password_invalid");
                }
                let material = super::super::password::derive(&password)?;
                (password, material)
            }
            None => super::super::password::generate()?,
        };
        active.current(current)?;
        if material[..32] == active.users[index].material[..32] {
            return Err("user_directory_random");
        }
        let revision = active
            .revision
            .checked_add(1)
            .ok_or("user_directory_exhausted")?;
        let ciphertext = active.seal(
            Edit::Password {
                index,
                material: &material,
            },
            revision,
        )?;
        active.current(current)?;
        let selection = DirectorySelection {
            record_hash: record_hash(&ciphertext),
            revision,
        };
        Ok(Self {
            material,
            password,
            ciphertext,
            selection,
        })
    }
}
