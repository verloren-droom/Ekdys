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

fn build_info(mut output: impl std::io::Write) -> Result<(), &'static str> {
    writeln!(
        output,
        "{}",
        serde_json::json!({"version":env!("CARGO_PKG_VERSION"),"target":TARGET,"flavor":FLAVOR})
    )
    .and_then(|()| output.flush())
    .map_err(|_| "update_output_failed")
}

#[cfg(not(unix))]
pub fn run(args: &[std::ffi::OsString], output: impl std::io::Write) -> Result<(), &'static str> {
    match args {
        [command] if command == "build-info" => build_info(output),
        _ => Err("update_unsupported"),
    }
}
