#![cfg(unix)]

use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

#[path = "../../../tests/support/process.rs"]
mod process;

#[path = "support/worker.rs"]
mod worker_artifact;

struct RelocationDirectory(PathBuf);

impl RelocationDirectory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = loop {
            let path = std::env::temp_dir().join(format!(
                "ekdys-cli-moved-{}-{} 'quoted'",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => break Self(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("relocation directory creation failed: {error}"),
            }
        };
        for child in ["bin", "packages", "caller"] {
            fs::create_dir(directory.0.join(child)).unwrap();
        }
        fs::copy(
            env!("CARGO_BIN_EXE_ekdys-cli"),
            directory.0.join("bin/renamed cli"),
        )
        .unwrap();
        fs::copy(worker_artifact::executable(), directory.worker_path()).unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins");
        for package in ["probe-js", "probe-ts", "widget-js", "widget-ts", "chat-ts"] {
            let destination = directory.0.join("packages").join(package);
            fs::create_dir(&destination).unwrap();
            for file in ["plugin.json", "plugin.js"] {
                fs::copy(fixtures.join(package).join(file), destination.join(file)).unwrap();
            }
        }
        directory
    }

    fn worker_path(&self) -> PathBuf {
        self.0
            .join("bin")
            .join(format!("ekdys-worker{}", std::env::consts::EXE_SUFFIX))
    }

    fn run(&self, command: &str, package: &str) -> (std::process::Output, bool) {
        let mut process = Command::new(self.0.join("bin/renamed cli"));
        process
            .current_dir(self.0.join("caller"))
            .env("PATH", self.0.join("caller"))
            .arg(command)
            .arg(Path::new("../packages").join(package));
        process::run(process, false, false).expect("relocated CLI must be supervised and reaped")
    }
}

impl Drop for RelocationDirectory {
    fn drop(&mut self) {
        let result = fs::remove_dir_all(&self.0);
        if !std::thread::panicking() {
            result.expect("relocation directory cleanup failed");
        }
    }
}

#[test]
fn moved_cli_uses_explicit_packages_and_installed_worker_then_rejects_wrong_roles_and_recovers() {
    let directory = RelocationDirectory::new();
    let successes = [
        ("fixture", "probe-js", "Probe completed;"),
        ("fixture", "probe-ts", "Probe completed;"),
        ("widget-fixture", "widget-js", "M1 widget probe:"),
        ("widget-fixture", "widget-ts", "M1 widget probe:"),
    ]
    .map(|(command, package, expected)| (directory.run(command, package), expected));
    let failures = [
        ("fixture", "chat-ts", "fixture_package_mismatch\n"),
        ("fixture", "widget-js", "fixture_package_mismatch\n"),
        ("widget-fixture", "probe-js", "fixture_package_mismatch\n"),
        ("fixture", "missing", "package_unreadable\n"),
    ]
    .map(|(command, package, expected)| (directory.run(command, package), expected));
    let recovery = directory.run("fixture", "probe-js");
    let path = directory.0.clone();
    drop(directory);
    assert!(!path.exists());
    for ((output, timed_out), expected) in successes {
        assert!(!timed_out, "relocated CLI exceeded its deadline");
        assert!(
            output.status.success(),
            "relocated CLI failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty());
        assert!(String::from_utf8(output.stdout).unwrap().contains(expected));
    }
    for ((output, timed_out), expected) in failures {
        assert!(!timed_out);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, expected.as_bytes());
    }
    assert!(!recovery.1);
    assert!(
        recovery.0.status.success(),
        "recovered CLI failed ({}): {}",
        recovery.0.status,
        String::from_utf8_lossy(&recovery.0.stderr)
    );
    assert!(recovery.0.stderr.is_empty());
    assert!(
        String::from_utf8(recovery.0.stdout)
            .unwrap()
            .contains("Revoked host.echo; in-flight ticket rejected;")
    );
}

#[test]
fn moved_cli_rejects_missing_or_wrong_worker_then_recovers_after_explicit_repair() {
    let directory = RelocationDirectory::new();
    let worker = directory.worker_path();
    let retained_worker = directory.0.join("bin/worker-held");
    // Even a valid worker in both the caller cwd and PATH must not replace a
    // missing member of the trusted executable installation layout.
    fs::copy(
        worker_artifact::executable(),
        directory.0.join("caller").join(worker.file_name().unwrap()),
    )
    .unwrap();
    fs::rename(&worker, &retained_worker).unwrap();
    let missing = directory.run("fixture", "probe-js");
    // This caller-selected executable fails instead of processing a request.
    // Its failure must be returned without a self-mode or PATH fallback.
    fs::write(&worker, "#!/bin/sh\nexit 7\n").unwrap();
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o700)).unwrap();
    let wrong = directory.run("fixture", "probe-js");
    fs::remove_file(&worker).unwrap();
    fs::rename(&retained_worker, &worker).unwrap();
    let repaired = directory.run("fixture", "probe-js");
    let path = directory.0.clone();
    drop(directory);
    assert!(!path.exists());

    for ((output, timed_out), expected) in [(missing, "worker_spawn\n"), (wrong, "worker_exited\n")]
    {
        assert!(
            !timed_out,
            "invalid deployed worker exceeded the CLI deadline"
        );
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(output.stderr, expected.as_bytes());
        let messages = String::from_utf8(output.stdout).unwrap();
        assert!(messages.starts_with("M1 first-party fixture:"));
        assert!(!messages.contains("Probe completed;"));
        assert!(!messages.contains("Revoked host.echo;"));
    }
    assert!(!repaired.1, "repaired deployment exceeded the CLI deadline");
    assert!(
        repaired.0.status.success(),
        "repaired CLI failed ({}): {}",
        repaired.0.status,
        String::from_utf8_lossy(&repaired.0.stderr)
    );
    assert!(repaired.0.stderr.is_empty());
    let messages = String::from_utf8(repaired.0.stdout).unwrap();
    assert!(messages.contains("Probe completed;"));
    assert!(messages.contains("Revoked host.echo; in-flight ticket rejected;"));
}
