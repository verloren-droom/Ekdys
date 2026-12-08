//! Exercise the offline paths of the built or installed package update command.
use serde_json::{Value, json};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, symlink as link_file};
#[cfg(windows)]
use std::os::windows::fs::symlink_file as link_file;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn check(argument: &Path, expected: Option<&str>) -> Output {
    let cli = std::env::var_os("EKDYS_TEST_INSTALLED_CLI").map_or_else(
        || PathBuf::from(env!("CARGO_BIN_EXE_ekdys-cli")),
        PathBuf::from,
    );
    Command::new(cli)
        .args(["package", "check-update"])
        .arg(argument)
        .args(expected.into_iter().flat_map(|digest| ["--sha256", digest]))
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn expect_status(output: Output, status: &str) {
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({ "status": status })
    );
}

fn expect_rejection(output: Output, diagnostic: &str) {
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr).trim_end(),
        diagnostic
    );
}

#[test]
fn check_build_directory_rejects_receipts_and_recovers_without_writing() {
    let path = std::env::temp_dir().join(format!("Ekdys 插件更新 {}", std::process::id()));
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    builder.create(&path).unwrap();
    let directory = Scratch(path);
    let package = &directory.0;
    let check_directory = || check(package, None);
    let help = check(Path::new("--help"), None);
    assert!(help.status.success(), "{help:?}");
    assert!(String::from_utf8_lossy(&help.stdout).contains("package check-update PACKAGE_DIR"));

    let manifest = package.join("plugin.json");
    let script = package.join("plugin.js");
    let receipt = package.join("source.json");
    let source = include_str!("../../../tests/fixtures/plugins/probe-js/plugin.js");
    let mut record: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/plugins/probe-js/plugin.json"
    ))
    .unwrap();
    record.as_object_mut().unwrap().remove("repository");
    fs::write(&manifest, record.to_string()).unwrap();
    fs::write(&script, source).unwrap();
    expect_status(check_directory(), "plugin_update_unavailable");

    record["repository"] = json!("https://gitlab.com/example/plugin");
    let contents = record.to_string();
    fs::write(&manifest, &contents).unwrap();
    let original = ekdys_package::package_sha256(&contents, source).unwrap();
    expect_status(
        check(package, Some(&original)),
        "plugin_update_unsupported_repository",
    );
    expect_rejection(
        check(&package.join("missing"), Some("invalid")),
        "package_reference_invalid",
    );

    fs::write(&script, format!("{source}\n")).unwrap();
    expect_rejection(
        check(package, Some(&original)),
        "package_reference_mismatch",
    );
    fs::write(&script, source).unwrap();

    #[cfg(unix)]
    let (regular_diagnostic, link_diagnostic) =
        ("package_receipt_invalid", "package_file_rejected");
    #[cfg(windows)]
    let (regular_diagnostic, link_diagnostic) = (
        "package_operation_unavailable",
        "package_operation_unavailable",
    );
    fs::write(&receipt, "{}").unwrap();
    expect_rejection(check_directory(), regular_diagnostic);
    assert_eq!(fs::read_to_string(&receipt).unwrap(), "{}");
    fs::remove_file(&receipt).unwrap();

    let missing = package.join("missing.json");
    link_file(missing, &receipt).unwrap();
    expect_rejection(check_directory(), link_diagnostic);
    assert!(fs::symlink_metadata(&receipt).unwrap().is_symlink());
    fs::remove_file(&receipt).unwrap();

    expect_status(check_directory(), "plugin_update_unsupported_repository");
    assert_eq!(fs::read_to_string(&manifest).unwrap(), contents);
    assert_eq!(fs::read_to_string(&script).unwrap(), source);
    assert_eq!(fs::read_dir(package).unwrap().count(), 2);
}
