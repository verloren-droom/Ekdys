//! One worker identity rule shared by the launcher and the actual child.

/// Refuse root or mixed real/effective Unix identities; never change an identity.
/// This is a launch precondition, not an OS sandbox or a complete privilege audit.
pub fn check_worker_identity() -> Result<(), crate::ExecutorError> {
    use nix::unistd::{getegid, geteuid, getgid, getuid};
    let uid = getuid();
    let effective_uid = geteuid();
    let gid = getgid();
    let effective_gid = getegid();
    check_identity(
        uid.as_raw(),
        effective_uid.as_raw(),
        gid.as_raw(),
        effective_gid.as_raw(),
    )
}

fn check_identity(
    uid: u32,
    effective_uid: u32,
    gid: u32,
    effective_gid: u32,
) -> Result<(), crate::ExecutorError> {
    if uid == 0
        || effective_uid == 0
        || uid != effective_uid
        || gid == 0
        || effective_gid == 0
        || gid != effective_gid
    {
        return Err(crate::ExecutorError::LimitsUnavailable);
    }
    Ok(())
}

#[cfg(test)]
mod identity_tests {
    use super::*;

    #[test]
    fn worker_identity_refuses_root_and_mixed_ids_without_changing_host_identity() {
        use nix::unistd::{getegid, geteuid, getgid, getuid};
        let before = (getuid(), geteuid(), getgid(), getegid());
        assert_eq!(check_worker_identity(), Ok(()));
        assert_eq!(check_identity(501, 501, 20, 20), Ok(()));
        for (uid, euid, gid, egid) in [
            (0, 0, 20, 20),
            (0, 501, 20, 20),
            (501, 0, 20, 20),
            (501, 502, 20, 20),
            (501, 501, 0, 0),
            (501, 501, 0, 20),
            (501, 501, 20, 0),
            (501, 501, 20, 21),
        ] {
            assert_eq!(
                check_identity(uid, euid, gid, egid),
                Err(crate::ExecutorError::LimitsUnavailable)
            );
        }
        assert_eq!((getuid(), geteuid(), getgid(), getegid()), before);
    }
}
