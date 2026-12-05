//! Require an independently activated directory before opening account listeners.
use super::*;
use ekdys_peer::current::Client;

pub(super) fn bind(
    owner: &mut UserDirectory,
    channel: &mut Channel<'_>,
    control: &MailControl<'_>,
) -> Result<(), &'static str> {
    let selected = owner.selection()?;
    let current = owner.current_selection(control)?;
    send(
        channel,
        &serde_json::json!({
            "state": "activation-required",
            "instance": owner.authority_instance()?,
            "revision": selected.revision(),
            "recordHash": selected.record_hash(),
            "currentRevision": current.revision,
            "currentHash": encode_hex(&current.hash),
        }),
    )?;
    owner.bind_current_authority(client(channel)?, control)
}

pub(in crate::app::accounts) fn client(channel: &mut Channel<'_>) -> Result<Client, &'static str> {
    Client::read_local(channel)
}
