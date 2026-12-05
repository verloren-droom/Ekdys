use std::path::{Path, PathBuf};

/// The workspace check builds both apps; this is the same installed layout
/// used by the production CLI. Never search PATH or another target directory.
pub fn executable() -> PathBuf {
    let path = Path::new(env!("CARGO_BIN_EXE_ekdys-cli"))
        .with_file_name(format!("ekdys-worker{}", std::env::consts::EXE_SUFFIX));
    assert!(
        path.is_file(),
        "build ekdys-worker in the same target/profile before CLI integration tests"
    );
    path
}
