use super::*;
use crate::control::{ControlInput, ControlRead};
use ekdys_private::inherited_pipes::{exit_notification, input_pipe};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[path = "../../../tests/support/windows_child.rs"]
mod windows_child;

#[test]
fn inherited_pipe_and_owner_signal_use_the_shared_control_reader() {
    let (reader, mut writer) = input_pipe().unwrap();
    writer.write_all(b"yes\n\xff\0\nmetrics\nquit\n").unwrap();
    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "control::windows::tests::read_control_child",
        ])
        .stdin(Stdio::from(reader))
        .spawn()
        .unwrap();
    // Keep the writer open while the child reads a prefetched command and
    // checks an owner exit. EOF must not be necessary for either action.
    let output = windows_child::finish(child);
    drop(writer);
    assert!(output.status.success());
}

#[test]
#[ignore = "run as the direct child of the native control fixture"]
fn read_control_child() {
    let mut control = ControlInput::new(InheritedInput::stdin().unwrap());
    let (exit, lifetime) = exit_notification().unwrap();
    let owners = [&exit];
    assert_eq!(
        control.read_line(&owners),
        Ok(ControlRead::Line("yes".into()))
    );
    assert_eq!(
        *control.read_secret_frame::<3>(&owners).unwrap().unwrap(),
        [255, 0, 10]
    );
    assert_eq!(
        control.read_line(&owners),
        Ok(ControlRead::Line("metrics".into()))
    );
    drop(lifetime);
    assert_eq!(control.read_line(&owners), Ok(ControlRead::OwnerExited));
    control.clear_buffer();
}
