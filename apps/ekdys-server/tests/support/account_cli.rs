//! Private CLI channel and registry setup for real account-process tests.
use super::{ChildOwner, OutputMode};
use ekdys_private::envelope::ConfidentialKey;
use std::{
    io::{self, Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::Path,
    process::{Command, Output, Stdio},
    time::Duration,
};
use zeroize::Zeroizing;

pub(crate) const PROFILE: [u8; 32] = [0x11; 32];
fn cipher(tag: u8) -> (ConfidentialKey, Vec<u8>) {
    let mut domain = b"Ekdys server local configuration\0\x01".to_vec();
    domain.push(tag);
    (ConfidentialKey::new(Zeroizing::new([9; 32])), domain)
}
pub(crate) fn send(channel: &mut UnixStream, value: &serde_json::Value) {
    send_bytes(channel, Zeroizing::new(serde_json::to_vec(value).unwrap()));
}
pub(crate) fn send_bytes(channel: &mut UnixStream, mut plain: Zeroizing<Vec<u8>>) {
    send_bound(channel, &mut plain, &PROFILE);
}
pub(crate) fn send_bound(channel: &mut UnixStream, plain: &mut [u8], profile: &[u8; 32]) {
    let mut envelope = vec![0; plain.len() + 48];
    let (cipher, domain) = cipher(0);
    cipher
        .seal_payload(&domain, profile, plain, &mut envelope)
        .unwrap();
    channel
        .write_all(&(envelope.len() as u32).to_be_bytes())
        .unwrap();
    channel.write_all(&envelope).unwrap();
}
pub(crate) fn receive(channel: &mut UnixStream, tag: u8) -> io::Result<serde_json::Value> {
    Ok(serde_json::from_slice(&receive_bytes(channel, tag)?).unwrap())
}
pub(crate) fn receive_bytes(channel: &mut UnixStream, tag: u8) -> io::Result<Zeroizing<Vec<u8>>> {
    receive_bound(channel, tag, &PROFILE)
}
pub(crate) fn receive_bound(
    channel: &mut UnixStream,
    tag: u8,
    profile: &[u8; 32],
) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut header = [0; 5];
    channel.read_exact(&mut header)?;
    assert_eq!(header[0], tag);
    let length = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
    assert!((49..=131120).contains(&length));
    let mut envelope = vec![0; length];
    channel.read_exact(&mut envelope)?;
    assert!(!envelope.windows(7).any(|v| v == b"https://"));
    let mut plain = Zeroizing::new(vec![0; length - 32]);
    let (cipher, domain) = cipher(tag);
    let body = cipher
        .open_payload(&domain, profile, &envelope, &mut plain)
        .unwrap();
    Ok(Zeroizing::new(body.to_vec()))
}
pub(crate) fn cli_start(
    cli: &Path,
    path: &Path,
    op: &str,
    hash: Option<&str>,
) -> (ChildOwner, UnixStream) {
    let mut command = Command::new(cli);
    command
        .args(["server", op])
        .arg(path)
        .arg(ekdys_core::encoding::encode_hex(&PROFILE));
    if let Some(hash) = hash {
        command.arg(hash);
    }
    start_local(command)
}
pub(crate) fn start_local(mut command: Command) -> (ChildOwner, UnixStream) {
    let (mut channel, input) = UnixStream::pair().unwrap();
    channel
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    channel
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    command.stdin(Stdio::from(OwnedFd::from(input)));
    let child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    channel.write_all(&[9; 32]).unwrap();
    (child, channel)
}
pub(crate) fn end(child: ChildOwner, success: bool) -> Output {
    let (output, timedout) = child.finish(Duration::from_secs(17)).unwrap();
    assert!(!timedout);
    assert!(
        output.stdout.is_empty(),
        "no identity/configuration on stdout"
    );
    assert_eq!(
        output.status.success(),
        success,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    if success {
        assert!(output.stderr.is_empty());
    }
    output
}
pub(crate) fn change(
    cli: &Path,
    path: &Path,
    hash: Option<&str>,
    value: Option<serde_json::Value>,
) -> String {
    let (child, mut channel) = cli_start(
        cli,
        path,
        if hash.is_some() { "change" } else { "init" },
        hash,
    );
    if let Some(value) = value {
        send(&mut channel, &value);
    }
    let candidate = match receive(&mut channel, 1) {
        Ok(candidate) => candidate,
        Err(error) => {
            let output = end(child, false);
            panic!(
                "configuration response: {error}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    };
    channel
        .write_all(
            &ekdys_core::encoding::parse_hex::<32>(candidate["sha256"].as_str().unwrap()).unwrap(),
        )
        .unwrap();
    assert_eq!(receive(&mut channel, 2).unwrap(), candidate);
    end(child, true);
    candidate["sha256"].as_str().unwrap().into()
}
