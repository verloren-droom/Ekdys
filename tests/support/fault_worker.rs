//! Shared by the executor and CLI process tests. Only the standard library
//! is needed. Site hooks and user packages must not consume a worker deadline.

use super::WorkerCommand;
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

pub fn fixture(mode: &str) -> WorkerCommand {
    const ISOLATED: [&str; 2] = ["-I", "-S"];
    static PYTHON: OnceLock<PathBuf> = OnceLock::new();
    let python = PYTHON.get_or_init(|| {
        let output = Command::new("python3")
            .args(ISOLATED)
            .args(["-c", "import sys; print(sys.executable)"])
            .output()
            .expect("Python 3 is required for worker fault fixtures");
        assert!(output.status.success());
        let path = PathBuf::from(String::from_utf8(output.stdout).unwrap().trim());
        assert!(path.is_absolute());
        path
    });
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/ekdys-executor/tests/fixtures/worker.py");
    let mut command = WorkerCommand::new(python);
    command.args(ISOLATED).arg(script).arg(mode);
    command
}
