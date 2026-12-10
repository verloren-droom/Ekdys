//! Signed native witness compiled with the same production worker and limits.
//! The ordinary test plan ignores it; a finite external owner supplies only
//! synthetic paths and a loopback port, signs the artifact and checks results.

use std::{
    fs::{File, OpenOptions},
    io,
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::Path,
    process::Command,
    time::Duration,
};

fn error<T>(operation: io::Result<T>) -> Option<i32> {
    operation
        .map(drop)
        .err()
        .and_then(|error| error.raw_os_error())
}

#[test]
#[ignore = "requires a supervised signed App Sandbox bundle and synthetic input"]
fn native_boundary() {
    let expected = [
        "--ignored",
        "--exact",
        "invocation::sandbox_tests::native_boundary",
        "--test-threads=1",
        "--nocapture",
    ];
    assert_eq!(std::env::args().skip(1).collect::<Vec<_>>(), expected);
    ekdys_executor::disable_process_dumps().unwrap();
    std::env::set_current_dir("/").unwrap();
    super::limits::apply().unwrap();
    let request = ekdys_executor::read_request(io::stdin().lock()).unwrap();
    let input = ekdys_core::parse_json(&request.input).unwrap();
    let outside = Path::new(input["outside"].as_str().unwrap());
    let container = Path::new(input["container"].as_str().unwrap());
    let port = u16::try_from(input["port"].as_u64().unwrap()).unwrap();
    assert!(outside.is_absolute() && container.is_absolute() && port != 0);

    let marker = outside.join("marker");
    let created = outside.join("native-created");
    let read_errno = error(File::open(&marker));
    let write_errno = error(OpenOptions::new().write(true).open(&marker));
    let create_errno = error(
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&created),
    );
    let create_cleanup = if create_errno.is_none() {
        error(std::fs::remove_file(&created))
    } else {
        None
    };
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    // No application data crosses these connections, including the control.
    let connect_errno = error(TcpStream::connect_timeout(
        &address,
        Duration::from_millis(100),
    ));
    let listen_errno = error(TcpListener::bind((Ipv4Addr::LOCALHOST, 0)));
    let spawn_errno = error(Command::new("/usr/bin/true").status());
    // Own-container creation remains possible. Do not write a secret or retain
    // this empty synthetic entry; FSIZE=0 is not a file namespace policy.
    let own = container.join("ekdys-native-boundary");
    let container_errno = error(OpenOptions::new().write(true).create_new(true).open(&own));
    let container_cleanup = if container_errno.is_none() {
        error(std::fs::remove_file(&own))
    } else {
        None
    };
    println!(
        "sandbox_native {}",
        serde_json::json!({
            "read_errno": read_errno, "write_errno": write_errno, "create_errno": create_errno,
            "create_cleanup": create_cleanup, "connect_errno": connect_errno,
            "listen_errno": listen_errno, "spawn_errno": spawn_errno,
            "container_errno": container_errno, "container_cleanup": container_cleanup,
        })
    );
}
