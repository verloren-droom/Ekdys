#![cfg(windows)]

use ekdys_private::inherited_pipes::input_pipe;
use ekdys_server::authorization::control::sign_control;
use std::{
    io::Write,
    process::{Command, Stdio},
    thread,
};

#[path = "support/windows_child.rs"]
mod windows_child;

#[test]
fn signer_accepts_the_direct_launchers_private_pipe_and_refuses_other_stdin() {
    let request = serde_json::json!({
        "administrator": "administrator:owner",
        "nonce": "11".repeat(32),
        "configurationHash": "22".repeat(32),
    })
    .to_string();
    let seed = [9; 32];
    let expected = serde_json::to_value(sign_control(&seed, &request).unwrap()).unwrap();

    for stdin in [Stdio::null(), Stdio::piped()] {
        let child = signer().stdin(stdin).spawn().unwrap();
        let output = windows_child::finish(child);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert_eq!(
            String::from_utf8(output.stderr).unwrap().trim(),
            "signing_input_requires_pipe"
        );
    }

    let (reader, mut writer) = input_pipe().unwrap();
    let child = signer().stdin(Stdio::from(reader)).spawn().unwrap();
    let output = thread::scope(|threads| {
        let send = threads.spawn(move || {
            writer.write_all(&seed)?;
            writer.write_all(request.as_bytes())?;
            // Windows keeps the verified server endpoint connected until all
            // submitted bytes are consumed. Dropping it then supplies EOF.
            writer.sync_all()
        });
        // If the child stalls, kill and reap it before joining the writer.
        // Closing the child endpoint releases a pending pipe flush.
        let output = windows_child::finish(child);
        send.join().unwrap().unwrap();
        output
    });
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let proof = serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap();
    assert_eq!(proof, expected);
}

fn signer() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg("--sign-control")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}
