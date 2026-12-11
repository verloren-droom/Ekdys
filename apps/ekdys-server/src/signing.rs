//! Offline signing with a caller-owned, bounded secret input.

use crate::write_stdout;
use ekdys_server::{
    SignatureProof,
    authorization::control::{MAX_CONTROL_REQUEST_BYTES, sign_control},
    bootstrap::credentials::{MAX_PAYLOAD_BYTES, sign_bootstrap},
    pipe_input,
};
use std::ffi::OsString;
use zeroize::Zeroizing;

pub(crate) fn run(arguments: &[OsString]) -> Option<Result<(), &'static str>> {
    let [mode] = arguments else {
        return None;
    };
    match mode.to_str()? {
        "--sign-bootstrap" => Some(sign::<{ 32 + MAX_PAYLOAD_BYTES + 1 }>(
            sign_bootstrap,
            "bootstrap_signing_failed",
        )),
        "--sign-control" => Some(sign::<{ 32 + MAX_CONTROL_REQUEST_BYTES + 1 }>(
            sign_control,
            "control_signing_failed",
        )),
        _ => None,
    }
}

fn sign<const BYTES: usize>(
    sign: fn(&[u8; 32], &str) -> Result<SignatureProof, &'static str>,
    encoding_failed: &'static str,
) -> Result<(), &'static str> {
    let mut input = Zeroizing::new([0u8; BYTES]);
    let size = pipe_input::read_bounded(
        input.as_mut(),
        [
            "signing_input_unavailable",
            "signing_input_requires_pipe",
            "invalid_signing_input",
        ],
        33,
    )?;
    let seed = input[..32]
        .try_into()
        .map_err(|_| "invalid_signing_input")?;
    let payload = std::str::from_utf8(&input[32..size]).map_err(|_| "invalid_signing_input")?;
    let signature = sign(seed, payload)?;
    let encoded = serde_json::to_string(&signature).map_err(|_| encoding_failed)?;
    write_stdout(format_args!("{encoded}\n"))
}
