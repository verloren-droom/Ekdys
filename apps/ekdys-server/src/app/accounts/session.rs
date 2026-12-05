//! Consume a local login through bounded commands on its original secret channel.
use super::{Approval, Channel, finish_change, input_error, write_stdout};
use ekdys_server::accounts::{ADMINISTRATOR_SESSION_COMMANDS, AdministratorSession, RecoveryKey};
use std::{
    io::Read,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub(super) fn run(
    mut session: AdministratorSession,
    channel: &mut Channel<'_>,
) -> Result<(), &'static str> {
    let deadline = channel.deadline;
    session.whoami(&mut *channel, &|| before(deadline))?;
    write_stdout(format_args!("admin_logged_in\n"))?;
    for _ in 0..ADMINISTRATOR_SESSION_COMMANDS {
        channel.deadline = (Instant::now() + Duration::from_secs(15)).min(session.expires());
        let mut operation = [0; 1];
        if channel.read(&mut operation).map_err(input_error)? == 0 {
            break;
        }
        let deadline = channel.deadline;
        let check = || before(deadline);
        match operation[0] {
            1 => session.whoami(&mut *channel, &check)?,
            2 => break,
            3 => {
                let mut password = Zeroizing::new([0; 64]);
                channel.read_exact(&mut *password).map_err(input_error)?;
                let prepared = session.prepare_rotation(
                    std::str::from_utf8(&*password).map_err(|_| "account_password_invalid")?,
                    &check,
                )?;
                drop(password);
                return finish_change(prepared, Approval::Password, channel, &check);
            }
            4 => {
                let mut public_key = [0; 64];
                channel.read_exact(&mut public_key).map_err(input_error)?;
                let replacement = RecoveryKey::new(
                    std::str::from_utf8(&public_key).map_err(|_| "account_recovery_key_invalid")?,
                )?;
                let prepared = session.prepare_recovery_rotation(replacement, &check)?;
                return finish_change(prepared, Approval::RecoveryRotation, channel, &check);
            }
            _ => return Err("account_command_invalid"),
        }
    }
    session.logout();
    write_stdout(format_args!("admin_logged_out\n"))
}
fn before(deadline: Instant) -> Result<(), &'static str> {
    if Instant::now() < deadline {
        Ok(())
    } else {
        Err("account_deadline")
    }
}
