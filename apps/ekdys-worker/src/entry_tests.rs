use nix::sys::resource::{Resource, getrlimit};
use std::{ffi::OsString, path::Path, process::Command};

mod process {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/support/process.rs"
    ));
}

const CHILD: &str = "entry_tests::entry_child";

fn arguments() -> [OsString; 5] {
    [
        "--ignored",
        "--exact",
        CHILD,
        "--test-threads=1",
        "--nocapture",
    ]
    .map(OsString::from)
}

#[test]
fn entry_sets_root_before_arguments_or_request_and_leaves_parent_unchanged() {
    let executable = std::env::current_exe().unwrap();
    let inherited = [
        executable.parent().unwrap().to_owned(),
        std::env::temp_dir().canonicalize().unwrap(),
    ];
    assert_ne!(inherited[0], inherited[1]);
    let directory_before = std::env::current_dir().unwrap();
    let core_before = getrlimit(Resource::RLIMIT_CORE).unwrap();
    for directory in inherited {
        assert_ne!(directory, Path::new("/"));
        let mut command = Command::new(&executable);
        command.args(arguments()).current_dir(directory);
        let (output, timed_out) = process::run(command, false, false).unwrap();
        assert!(!timed_out, "worker entry child exceeded its deadline");
        assert!(
            output.status.success(),
            "worker entry child failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty());
        assert_eq!(std::env::current_dir().unwrap(), directory_before);
        assert_eq!(getrlimit(Resource::RLIMIT_CORE).unwrap(), core_before);
    }
}

#[test]
#[ignore = "run only as the supervised exact child of the worker entry journey"]
fn entry_child() {
    // Never change a broad test runner's process-wide cwd or resource limits.
    let actual: Vec<_> = std::env::args_os().skip(1).collect();
    assert_eq!(actual, arguments());
    assert_ne!(std::env::current_dir().unwrap(), Path::new("/"));

    // The harness arguments must be rejected before null stdin is read. The
    // same production entry must first install both startup protections.
    assert_eq!(super::run(), Err("worker_arguments_invalid"));
    assert_eq!(getrlimit(Resource::RLIMIT_CORE).unwrap(), (0, 0));
    assert_eq!(std::env::current_dir().unwrap(), Path::new("/"));

    let resources = [
        Resource::RLIMIT_CORE,
        Resource::RLIMIT_FSIZE,
        Resource::RLIMIT_NOFILE,
        Resource::RLIMIT_CPU,
        Resource::RLIMIT_NPROC,
    ];
    let before = resources.map(|resource| getrlimit(resource).unwrap());
    // Linux/macOS reject a non-socket launcher before frame reading; other Unix
    // paths reject null stdin at their first read. Both must first lower limits.
    let expected = if cfg!(any(target_os = "linux", target_os = "macos")) {
        "worker_limits_unavailable"
    } else {
        "worker_protocol"
    };
    assert_eq!(super::invocation::run(), Err(expected));
    for ((resource, (soft, hard)), ceiling) in
        resources.into_iter().zip(before).zip([0, 0, 32, 2, 0])
    {
        let hard = hard.min(ceiling);
        assert_eq!(getrlimit(resource).unwrap(), (soft.min(hard), hard));
    }
}
