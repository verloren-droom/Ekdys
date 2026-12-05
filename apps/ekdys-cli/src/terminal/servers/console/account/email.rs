use super::*;
use ekdys_cli::servers::ServerAccess;
use ekdys_peer::account::email;

pub(super) fn run(
    terminal: &Console,
    registry: &Registry,
    operation: &str,
) -> Result<(), &'static str> {
    let operation = match operation {
        "register" => email::Operation::Register,
        "registration-status" => email::Operation::RegistrationStatus,
        "recover" => email::Operation::Recover,
        "change-email" => email::Operation::ChangeEmail,
        _ => return Err("server_arguments_invalid"),
    };
    let server = terminal.line("Local server ID: ", 64)?;
    let instance = terminal.line(
        "Independently selected live directory instance (64 hex): ",
        64,
    )?;
    let deployment = terminal.line("Independently selected deployment (64 hex): ", 64)?;
    let mailbox = terminal.line("Mailbox to verify (NEW mailbox for change-email): ", 254)?;
    let credentials = if operation == email::Operation::ChangeEmail {
        Some((
            terminal.line("Your ordinary account ID: ", 37)?,
            ekdys_peer::account::password::user_password(&terminal.line(
                "Your current password: ",
                ekdys_peer::account::password::MAX_USER_PASSWORD_BYTES,
            )?)?,
        ))
    } else {
        None
    };
    let chain_path = terminal.line("Public admitted client certificate chain PEM file: ", 4096)?;
    let chain = Zeroizing::new(
        files::read(Path::new(chain_path.as_str()), 32768, false)
            .map_err(|_| "server_client_chain_invalid")?,
    );
    let encoded = terminal.line(
        "TLS private key PEM bytes (hex, from independent custody): ",
        65536,
    )?;
    let key = decode(&encoded)?;
    drop(encoded);
    let request = email::Request {
        version: 1,
        operation,
        instance: &instance,
        deployment: &deployment,
        email: &mailbox,
        user: credentials.as_ref().map(|v| v.0.as_str()),
        password: credentials.as_ref().map(|v| v.1.as_str()),
        platform: (operation == email::Operation::Register)
            .then(ekdys_peer::account::registration::Platform::current),
    };
    request.validate()?;
    if operation != email::Operation::RegistrationStatus {
        terminal.show(
            b"Recovery and mailbox changes replace your password and revoke every old device.\n",
        )?;
        terminal.confirm(
            "Submit this request. Registration approval may be required before email is sent. Type SEND ONCE: ",
            "SEND ONCE",
        )?;
    }
    let expires = (Instant::now() + email::LIFETIME).min(terminal.deadline());
    let cancelled = || terminal.check().is_err();
    let control = Control::new(expires, &cancelled);
    registry.email_account(ServerAccess {server:&server,chain:&chain,key},&request,&control,|status| {
        terminal.show_until(match status {
            email::CodePrompt::Initial(email::Submission::Accepted, _)=>b"Provider accepted. Inbox delivery is not yet proven.\n",
            email::CodePrompt::Initial(email::Submission::Unknown, _)=>b"Delivery UNKNOWN. Do not resend; use the original code if received.\n",
            email::CodePrompt::Retry=>b"Incorrect code. Enter the code from the same email.\n",
        },expires)?;
        let format = operation.code_format();
        let mut code = terminal.line_until(format.prompt(), format.bytes(), expires)?;
        code.make_ascii_uppercase();
        let password = if operation == email::Operation::Register {
            use ekdys_peer::account::password::{MAX_USER_PASSWORD_BYTES, valid_user_password};
            let chosen = terminal.line_until("Choose your password (8 characters minimum, 64 bytes maximum): ", MAX_USER_PASSWORD_BYTES, expires)?;
            let repeated = terminal.line_until("Enter the same password again: ", MAX_USER_PASSWORD_BYTES, expires)?;
            if !valid_user_password(&chosen) || chosen.as_bytes() != repeated.as_bytes() {
                return Err("peer_account_password_invalid");
            }
            Some(chosen)
        } else {
            None
        };
        Ok(email::CodeAnswer { code, password })
    },|candidate| {
        let deadline = deadline(terminal).min(expires);
        show(terminal,&serde_json::json!({"state":"prepared","recordHash":encode_hex(&candidate.hash),"revision":candidate.revision}),deadline)?;
        confirm(terminal,deadline)
    },|receipt,current| {
        current()?;
        if matches!(receipt, email::Receipt::VerificationEnded) {
            return terminal.show_until(b"Verification ended. The same code cannot be used again. Follow the server send interval before requesting another code.\n", expires);
        }
        if matches!(receipt, email::Receipt::EmailUnavailable) {
            if operation == email::Operation::RegistrationStatus {
                return terminal.show_until(b"Approval status is temporarily unavailable. Try again shortly.\n", expires);
            }
            return terminal.show_until(b"The server could not send a verification code. Try again after the send interval or contact the administrator.\n", expires);
        }
        if matches!(receipt, email::Receipt::MailNotConfigured) {
            return terminal.show_until(b"The server has no configured email sender. Contact the administrator.\n", expires);
        }
        if matches!(receipt, email::Receipt::MailboxInUse) {
            return terminal.show_until(b"This email is already registered. Sign in or recover the account.\n", expires);
        }
        if let email::Receipt::Registration(status) = receipt {
            use ekdys_peer::account::registration::Status;
            let summary: &[u8] = match status {
                Status::NotSubmitted => b"No registration request was found.\n",
                Status::PendingApproval => b"Registration is awaiting administrator approval. Use registration-status to check again.\n",
                Status::Approved => b"Registration approved. Continue with register to receive an email code.\n",
                Status::Rejected => b"The administrator rejected this registration.\n",
            };
            terminal.show_until(summary, expires)?;
            return current();
        }
        let message: &[u8] = if operation == email::Operation::Register {
            b"Account created. Sign in with your email and chosen password. Save the confirmed recordHash independently.\n"
        } else {
            b"Save this account ID, new password and recordHash independently; credentials are delivered once.\n"
        };
        terminal.show_until(message,expires)?;
        receipt.deliver(Delivery {terminal,current,deadline:expires})?;
        current()
    })
}
