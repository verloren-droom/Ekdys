//! Kernel display names for a supervisor and its child. Names carry no authority.
use std::{
    ffi::{CString, OsStr},
    os::unix::process::CommandExt,
    process::Command,
};

#[derive(Clone, Copy)]
pub(super) enum Role {
    Standalone,
    Manager,
    Service,
}

impl Role {
    fn name(self) -> String {
        let base = env!("CARGO_PKG_NAME");
        let suffix = match self {
            Self::Standalone => return base.to_owned(),
            Self::Manager => "manager",
            Self::Service => "service",
        };
        // Linux task names allow 15 visible bytes. Both role initials are distinct.
        let suffix = if cfg!(target_os = "linux") {
            &suffix[..1]
        } else {
            suffix
        };
        format!("{base}({suffix})")
    }

    pub(super) fn set(self) {
        let name = CString::new(self.name()).expect("static package and role names");
        // Restricted kernels may decline a presentation hint.
        #[cfg(target_os = "macos")]
        let _ = nix::unistd::set_process_name(&name);
        #[cfg(target_os = "linux")]
        let _ = nix::sys::prctl::set_name(&name);
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        drop(name);
    }

    pub(super) fn mark_child(command: &mut Command) {
        command.arg0(Self::Service.name());
    }

    pub(super) fn apply_child_name(invocation: Option<&OsStr>) {
        if invocation == Some(OsStr::new(&Self::Service.name())) {
            Self::Service.set();
        }
    }
}
