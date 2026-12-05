//! Structured encrypted media result; no pixels, password or paths on stdout.
use super::*;
use ekdys_cli::servers::PasswordLogin;
use ekdys_peer::account::{media, password::UserSelection};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Account<'a> {
    package: &'a str,
    instance: &'a str,
    authority: &'a str,
    deployment: &'a str,
    user: &'a str,
    #[serde(deserialize_with = "secret_text")]
    password: Zeroizing<String>,
    #[serde(deserialize_with = "secret_text")]
    chain: Zeroizing<String>,
    #[serde(deserialize_with = "secret_text")]
    key: Zeroizing<String>,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum PreviewRequest {
    Record {
        record: String,
        revision: String,
        profile: String,
    },
    Plugin {
        #[serde(deserialize_with = "secret_text")]
        request: Zeroizing<String>,
    },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request<'a> {
    #[serde(borrow)]
    account: ekdys_core::JsonObject<Account<'a>>,
    preview: ekdys_core::JsonObject<PreviewRequest>,
}
enum Selected {
    Record(media::Request),
    Plugin(media::PluginRequest),
}
impl PreviewRequest {
    fn select(self) -> Result<Selected, &'static str> {
        match self {
            Self::Plugin { request } => {
                media::PluginRequest::new(request.to_string()).map(Selected::Plugin)
            }
            Self::Record {
                record,
                revision,
                profile,
            } => {
                let revision = revision
                    .parse::<u64>()
                    .ok()
                    .filter(|r| r.to_string() == revision)
                    .ok_or("peer_media_selection_invalid")?;
                media::Request::new(
                    &record,
                    revision,
                    match profile.as_str() {
                        "rgba" => media::Profile::Rgba,
                        "pcm" => media::Profile::Pcm,
                        _ => return Err("peer_media_selection_invalid"),
                    },
                )
                .map(Selected::Record)
            }
        }
    }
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
    let request: Request<'_> = parse_request(&payload)?;
    let selected = request.preview.0.select()?;
    let request = request.account.0;
    let user = UserSelection::new(request.authority, request.deployment, request.user)?;
    let package = Package::read(Path::new(request.package))?;
    let idle = channel.idle_observer();
    let cancelled = || !idle();
    let control = Control::new(channel.deadline, &cancelled);
    let registry = Registry::open(path, profile, expected, key, &control)?;
    let login = PasswordLogin {
        package: &package,
        instance: request.instance,
        selection: &user,
        password: request.password,
        chain: request.chain.as_bytes(),
        key: Zeroizing::new(request.key.as_bytes().to_vec()),
    };
    let plugin = matches!(selected, Selected::Plugin(_));
    let finished = |outcome: Result<media::Output, media::Failure>,
                    current: &dyn Fn() -> Result<(), &'static str>| {
        current()?;
        let (body, rejected) = match outcome {
            Ok(output) => {
                let selection = output.selection().bytes();
                let bytes = output.into_bytes();
                let mut body = Zeroizing::new(Vec::with_capacity(bytes.len() + 1));
                body.push(1);
                if plugin {
                    body.push(selection.len() as u8);
                    body.extend(selection);
                }
                body.extend_from_slice(&bytes);
                (body, false)
            }
            Err(error) => (Zeroizing::new(error.bytes()?), true),
        };
        let envelope = cipher.seal(2, body)?;
        current()?;
        channel
            .write_all(&[2])
            .and_then(|()| channel.write_all(&(envelope.len() as u32).to_be_bytes()))
            .and_then(|()| channel.write_all(&envelope))
            .and_then(|()| channel.flush())
            .map_err(input_error)?;
        if rejected {
            Err("server_media_rejected")
        } else {
            Ok(())
        }
    };
    let result = match &selected {
        Selected::Record(request) => registry.preview_media(login, request, &control, finished),
        Selected::Plugin(request) => {
            registry.preview_plugin_media(login, request, &control, finished)
        }
    };
    match (result, registry.close()) {
        (r, Ok(())) => r,
        (_, Err(_)) => Err("server_registry_cleanup_failed"),
    }
}
