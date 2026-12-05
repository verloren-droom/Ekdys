use super::secret_file;
use std::{
    fs::{self, OpenOptions},
    io,
    os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

struct SecretDirectory(PathBuf);

impl SecretDirectory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "ekdys-startup-secret-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("secret test directory creation failed: {error}"),
            }
        }
    }

    fn write(&self, name: &str, bytes: &[u8], mode: u32) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        path
    }
}

impl Drop for SecretDirectory {
    fn drop(&mut self) {
        let cleanup = fs::remove_dir_all(&self.0);
        if !thread::panicking() {
            cleanup.expect("secret test directory cleanup failed");
        }
    }
}

#[test]
fn fifo_secret_file_is_rejected_without_waiting_and_normal_reload_recovers() {
    let directory = SecretDirectory::new();
    let path = directory.write("secret", b"original private bytes", 0o600);
    let original = secret_file(&path, true).unwrap();
    fs::remove_file(&path).unwrap();
    assert!(
        Command::new("/usr/bin/mkfifo")
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let worker_path = path.clone();
    let (finished, completed) = mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        let result = secret_file(&worker_path, true);
        let _ = finished.send(());
        result
    });
    let completion = completed.recv_timeout(Duration::from_secs(1));
    // Wake a blocking old reader before joining it, including on the red run.
    // The test owns this FIFO and opens both ends without waiting for a peer.
    let rescue = matches!(completion, Err(mpsc::RecvTimeoutError::Timeout)).then(|| {
        OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(nix::libc::O_NONBLOCK)
            .open(&path)
            .expect("test FIFO rescue must open without waiting")
    });
    let result = worker.join().expect("secret file reader panicked");
    drop(rescue);
    fs::remove_file(&path).unwrap();
    directory.write("secret", b"restored private bytes", 0o600);
    assert_eq!(secret_file(&path, true).unwrap(), b"restored private bytes");
    assert_eq!(original, b"original private bytes");
    assert_eq!(result, Err("invalid_tls_file"));
    assert!(
        completion.is_ok(),
        "secret_file waited for a FIFO peer before rejecting the nonregular file"
    );
}

#[test]
fn bounded_secret_files_reject_invalid_paths_and_permissions_then_reload() {
    let directory = SecretDirectory::new();
    let path = directory.write("secret", b"original private bytes", 0o600);
    let original = secret_file(&path, true).unwrap();
    for size in [0, 65_536] {
        let bytes = vec![b's'; size];
        directory.write("secret", &bytes, 0o600);
        assert_eq!(secret_file(&path, true).unwrap(), bytes);
    }
    directory.write("secret", &vec![b's'; 65_537], 0o600);
    assert_eq!(secret_file(&path, true), Err("invalid_tls_file"));
    directory.write("secret", b"public certificate bytes", 0o644);
    assert_eq!(secret_file(&path, true), Err("private_key_permissions"));
    assert_eq!(
        secret_file(&path, false).unwrap(),
        b"public certificate bytes"
    );
    fs::remove_file(&path).unwrap();
    assert_eq!(secret_file(&path, true), Err("tls_file_unavailable"));
    fs::create_dir(&path).unwrap();
    assert_eq!(secret_file(&path, true), Err("invalid_tls_file"));
    fs::remove_dir(&path).unwrap();
    assert_eq!(
        secret_file(Path::new("/dev/null"), true),
        Err("invalid_tls_file")
    );
    let target = directory.write("reviewed-secret", b"symlink target bytes", 0o600);
    symlink(&target, &path).unwrap();
    assert_eq!(secret_file(&path, true), Err("invalid_tls_file"));
    assert_eq!(secret_file(&path, false), Err("invalid_tls_file"));
    fs::remove_file(&path).unwrap();
    directory.write("secret", b"restored private bytes", 0o600);
    assert_eq!(secret_file(&path, true).unwrap(), b"restored private bytes");
    assert_eq!(
        secret_file(&path, false).unwrap(),
        b"restored private bytes"
    );
    let ancestor = directory.0.join("linked-directory");
    symlink(&directory.0, &ancestor).unwrap();
    assert_eq!(
        secret_file(&ancestor.join("secret"), true).unwrap(),
        b"restored private bytes"
    );
    assert_eq!(original, b"original private bytes");
}
