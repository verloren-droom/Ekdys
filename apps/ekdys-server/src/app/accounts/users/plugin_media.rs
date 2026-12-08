//! Optional listener assembly over the original private account channel.
use super::*;
use ekdys_core::encoding::parse_hex;
use ekdys_media::MediaRuntime;
use ekdys_peer::{Control, Listener, account::media::PLUGIN_SCOPE};
use ekdys_server::accounts::users::PluginMediaEndpoint;

pub(in crate::app) fn prepare(args: &[OsString]) -> Result<PluginMediaEndpoint, &'static str> {
    let [users, deployment, hash, user, worker, backend, backend_hash] = args else {
        return Err("account_input_invalid");
    };
    for value in [deployment, hash, backend_hash] {
        if parse_hex::<32>(text(value)?).is_none_or(|value| value == [0; 32]) {
            return Err("account_input_invalid");
        }
    }
    if text(user)?
        .strip_prefix("user:")
        .and_then(parse_hex::<16>)
        .is_none_or(|value| value == [0; 16])
    {
        return Err("account_input_invalid");
    }
    // Runtime files are selected independently; the Linux runtime performs its
    // existing digest/identity/OS checks before consuming untrusted media.
    let runtime = MediaRuntime {
        worker: std::path::absolute(worker).map_err(|_| "media_runtime_invalid")?,
        backend: std::path::absolute(backend).map_err(|_| "media_runtime_invalid")?,
        backend_sha256: parse_hex(text(backend_hash)?).ok_or("media_runtime_invalid")?,
    };
    let input = io::stdin();
    let mut channel = Channel::new(input.as_fd())?;
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(channel.deadline, &cancelled);
    let mut key = Zeroizing::new([0; 32]);
    channel.read_exact(&mut *key).map_err(input_error)?;
    let mut directory = UserDirectory::open(
        Path::new(users),
        text(deployment)?,
        text(hash)?,
        UserDirectoryKey::new(key)?,
        &control,
    )?;
    let prepared = (|| {
        current::bind(&mut directory, &mut channel, &control)?;
        let selected = directory.select_user(text(user)?, &control)?;
        let mut header = [0; 38];
        channel.read_exact(&mut header).map_err(input_error)?;
        let address = std::net::SocketAddrV4::new(
            std::net::Ipv4Addr::new(header[0], header[1], header[2], header[3]),
            u16::from_be_bytes([header[4], header[5]]),
        );
        let pairing = read_pairing(&mut channel, &header[6..], PLUGIN_SCOPE)?;
        let admission = directory.connection_admission()?;
        let listener = Listener::bind(
            address,
            &Control::new(channel.started, &|| false).with_deadline(channel.deadline),
        )?
        .with_admission(admission.clone());
        send(
            &mut channel,
            &serde_json::json!({"state":"media-ready", "address":listener.local_addr()?.to_string(), "instance":directory.authority_instance()?}),
        )?;
        Ok((selected, pairing, listener, admission))
    })();
    match prepared {
        Ok((selected, pairing, listener, admission)) => Ok(PluginMediaEndpoint {
            admission,
            directory,
            selected,
            pairing,
            listener,
            runtime,
        }),
        Err(code) => close(directory, Err(code)).and(Err(code)),
    }
}
