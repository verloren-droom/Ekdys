use super::apply;
use nix::errno::Errno;
use nix::sys::resource::{Resource, getrlimit, rlim_t, setrlimit};
use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{self, Write},
    os::unix::process::ExitStatusExt,
    path::PathBuf,
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

mod process {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/support/process.rs"
    ));
}

const ORDINARY_CHILD: &str = "invocation::limits::tests::ordinary_child";
const STRICT_CHILD: &str = "invocation::limits::tests::strict_inheritance_child";
const FILE_CHILD: &str = "invocation::limits::tests::file_size_child";
const CPU_CHILD: &str = "invocation::limits::tests::cpu_child";
const FILE_PATH_ENV: &str = "EKDYS_TEST_WORKER_FILE_LIMIT_PATH";
const RESOURCES: [Resource; 5] = [
    Resource::RLIMIT_CORE,
    Resource::RLIMIT_FSIZE,
    Resource::RLIMIT_NOFILE,
    Resource::RLIMIT_CPU,
    Resource::RLIMIT_NPROC,
];

fn snapshot() -> [(rlim_t, rlim_t); 5] {
    RESOURCES.map(|resource| getrlimit(resource).unwrap())
}

fn child_command(name: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args([
        "--ignored",
        "--exact",
        name,
        "--test-threads=1",
        "--nocapture",
    ]);
    command
}

fn require_exact_child(name: &str) {
    // A broad `cargo test -- --ignored` must not lower the shared test process's
    // limits. Only a separately supervised, single-test invocation may do so.
    let actual: Vec<_> = std::env::args_os().skip(1).collect();
    let expected = [
        "--ignored",
        "--exact",
        name,
        "--test-threads=1",
        "--nocapture",
    ]
    .map(OsString::from);
    assert_eq!(
        actual, expected,
        "worker limit helper requires its exact child invocation"
    );
}

fn normal_vm_call() {
    let input = r#"{"request":"fresh"}"#;
    let result = super::super::backend(ekdys_core::PluginEntry::JavaScript).map(|backend| {
        ekdys_runtime::evaluate(
            backend,
            "globalThis.handle = input => input;",
            input,
            super::super::vm_limits(),
        )
        .unwrap()
    });
    assert_eq!(
        result.as_deref(),
        cfg!(feature = "quickjs").then_some(input)
    );
}

struct SyntheticFile {
    path: Option<PathBuf>,
    file: Option<File>,
}

impl SyntheticFile {
    fn new() -> io::Result<Self> {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "ekdys-worker-file-limit-{}-{timestamp}",
            std::process::id()
        ));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok(Self {
            path: Some(path),
            file: Some(file),
        })
    }

    fn cleanup(&mut self) -> io::Result<()> {
        self.file.take();
        if let Some(path) = &self.path {
            std::fs::remove_file(path)?;
        }
        self.path.take();
        Ok(())
    }
}

impl Drop for SyntheticFile {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}

