use super::{Bytes, Channel, FAILED, MAX_PROFILE_BYTES};
use ekdys_cli::account_channel::{FrontendRegistration, RegistrationStep};
use ekdys_peer::account::email::{self, Operation};
use ring::rand::{SecureRandom, SystemRandom};
use std::ptr;

#[unsafe(no_mangle)]
pub extern "C" fn ekdys_email_valid(value: Bytes, code: bool, recovery: bool) -> bool {
    if !code {
        return value.text(254).is_ok_and(email::valid_mailbox);
    }
    let operation = if recovery {
        Operation::Recover
    } else {
        Operation::Register
    };
    value
        .read(16)
        .is_ok_and(|bytes| operation.code_format().valid(bytes))
}

#[unsafe(no_mangle)]
pub extern "C" fn ekdys_email_random(output: &mut [u8; 32]) -> bool {
    SystemRandom::new().fill(output).is_ok()
}

fn deliver(channel: &Channel, step: RegistrationStep) {
    let state = match step {
        RegistrationStep::Code {
            uncertain: true, ..
        } => "deliveryUnknown",
        RegistrationStep::Code { .. } => "registrationSent",
        RegistrationStep::Retry => "verificationRetry",
        RegistrationStep::Completed => "completed",
        RegistrationStep::Status(key) => key,
    };
    (channel.deliver)(
        channel.context,
        Bytes::from(state.as_bytes()),
        Bytes::from(&[]),
    );
}

#[unsafe(no_mangle)]
pub extern "C" fn ekdys_email_start(
    mut channel: &Channel,
    profile: Bytes,
    digest: Bytes,
    mailbox: Bytes,
    action: Bytes,
    root: Bytes,
    remaining_ms: &mut u32,
) -> *mut FrontendRegistration {
    let io = channel;
    io.run(|| {
        let operation = match action.text(16)? {
            "apply" => Operation::RegistrationApplication,
            "query" => Operation::RegistrationStatus,
            "register" => Operation::Register,
            "recover" => Operation::Recover,
            _ => return Err(FAILED),
        };
        let (flow, step) = FrontendRegistration::start(
            &mut channel,
            profile.text(MAX_PROFILE_BYTES)?,
            digest.text(64)?,
            mailbox.text(254)?,
            operation,
            root.read(32)?.try_into().map_err(|_| FAILED)?,
        )?;
        if let RegistrationStep::Code {
            remaining_ms: limit,
            ..
        } = step
        {
            *remaining_ms = limit;
        }
        deliver(io, step);
        Ok(Box::into_raw(Box::new(flow)))
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "C" fn ekdys_email_answer(
    mut channel: &Channel,
    flow: &mut FrontendRegistration,
    code: Bytes,
    password: Bytes,
) {
    let io = channel;
    io.run(|| {
        let step = flow.answer(&mut channel, code.text(16)?, password.text(64)?)?;
        deliver(io, step);
        Ok(())
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn ekdys_email_release(flow: *mut FrontendRegistration) {
    // SAFETY: The serial worker releases each owned, non-null start result exactly once.
    unsafe { drop(Box::from_raw(flow)) }
}
