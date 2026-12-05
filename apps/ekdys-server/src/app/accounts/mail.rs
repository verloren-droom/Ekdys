//! One administrator-authenticated encrypted mail configuration transaction.
use super::{Channel, USAGE, input_error, write_stdout};
use ekdys_private::files;
use ekdys_server::accounts::{
    AccountKey, AdministratorPlan,
    mail::configuration::{MailConfigurationKey, PAYLOAD_LIMIT},
};
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    os::fd::AsFd,
    path::Path,
    time::Instant,
};
use zeroize::Zeroizing;

pub(super) struct Selection<'a> {
    pub(super) admin: &'a Path,
    pub(super) deployment: &'a str,
    pub(super) admin_hash: &'a str,
    pub(super) path: &'a Path,
    pub(super) expected: Option<&'a str>,
    pub(super) roots: Vec<u8>,
}
impl<'a> Selection<'a> {
    pub(super) fn parse(arguments: &'a [OsString]) -> Result<Self, &'static str> {
        let [_, admin, deployment, admin_hash, path, expected, roots] = arguments else {
            return Err(USAGE);
        };
        let deployment = deployment.to_str().ok_or("account_deployment_invalid")?;
        let admin_hash = admin_hash.to_str().ok_or("account_hash_invalid")?;
        AdministratorPlan::new(deployment, Some(admin_hash))?;
        let expected = expected.to_str().ok_or("mail_configuration_hash_invalid")?;
        let expected = if expected == "new" {
            None
        } else {
            if ekdys_core::encoding::parse_hex::<32>(expected).is_none() {
                return Err("mail_configuration_hash_invalid");
            }
            Some(expected)
        };
        Ok(Self {
            admin: Path::new(admin),
            deployment,
            admin_hash,
            path: Path::new(path),
            expected,
            roots: read_roots(Path::new(roots))?,
        })
    }
    pub(super) fn plan(&self) -> Result<AdministratorPlan, &'static str> {
        AdministratorPlan::new(self.deployment, Some(self.admin_hash))
    }
}
pub(super) fn read_roots(path: &Path) -> Result<Vec<u8>, &'static str> {
    // Trust material is public, independent of the encrypted payload and peer.
    files::read(path, 65536, false).map_err(|_| "mail_roots_invalid")
}

pub(super) fn configure(arguments: &[OsString]) -> Result<(), &'static str> {
    let selected = Selection::parse(arguments)?;
    let plan = selected.plan()?;
    let expected = selected.expected;
    let roots = &selected.roots;
    let input = io::stdin();
    let mut channel = Channel::new(input.as_fd())?;
    let deadline = channel.deadline;
    let check = || {
        if Instant::now() < deadline {
            Ok(())
        } else {
            Err("account_deadline")
        }
    };
    let mut credentials = Zeroizing::new([0; 96]);
    channel.read_exact(&mut *credentials).map_err(input_error)?;
    let mut key = Zeroizing::new([0; 32]);
    key.copy_from_slice(&credentials[..32]);
    let mut session = plan.login(
        selected.admin,
        AccountKey::new(key)?,
        std::str::from_utf8(&credentials[32..]).map_err(|_| "account_password_invalid")?,
        channel.started,
        &check,
    )?;
    drop(credentials);
    let mut key = Zeroizing::new([0; 32]);
    channel.read_exact(&mut *key).map_err(input_error)?;
    let mut length = [0; 4];
    channel.read_exact(&mut length).map_err(input_error)?;
    let length =
        usize::try_from(u32::from_be_bytes(length)).map_err(|_| "mail_configuration_invalid")?;
    if length == 0 || length > PAYLOAD_LIMIT {
        return Err("mail_configuration_invalid");
    }
    let mut payload = Zeroizing::new(vec![0; length]);
    channel.read_exact(&mut payload).map_err(input_error)?;
    let prepared = session.prepare_mail_configuration(
        selected.path,
        expected,
        MailConfigurationKey::new(key)?,
        payload,
        roots,
        &check,
    )?;
    check()?;
    let proposed = format!(
        "mail_configuration_prepared {} {} {}\n",
        prepared.record_hash(),
        prepared.revision(),
        prepared.initialization_hash().as_deref().unwrap_or("-")
    );
    channel
        .write_all(proposed.as_bytes())
        .map_err(input_error)?;
    channel.flush().map_err(input_error)?;
    let mut confirmation = [0; 32];
    channel.read_exact(&mut confirmation).map_err(input_error)?;
    channel.end_input()?;
    let hash = prepared.commit(&ekdys_core::encoding::encode_hex(&confirmation))?;
    session.logout();
    check().map_err(|_| "mail_configuration_delivery_unknown")?;
    let receipt = format!("mail_configured {hash}\n");
    channel
        .write_all(receipt.as_bytes())
        .and_then(|_| channel.flush())
        .map_err(|_| "mail_configuration_delivery_unknown")?;
    write_stdout(format_args!("mail_configured {hash}\n"))
        .map_err(|_| "mail_configuration_delivery_unknown")
}