fn verify_child(strict: bool) {
    if strict {
        // Lower both limits in this child before applying the worker policy.
        // Applying the larger configured ceiling must never undo inheritance.
        for (resource, soft_ceiling, hard_ceiling) in [
            (Resource::RLIMIT_NOFILE, 12, 16),
            (Resource::RLIMIT_CPU, 1, 1),
        ] {
            let (soft, hard) = getrlimit(resource).unwrap();
            let hard = hard.min(hard_ceiling);
            setrlimit(resource, soft.min(soft_ceiling).min(hard), hard).unwrap();
        }
    }
    let inherited = snapshot();
    apply().unwrap();
    let expected = inherited
        .into_iter()
        .zip([0, 0, 32, 2, 0])
        .map(|((soft, hard), ceiling)| {
            let hard = hard.min(ceiling);
            (soft.min(hard), hard)
        })
        .collect::<Vec<_>>();
    let effective = snapshot();
    assert_eq!(effective.as_slice(), expected.as_slice());
    // Reapplying the same policy cannot raise a previously lowered hard limit.
    apply().unwrap();
    assert_eq!(snapshot(), effective);
    normal_vm_call();
    // The parent can still launch the recovery child. This per-process limit
    // only blocks attempts issued by the worker itself.
    assert_eq!(
        Command::new("/usr/bin/true")
            .status()
            .unwrap_err()
            .raw_os_error(),
        Some(Errno::EAGAIN as i32)
    );

    let mut descriptors = Vec::new();
    let mut failure = None;
    for _ in 0..64 {
        match File::open("/dev/null") {
            Ok(file) => descriptors.push(file),
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    let opened = descriptors.len();
    drop(descriptors);
    let recovered = File::open("/dev/null");
    // Assert after releasing all exhausted resources, including a successful
    // recovery descriptor, so a failed assertion cannot obscure their owner.
    let recovered = recovered.map(drop);
    assert!(
        opened > 0,
        "reference child needs room for a descriptor before exhaustion"
    );
    assert_eq!(
        failure.map(|error| error.raw_os_error()),
        Some(Some(Errno::EMFILE as i32))
    );
    recovered.unwrap();
    assert_eq!(snapshot(), effective);
    normal_vm_call();
    println!("worker_limits_verified");
}

fn assert_success(name: &str, result: io::Result<(Output, bool)>) {
    let (output, timed_out) = result.unwrap();
    assert!(!timed_out, "{name} exceeded its supervised deadline");
    assert!(
        output.status.success(),
        "{name}: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{name} emitted an unexpected diagnostic"
    );
    assert!(
        output
            .stdout
            .windows(b"worker_limits_verified".len())
            .any(|part| { part == b"worker_limits_verified" })
    );
}

fn assert_signal(name: &str, result: io::Result<(Output, bool)>, allowed: &[i32]) {
    let (output, timed_out) = result.unwrap();
    assert!(!timed_out, "{name} exceeded its supervised deadline");
    assert!(
        output
            .status
            .signal()
            .is_some_and(|signal| allowed.contains(&signal)),
        "{name}: status={} stdout={} stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{name} emitted an unexpected diagnostic: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn worker_limits_bound_descriptors_preserve_inheritance_and_leave_parent_unchanged() {
    let before = snapshot();
    let mut synthetic = SyntheticFile::new().unwrap();
    // Each operation has a fresh child and the same bounded output/exit owner.
    // Finish all cleanup before judging failures or the parent limit snapshot.
    let results = [ORDINARY_CHILD, STRICT_CHILD]
        .map(|name| (name, process::run(child_command(name), false, false)));
    let mut file_command = child_command(FILE_CHILD);
    file_command.env(FILE_PATH_ENV, synthetic.path.as_ref().unwrap());
    let file_result = process::run(file_command, false, false);
    let file_length = synthetic
        .file
        .as_ref()
        .unwrap()
        .metadata()
        .map(|metadata| metadata.len());
    let file_cleanup = synthetic.cleanup();
    let cpu_result = process::run(child_command(CPU_CHILD), false, false);
    let recovered = process::run(child_command(ORDINARY_CHILD), false, false);
    let after = snapshot();
    assert_eq!(before, after);
    for (name, result) in results {
        assert_success(name, result);
    }
    file_cleanup.unwrap();
    assert_eq!(file_length.unwrap(), 0);
    if file_result
        .as_ref()
        .is_ok_and(|(output, _)| output.status.success())
    {
        assert_success(FILE_CHILD, file_result);
    } else {
        assert_signal(FILE_CHILD, file_result, &[nix::libc::SIGXFSZ]);
    }
    assert_signal(
        CPU_CHILD,
        cpu_result,
        &[nix::libc::SIGXCPU, nix::libc::SIGKILL],
    );
    assert_success(ORDINARY_CHILD, recovered);
}

#[test]
#[ignore = "run only as the supervised exact child of the worker limits journey"]
fn ordinary_child() {
    require_exact_child(ORDINARY_CHILD);
    verify_child(false);
}

#[test]
#[ignore = "run only as the supervised exact child of the worker limits journey"]
fn strict_inheritance_child() {
    require_exact_child(STRICT_CHILD);
    verify_child(true);
}

#[test]
#[ignore = "run only as the supervised exact child of the worker limits journey"]
fn file_size_child() {
    require_exact_child(FILE_CHILD);
    apply().unwrap();
    let path = std::env::var_os(FILE_PATH_ENV).expect("test parent must own the synthetic file");
    let mut file = OpenOptions::new().write(true).open(path).unwrap();
    let result = file.write_all(b"x");
    // The kernel may deliver SIGXFSZ before this branch or return EFBIG first.
    // Either outcome must leave the parent-owned file empty.
    assert_eq!(
        result.unwrap_err().raw_os_error(),
        Some(Errno::EFBIG as i32)
    );
    println!("worker_limits_verified");
}

#[test]
#[ignore = "run only as the supervised exact child of the worker limits journey"]
fn cpu_child() {
    require_exact_child(CPU_CHILD);
    apply().unwrap();
    let mut value = 0_u64;
    loop {
        value = std::hint::black_box(value.wrapping_add(1));
    }
}
