use super::*;
use ring::signature::{Ed25519KeyPair, KeyPair};
use zeroize::Zeroizing;

// RFC 8032 test 1: a public synthetic fixture, shared with the Python journeys.
pub(super) const PROVIDER_SEED: [u8; 32] = [
    0x9d, 0x61, 0xb1, 0x9d, 0xef, 0xfd, 0x5a, 0x60, 0xba, 0x84, 0x4a, 0xf4, 0x92, 0xec, 0x2c, 0xc4,
    0x44, 0x49, 0xc5, 0x69, 0x7b, 0x32, 0x69, 0x19, 0x70, 0x3b, 0xac, 0x03, 0x1c, 0xae, 0x7f, 0x60,
];
const REQUEST: &[u8] = b"startup_provider_request ";

pub(super) fn protected(arguments: &[OsString]) -> bool {
    arguments
        .iter()
        .any(|value| value == "--startup-credentials")
        || matches!(
            arguments.first().and_then(|value| value.to_str()),
            Some(
                "--update-startup-expectations"
                    | "--update-startup-storage"
                    | "--rewrap-startup-credentials"
                    | "--rewrap-startup-recovery"
                    | "--prepare-startup-recovery"
                    | "--recover-startup-credentials"
                    | "--publish-startup-storage"
                    | "--retire-startup-snapshot"
            )
        )
}

pub(super) fn public_key() -> String {
    hex(Ed25519KeyPair::from_seed_unchecked(&PROVIDER_SEED)
        .unwrap()
        .public_key()
        .as_ref())
}

/// Rebuild only this test command before configuring its standard streams.
/// Its explicit environment and working directory remain owned by the caller.
pub(super) fn command(command: Command) -> Command {
    let arguments: Vec<_> = command.get_args().map(OsStr::to_os_string).collect();
    if !protected(&arguments) {
        return command;
    }
    let mut authenticated = Command::new(command.get_program());
    authenticated
        .arg(&arguments[0])
        .arg("--startup-provider")
        .arg(public_key())
        .args(&arguments[1..]);
    for (name, value) in command.get_envs() {
        match value {
            Some(value) => {
                authenticated.env(name, value);
            }
            None => {
                authenticated.env_remove(name);
            }
        }
    }
    if let Some(directory) = command.get_current_dir() {
        authenticated.current_dir(directory);
    }
    authenticated
}

pub(super) fn request(line: &[u8]) -> [u8; 112] {
    let value = line
        .strip_prefix(REQUEST)
        .unwrap()
        .strip_suffix(b"\n")
        .unwrap();
    assert_eq!(value.len(), 224);
    let mut request = [0; 112];
    for (pair, byte) in value.as_chunks::<2>().0.iter().zip(&mut request) {
        let digit = |value| match value {
            b'0'..=b'9' => value - b'0',
            b'a'..=b'f' => value - b'a' + 10,
            _ => panic!("provider request must be lowercase hexadecimal"),
        };
        *byte = digit(pair[0]) * 16 + digit(pair[1]);
    }
    assert_eq!(&request[..8], b"EKDYSREQ");
    assert!((1..=5).contains(&request[8]));
    assert_eq!(&request[9..16], &[0; 7]);
    request
}

pub(super) fn nonce(line: &[u8]) -> [u8; 32] {
    let request = request(line);
    let mut nonce = [0; 32];
    nonce.copy_from_slice(&request[80..112]);
    nonce
}

pub(super) fn sign(template: &[u8], challenge: &[u8]) -> Zeroizing<Vec<u8>> {
    sign_with_seed(template, challenge, &PROVIDER_SEED)
}

pub(super) fn sign_with_seed(
    template: &[u8],
    challenge: &[u8],
    seed: &[u8; 32],
) -> Zeroizing<Vec<u8>> {
    let nonce = nonce(challenge);
    if template.len() < 96 {
        return Zeroizing::new(template.to_vec());
    }
    let mut response = Zeroizing::new(Vec::with_capacity(template.len() + 96));
    response.extend_from_slice(&template[..96]);
    response.extend_from_slice(&nonce);
    let mut message = Zeroizing::new(b"ekdys-startup-provider-response\0".to_vec());
    message.extend_from_slice(&response);
    let signature = Ed25519KeyPair::from_seed_unchecked(seed)
        .unwrap()
        .sign(&message);
    response.extend_from_slice(signature.as_ref());
    response.extend_from_slice(&template[96..]);
    response
}

pub(super) fn challenge(
    owner: &mut ChildOwner,
    offset: &mut usize,
    deadline: Instant,
) -> Option<Vec<u8>> {
    while let Some(line) = owner.stdout_line_after(offset, deadline).unwrap() {
        if line.starts_with(REQUEST) {
            nonce(&line);
            return Some(line);
        }
    }
    None
}

pub(super) fn remove_challenge(output: &mut Output, challenge: Option<&[u8]>) {
    let Some(challenge) = challenge else {
        return;
    };
    let positions: Vec<_> = output
        .stdout
        .windows(challenge.len())
        .enumerate()
        .filter_map(|(offset, bytes)| (bytes == challenge).then_some(offset))
        .collect();
    assert_eq!(
        positions.len(),
        1,
        "exact captured provider challenge must occur once"
    );
    output
        .stdout
        .drain(positions[0]..positions[0] + challenge.len());
}
