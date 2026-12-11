//! Explicit encrypted self-password rotation, without an exposed credential getter.
use super::*;
use ekdys_cli::servers::PasswordLogin;
use ekdys_peer::account::password::UserSelection;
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
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirm<'a> {
    operation: &'a str,
    record_hash: &'a str,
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
    if login.operation != "rotate-password" {
        return Err("server_request_invalid");
    }
    let selection = UserSelection::new(login.authority, login.deployment, login.user)?;
    let package = Package::read(Path::new(login.package))?;
    let reading = Cell::new(false);
    let idle = channel.idle_observer();
    let cancelled = || !reading.get() && !idle();
    let control = Control::new(channel.deadline, &cancelled);
    let registry = Registry::open(path, profile, expected, key, &control)?;
    let channel = RefCell::new(channel);
    let result=registry.rotate_password(PasswordLogin {
        package:&package,instance:login.instance,selection:&selection,password:login.password,
        chain:login.chain.as_bytes(),key:Zeroizing::new(login.key.as_bytes().to_vec()),
    },&control,|candidate| {
        control.check()?;
        reading.set(true);
        deliver(&mut **channel.borrow_mut(),cipher,1,&serde_json::json!({"state":"prepared","recordHash":encode_hex(&candidate.hash),"revision":candidate.revision,"revokesAllDevices":true}))?;
        let payload=request(&mut **channel.borrow_mut(),cipher)?;
        let reply:Confirm<'_>=parse_request(&payload)?;
        reading.set(false);
        control.check()?;
        if reply.operation!="confirm" {return Err("server_request_invalid");}
        parse_hex(reply.record_hash).ok_or("server_request_invalid")
    },|receipt,current| {
        current()?;
        let mut body=Zeroizing::new(Vec::with_capacity(320));
        receipt.deliver(&mut *body)?;
        let envelope=cipher.seal(2,body)?;
        reading.set(true);
        current()?;
        let mut channel=channel.borrow_mut();
        channel.write_all(&[2]).and_then(|()|channel.write_all(&(envelope.len() as u32).to_be_bytes()))
            .and_then(|()|channel.write_all(&envelope)).and_then(|()|channel.flush()).map_err(input_error)
    });
    match (result, registry.close()) {
        (result, Ok(())) => result,
        (Ok(()), Err(_)) => Err("server_registry_unknown_cleanup_failed"),
        (Err(error), Err(_)) if error.contains("unknown") => {
            Err("server_registry_unknown_cleanup_failed")
        }
        (_, Err(_)) => Err("server_registry_cleanup_failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn positional_secret_requests_and_confirmations_are_not_protocol_objects() {
        let positional = br#"["rotate-password","package","instance","authority","deployment","user","password","chain","key"]"#;
        assert!(parse_request::<Login<'_>>(positional).is_err());
        for raw in [
            br#"["confirm","hash"]"#.as_slice(),
            br#"{"operation":"confirm","record_hash":"a","record_hash":"b"}"#,
            br#"{"operation":"confirm","record_hash":"a","grant":true}"#,
        ] {
            assert!(parse_request::<Confirm<'_>>(raw).is_err());
        }
        let reply: Confirm<'_> =
            parse_request(br#"{"operation":"confirm","record_hash":"hash"}"#).unwrap();
        assert_eq!(reply.operation, "confirm");
        assert_eq!(reply.record_hash, "hash");
    }
}
