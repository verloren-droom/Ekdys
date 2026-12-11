//! Private local consumer of the shared server-authoritative mailbox protocol.
use super::*;
use crate::terminal::registration::exchange;
use ekdys_cli::servers::ServerAccess;
use ekdys_peer::account::email;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start<'a> {
    server: &'a str,
    #[serde(borrow)]
    request: ekdys_core::JsonObject<email::Request<'a>>,
    #[serde(deserialize_with = "secret_text")]
    chain: Zeroizing<String>,
    #[serde(deserialize_with = "secret_text")]
    key: Zeroizing<String>,
}
pub(super) fn run(
    path: &Path,
    profile: &str,
    expected: &str,
    key: RegistryKey,
    cipher: &LocalCipher,
    channel: &mut LocalChannel<'_>,
) -> Result<(), &'static str> {
    let payload = request(channel, cipher)?;
    let start: Start<'_> = parse_request(&payload)?;
    start.request.0.validate()?;
    let idle = channel.idle_observer();
    let cancelled = || !idle();
    let initial = Control::new(channel.deadline, &cancelled);
    let registry = Registry::open(path, profile, expected, key, &initial)?;
    let result = exchange(cipher, channel, |control, code, confirm, finished| {
        registry.email_account(
            ServerAccess {
                server: start.server,
                chain: start.chain.as_bytes(),
                key: Zeroizing::new(start.key.as_bytes().to_vec()),
            },
            &start.request.0,
            control,
            code,
            confirm,
            finished,
        )
    });
    match (result, registry.close()) {
        (result, Ok(())) => result,
        (Err(error), Err(_)) if error.contains("unknown") => {
            Err("server_registry_unknown_cleanup_failed")
        }
        (_, Err(_)) => Err("server_registry_cleanup_failed"),
    }
}
