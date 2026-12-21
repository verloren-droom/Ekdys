#![cfg(unix)]

use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

#[path = "../../../tests/support/process.rs"]
mod process;

const CLI: &str = env!("CARGO_BIN_EXE_ekdys-cli");

fn run(arguments: &[&Path], broken_stdout: bool, broken_stderr: bool) -> (Output, bool) {
    let mut command = Command::new(CLI);
    command.args(arguments);
    process::run(command, broken_stdout, broken_stderr)
        .expect("CLI child and output must be supervised and reaped")
}

#[test]
fn cli_output_failures_return_explicit_errors_and_fresh_instances_recover() {
    let package =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/probe-js");
    let widget =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/widget-js");
    let cases: [(&[&Path], &str); 3] = [
        (&[], "Ekdys M1 local host: 0 plugins;"),
        (
            &[Path::new("inspect"), &package],
            "Allowed M1 package: dev.ekdys.probe-js ",
        ),
        (
            &[Path::new("widget-fixture"), &widget],
            "M1 widget probe: state/view/action round trip completed;",
        ),
    ];
    // Complete and reap every owned child before reporting the failing case.
    let completed = cases.map(|(arguments, expected)| {
        (
            run(arguments, false, false),
            run(arguments, true, false),
            run(arguments, false, false),
            expected,
        )
    });
    let (broken_diagnostic, diagnostic_timeout) = run(&[Path::new("unknown-command")], false, true);
    let (broken_both, both_timeout) = run(&[], true, true);
    let (recovered, recovered_timeout) = run(&[], false, false);

    assert!(!diagnostic_timeout && !both_timeout && !recovered_timeout);
    for (
        (normal, normal_timeout),
        (broken, broken_timeout),
        (restored, restored_timeout),
        expected,
    ) in completed
    {
        assert!(!normal_timeout && !broken_timeout && !restored_timeout);
        for (phase, output) in [("initial", normal), ("recovered", restored)] {
            assert!(
                output.status.success(),
                "{phase} {expected:?} exited with {}, stderr: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(output.stderr.is_empty());
            assert!(
                String::from_utf8(output.stdout)
                    .unwrap()
                    .starts_with(expected)
            );
        }
        assert_eq!(
            broken.status.code(),
            Some(1),
            "closed stdout must return a static error, stderr: {}",
            String::from_utf8_lossy(&broken.stderr)
        );
        assert!(broken.stdout.is_empty());
        assert_eq!(broken.stderr, b"terminal_unavailable\n");
    }
    // The consumer of stderr is gone, so only the terminal status is observable.
    assert_eq!(broken_diagnostic.status.code(), Some(1));
    assert!(broken_diagnostic.stdout.is_empty());
    assert_eq!(broken_both.status.code(), Some(1));
    assert!(recovered.status.success());
    assert!(recovered.stderr.is_empty());
    assert!(
        String::from_utf8(recovered.stdout)
            .unwrap()
            .starts_with("Ekdys M1 local host:")
    );
}
