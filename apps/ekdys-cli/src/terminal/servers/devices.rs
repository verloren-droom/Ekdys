//! One encrypted, explicitly confirmed self-service device change.
use super::*;
use ekdys_cli::servers::PasswordLogin;
use ekdys_peer::account::{devices, password::UserSelection};
use std::cell::{Cell, RefCell};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login<'a> {
    operation: &'a str,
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
    device_public_key: Option<&'a str>,
    device_generation: Option<&'a str>,
}
#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case", deny_unknown_fields)]
enum Reply<'a> {
    DeviceProof { signature: &'a str },
    Confirm { record_hash: &'a str },
}
fn metadata(candidate: &devices::Candidate, state: &str) -> serde_json::Value {
    serde_json::json!({"state":state,"recordHash":encode_hex(&candidate.hash),"revision":candidate.revision,
        "deviceGeneration":candidate.generation.to_string(),"operation":candidate.operation})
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
    let login: Login<'_> = parse_request(&payload)?;
    let selection = UserSelection::new(login.authority, login.deployment, login.user)?;
    let change = match (
        login.operation,
        login.device_public_key,
        login.device_generation,
    ) {
        ("register-device", Some(key), None) => devices::Request::Register(
            parse_hex(key)
                .filter(|v| *v != [0; 32])
                .ok_or("server_request_invalid")?,
        ),
        ("revoke-device", None, Some(generation)) => {
            let number = generation
                .parse::<u64>()
                .ok()
                .filter(|v| *v != 0 && v.to_string() == generation)
                .ok_or("server_request_invalid")?;
            devices::Request::Revoke(number)
        }
        _ => return Err("server_request_invalid"),
    };
    let package = Package::read(Path::new(login.package))?;
    let reading = Cell::new(false);
    let idle = channel.idle_observer();
    let cancelled = || !reading.get() && !idle();
    let control = Control::new(channel.deadline, &cancelled);
    let registry = Registry::open(path, profile, expected, key, &control)?;
    let channel = RefCell::new(channel);
    let result = registry.manage_devices(
        PasswordLogin {
            package: &package,
            instance: login.instance,
            selection: &selection,
            password: login.password,
            chain: login.chain.as_bytes(),
            key: Zeroizing::new(login.key.as_bytes().to_vec()),
        },
        change,
        &control,
        |message| {
            control.check()?;
            reading.set(true);
            deliver(
                &mut **channel.borrow_mut(),
                cipher,
                1,
                &serde_json::json!({"state":"device-proof","message":encode_hex(message)}),
            )?;
            let payload = request(&mut **channel.borrow_mut(), cipher)?;
            let reply: Reply<'_> = parse_request(&payload)?;
            reading.set(false);
            control.check()?;
            match reply {
                Reply::DeviceProof { signature } => {
                    parse_hex(signature).ok_or("server_request_invalid")
                }
                _ => Err("server_request_invalid"),
            }
        },
        |candidate| {
            control.check()?;
            reading.set(true);
            deliver(
                &mut **channel.borrow_mut(),
                cipher,
                1,
                &metadata(candidate, "prepared"),
            )?;
            let payload = request(&mut **channel.borrow_mut(), cipher)?;
            let reply: Reply<'_> = parse_request(&payload)?;
            reading.set(false);
            control.check()?;
            match reply {
                Reply::Confirm { record_hash } => {
                    parse_hex(record_hash).ok_or("server_request_invalid")
                }
                _ => Err("server_request_invalid"),
            }
        },
        |candidate, current| {
            current()?;
            reading.set(true);
            current()?;
            deliver(
                &mut **channel.borrow_mut(),
                cipher,
                2,
                &metadata(&candidate, "committed"),
            )
        },
    );
    match (result, registry.close()) {
        (result, Ok(())) => result,
        (Ok(()), Err(_)) => Err("server_registry_unknown_cleanup_failed"),
        (Err(error), Err(_)) if error.contains("unknown") => {
            Err("server_registry_unknown_cleanup_failed")
        }
        (_, Err(_)) => Err("server_registry_cleanup_failed"),
    }
}
