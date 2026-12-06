//! Native release verification and local installation; no plugin or account authority.
mod release;
pub use release::{Artifact, FLAVOR, MAX_FILE_BYTES, MAX_RELEASE_BYTES, NAMES, Release, TARGET};

pub const GITHUB_REPOSITORY: &str = "https://github.com/verloren-droom/Ekdys";
#[cfg(unix)]
mod command;
#[cfg(unix)]
mod installation;
#[cfg(unix)]
pub use command::{run, run_controlled};
#[cfg(unix)]
pub use installation::{Running, with_installed_server};

#[cfg(not(unix))]
pub fn run(_: &[std::ffi::OsString], _: impl std::io::Write) -> Result<(), &'static str> {
    Err("update_unsupported")
}
