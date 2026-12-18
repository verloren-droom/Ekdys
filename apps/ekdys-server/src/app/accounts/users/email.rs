//! Private human consumer of the original self-mailbox transaction.
use super::terminal::{PrivateOutput, confirmation, key};
use super::*;
use ekdys_core::encoding::parse_hex;
use ekdys_private::terminal::Console;
use ekdys_server::accounts::{
    mail::{
        MailError,
        configuration::{MailConfigurationKey, load_mailer},
    },
    verification::EmailChallenges,
};

pub(super) fn command(args: &[OsString]) -> Result<(), &'static str> {
    let [_, users, deployment, hash, mail, mail_hash, roots] = args else {
        return Err("account_input_invalid");
    };
    let deployment = text(deployment)?;
    let hash = text(hash)?;
    let mail_hash = text(mail_hash)?;
    if [deployment, hash, mail_hash]
        .iter()
        .any(|v| parse_hex::<32>(v).is_none())
    {
        return Err("account_input_invalid");
    }
    let roots = super::super::mail::read_roots(Path::new(roots))?;
    let mut terminal = Console::open(super::super::setup::TIMEOUT)?;
    let cancelled = AtomicBool::new(false);
    let result = (|| {
        terminal.confirm("Use your own private terminal, with recording/sharing disabled. All input has no echo. Type PRIVATE: ", "PRIVATE")?;
        let root = key(
            &terminal,
            "User directory root (64 hex, independent of other roots): ",
        )?;
        let id = terminal.line("Your ordinary account ID (user:32 hex): ", 37)?;
        let password = terminal.line("Your current password (64 hex): ", 64)?;
        let deadline = (Instant::now() + Duration::from_secs(15)).min(terminal.deadline());
        let control = MailControl::new(deadline, &cancelled);
        let mut owner = UserDirectory::open(
            Path::new(users),
            deployment,
            hash,
            UserDirectoryKey::new(root)?,
            &control,
        )?;
        let outcome = (|| {
            let mut session = owner.login(&id, &password, terminal.started(), &control)?;
            let result = (|| {
                let recipient =
                    terminal.line_until("Your NEW mailbox: ", 254, session.expires())?;
                terminal.show_until(b"Changing the mailbox also replaces your password and revokes ALL your registered devices.\n", session.expires())?;
                // A fresh operation deadline does not extend the original session.
                let control = MailControl::new(
                    (Instant::now() + Duration::from_secs(15))
                        .min(session.expires())
                        .min(terminal.deadline()),
                    &cancelled,
                );
                let displayed = recipient.clone();
                let mut change =
                    owner.prepare_email_change(&mut session, &password, recipient, &control)?;
                drop(password);
                terminal.show_until(b"Selected new mailbox: ", change.expires())?;
                terminal.show_until(displayed.as_bytes(), change.expires())?;
                terminal.show_until(b"\n", change.expires())?;
                let root = key(
                    &terminal,
                    "Mail root for the selected encrypted configuration (64 hex): ",
                )?;
                let mailer = load_mailer(
                    Path::new(mail),
                    deployment,
                    mail_hash,
                    MailConfigurationKey::new(root)?,
                    &roots,
                    &|| terminal.check(),
                )?;
                let confirm = terminal.line_until(
                    "Send exactly ONE change verification to your new mailbox. Type SEND ONCE: ",
                    9,
                    change.expires(),
                )?;
                if confirm.as_str() != "SEND ONCE" {
                    return Err("account_terminal_confirmation");
                }
                let mut challenges =
                    EmailChallenges::new(deployment).map_err(|_| "user_email_change_rejected")?;
                let control = MailControl::new(
                    (Instant::now() + Duration::from_secs(15))
                        .min(change.expires())
                        .min(terminal.deadline()),
                    &cancelled,
                );
                let issued = change.issue(&mut challenges, &mailer, &control)?;
                drop(mailer);
                match issued.submission {
                    Ok(()) => {
                        terminal.show(b"Provider accepted; inbox delivery is not yet proven.\n")?
                    }
                    Err(MailError::DeliveryUnknown) => terminal.show(
                        b"Delivery UNKNOWN. Do not resend; use this same mailbox challenge.\n",
                    )?,
                    Err(_) => return Err("user_email_change_not_sent"),
                }
                let expires = issued
                    .expires
                    .min(change.expires())
                    .min(terminal.deadline());
                let code = terminal.line_until("Eight-digit mailbox code: ", 8, expires)?;
                let control = MailControl::new(
                    (Instant::now() + Duration::from_secs(15)).min(expires),
                    &cancelled,
                );
                let prepared = change.verify(&mut challenges, (issued.id, code), &control)?;
                let hash = confirmation(
                    &terminal,
                    prepared.candidate().record_hash(),
                    prepared.candidate().revision(),
                    control.deadline(),
                )?;
                prepared.commit(&hash, PrivateOutput(&terminal, control.deadline()))?;
                Ok(())
            })();
            session.logout();
            result
        })();
        close(owner, outcome)
    })();
    match (result, terminal.restore()) {
        (result, Ok(())) => result,
        (Err(error), Err(_)) if error.contains("unknown") => Err("account_unknown_cleanup_failed"),
        (_, Err(error)) => Err(error),
    }
}
