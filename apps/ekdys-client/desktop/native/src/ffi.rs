//! All buffers and callbacks are borrowed for one synchronous worker call.
//! The opaque session is uniquely owned by the runner until release.
#![allow(unsafe_code)]

use super::{FAILED, Login, Result, bundle, command};
use ekdys_cli::{account_channel::FrontendSession, server_profile::MAX_PROFILE_BYTES};
use ekdys_core::encoding::parse_hex;
use ekdys_peer::account::{avatar, email, password};
use serde_json::json;
use std::{ffi::c_void, io, panic::AssertUnwindSafe, ptr, slice, str};

#[repr(C)]
pub struct Bytes {
    data: *const u8,
    len: usize,
}

impl Bytes {
    fn from(bytes: &[u8]) -> Self {
        Self {
            data: bytes.as_ptr(),
            len: bytes.len(),
        }
    }

    fn read(&self, limit: usize) -> Result<&[u8]> {
        if self.len == 0 {
            return Ok(&[]);
        }
        if self.data.is_null() || self.len > limit {
            return Err(FAILED);
        }
        // SAFETY: The native caller keeps length-delimited fields alive for the call.
        Ok(unsafe { slice::from_raw_parts(self.data, self.len) })
    }

    fn text(&self, limit: usize) -> Result<&str> {
        str::from_utf8(self.read(limit)?).map_err(|_| FAILED)
    }
}

#[repr(C)]
pub struct Channel {
    context: *mut c_void,
    read: extern "C" fn(*mut c_void, *mut u8, usize) -> usize,
    write: extern "C" fn(*mut c_void, *const u8, usize) -> usize,
    deliver: extern "C" fn(*mut c_void, Bytes, Bytes),
    remember: extern "C" fn(*mut c_void, Bytes, Bytes),
    fail: extern "C" fn(*mut c_void, Bytes),
}

impl Channel {
    fn run<T>(&self, operation: impl FnOnce() -> Result<T>) -> Option<T> {
        match std::panic::catch_unwind(AssertUnwindSafe(operation)).unwrap_or(Err(FAILED)) {
            Ok(result) => Some(result),
            Err(error) => {
                (self.fail)(self.context, Bytes::from(error.as_bytes()));
                None
            }
        }
    }
}

impl io::Read for &Channel {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        Ok((self.read)(self.context, buffer.as_mut_ptr(), buffer.len()))
    }
}

impl io::Write for &Channel {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        Ok((self.write)(self.context, buffer.as_ptr(), buffer.len()))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ekdys_account_protect() -> bool {
    ekdys_executor::disable_process_dumps().is_ok()
}

#[unsafe(no_mangle)]
pub extern "C" fn ekdys_account_cli(
    context: *mut c_void,
    deliver: extern "C" fn(*mut c_void, Bytes),
) {
    if let Some(path) = std::env::current_exe()
        .ok()
        .and_then(|exe| bundle::verified_cli(exe.parent()?))
    {
        deliver(context, Bytes::from(path.as_bytes()));
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ekdys_account_valid(value: Bytes, secret: bool) -> bool {
    if secret {
        return value
            .text(password::MAX_USER_PASSWORD_BYTES)
            .is_ok_and(password::valid_user_password);
    }
    value.text(254).is_ok_and(|name| {
        email::valid_mailbox(name)
            || name
                .strip_prefix("user:")
                .and_then(parse_hex::<16>)
                .is_some_and(|id| id != [0; 16])
    })
}

#[repr(C)]
pub struct Credentials {
    profile: Bytes,
    binding: Bytes,
    origin: Bytes,
    account: Bytes,
    password: Bytes,
    resume: Bytes,
}

#[unsafe(no_mangle)]
pub extern "C" fn ekdys_account_login(
    channel: &Channel,
    fields: &Credentials,
) -> *mut FrontendSession {
    channel
        .run(|| {
            let login = Login {
                profile: fields.profile.text(MAX_PROFILE_BYTES)?,
                binding: fields.binding.text(64)?,
                origin: fields.origin.text(267)?,
                account: fields.account.text(254)?,
                password: fields.password.text(password::MAX_USER_PASSWORD_BYTES)?,
                resume: fields.resume.text(64)?,
            };
            let (session, token) = login.authenticate(&mut &*channel, &mut &*channel)?;
            let value = json!({"id": session.id(), "traffic": session.traffic()}).to_string();
            (channel.deliver)(
                channel.context,
                Bytes::from(value.as_bytes()),
                Bytes::from(&[]),
            );
            if let Some(token) = token {
                (channel.remember)(
                    channel.context,
                    Bytes::from(session.id().as_bytes()),
                    Bytes::from(token.as_bytes()),
                );
            }
            Ok(Box::into_raw(Box::new(session)))
        })
        .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "C" fn ekdys_account_command(
    channel: &Channel,
    session: &mut FrontendSession,
    method: Bytes,
    argument: Bytes,
    image: Bytes,
    current: Bytes,
    replacement: Bytes,
) {
    channel.run(|| {
        let reply = command(
            session,
            &mut &*channel,
            &mut &*channel,
            method.text(32)?,
            argument.text(16384)?,
            image.read(avatar::MAX_BYTES)?,
            (
                current.text(password::MAX_USER_PASSWORD_BYTES)?,
                replacement.text(password::MAX_USER_PASSWORD_BYTES)?,
            ),
        )?;
        let value = reply.value.to_string();
        let pixels = reply
            .pixels
            .as_ref()
            .map_or(&[][..], |data| data.as_slice());
        (channel.deliver)(
            channel.context,
            Bytes::from(value.as_bytes()),
            Bytes::from(pixels),
        );
        Ok(())
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn ekdys_account_release(session: *mut FrontendSession) {
    if !session.is_null() {
        // SAFETY: The serial worker returns its unique login handle exactly once.
        drop(unsafe { Box::from_raw(session) });
    }
}
