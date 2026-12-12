//! Bounded framed messages shared by the CLI's private account commands.

use super::account_transport::{Transport, with_channel};
use ekdys_cli::{
    server_channel::{LocalCipher, MAX_MESSAGE_BYTES},
    server_profile::ServerProfile,
};
use ekdys_core::encoding::parse_hex;
use serde::Deserialize;
#[cfg(unix)]
use std::ffi::OsString;
use std::io::{self, Read, Write};
use zeroize::Zeroizing;

pub(super) fn with_public_channel(
    expected: &str,
    run: impl FnOnce(&LocalCipher, &mut dyn Transport) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    if parse_hex::<32>(expected).is_none_or(|value| value == [0; 32]) {
        return Err("server_arguments_invalid");
    }
    with_channel(|channel| {
        let cipher = LocalCipher::new(read_root(channel)?, expected)?;
        run(&cipher, channel)
    })
}

pub(super) fn secret_text<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Zeroizing<String>, D::Error> {
    String::deserialize(deserializer).map(Zeroizing::new)
}
pub(super) fn optional_secret<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Zeroizing<String>>, D::Error> {
    secret_text(deserializer).map(Some)
}
#[cfg(unix)]
pub(super) fn text(value: &OsString) -> Result<&str, &'static str> {
    value.to_str().ok_or("server_arguments_invalid")
}

pub(super) fn selected_public_profile(
    profile: &str,
    requested: &str,
    expected: &str,
) -> Result<ServerProfile, &'static str> {
    let server = ServerProfile::parse_public(profile.as_bytes())?;
    if expected != requested || server.connection_reference()["connectionSha256"] != expected {
        return Err("server_origin_mismatch");
    }
    Ok(server)
}
pub(super) fn input_error(error: io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::TimedOut => "server_deadline_exceeded",
        _ => "server_channel_failed",
    }
}
pub(super) fn deliver(
    channel: &mut (impl Write + ?Sized),
    cipher: &LocalCipher,
    tag: u8,
    value: &impl serde::Serialize,
) -> Result<(), &'static str> {
    let json = Zeroizing::new(serde_json::to_vec(value).map_err(|_| "server_result_invalid")?);
    deliver_bytes(channel, cipher, tag, json)
}
pub(super) fn deliver_bytes(
    channel: &mut (impl Write + ?Sized),
    cipher: &LocalCipher,
    tag: u8,
    payload: Zeroizing<Vec<u8>>,
) -> Result<(), &'static str> {
    let body = cipher.seal(tag, payload)?;
    let mut header = [tag; 5];
    header[1..].copy_from_slice(&(body.len() as u32).to_be_bytes());
    channel
        .write_all(&header)
        .and_then(|()| channel.write_all(&body))
        .and_then(|()| channel.flush())
        .map_err(input_error)
}
// One shape check for every confidential local command. Typed structs alone
// also accept positional arrays in serde, which are not part of this protocol.
pub(super) fn parse_request<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, &'static str> {
    serde_json::from_slice::<ekdys_core::JsonObject<T>>(bytes)
        .map(|ekdys_core::JsonObject(value)| value)
        .map_err(|_| "server_request_invalid")
}
pub(super) fn request(
    channel: &mut (impl Read + ?Sized),
    cipher: &LocalCipher,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let mut length = [0; 4];
    channel.read_exact(&mut length).map_err(input_error)?;
    request_body(channel, cipher, length)
}
pub(super) fn request_body(
    channel: &mut (impl Read + ?Sized),
    cipher: &LocalCipher,
    length: [u8; 4],
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let length = u32::from_be_bytes(length) as usize;
    if length <= 48 || length > MAX_MESSAGE_BYTES + 48 {
        return Err("server_channel_invalid");
    }
    let mut envelope = vec![0; length];
    channel.read_exact(&mut envelope).map_err(input_error)?;
    cipher.open(0, &envelope)
}
pub(super) fn read_root(
    channel: &mut (impl Read + ?Sized),
) -> Result<Zeroizing<[u8; 32]>, &'static str> {
    let mut root = Zeroizing::new([0; 32]);
    channel.read_exact(root.as_mut()).map_err(input_error)?;
    Ok(root)
}
