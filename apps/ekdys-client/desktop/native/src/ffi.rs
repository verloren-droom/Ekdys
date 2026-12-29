//! All buffers and callbacks are borrowed for one synchronous worker call.
//! The opaque session is uniquely owned by the runner until release.
#![allow(unsafe_code)]

mod registration;

use super::{FAILED, Login, Result, bundle, command};
use ekdys_cli::{
    account_channel::{FrontendLogin, FrontendSession},
    server_profile::{MAX_PROFILE_BYTES, ServerProfile},
};
use ekdys_core::encoding::parse_user_id;
use ekdys_peer::account::{
    avatar, email,
    management::{Action, MAX_BYTES},
    password,
    services::administrator_selector,
};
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

#[unsafe(no_mangle)]
pub extern "C" fn ekdys_document_copy(path: Bytes, data: Bytes) -> i32 {
    std::panic::catch_unwind(|| {
        let (Ok(path), Ok(bytes)) = (path.text(32768), data.read(super::document::LIMIT)) else {
            return -1;
        };
        match super::document::create(path.as_ref(), bytes) {
            Ok(()) => 0,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => 1,
            Err(_) => -1,
        }
    })
    .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "C" fn ekdys_document_review(
    path: Bytes,
    revision: Bytes,
    data: Bytes,
    context: *mut c_void,
    deliver: extern "C" fn(*mut c_void, Bytes, Bytes),
) -> i32 {
    use super::document;
    std::panic::catch_unwind(|| {
        let (Ok(path), Ok(bytes), Ok(revision)) = (
            path.text(32768),
            data.read(document::LIMIT),
            revision.text(128),
        ) else {
            return -1;
        };
        if bytes.is_empty() && revision.is_empty() {
            let Ok(snapshot) = document::snapshot(path.as_ref()) else {
                return -1;
            };
            deliver(
                context,
                Bytes::from(snapshot.revision.as_bytes()),
                Bytes::from(&snapshot.bytes),
            );
            return 0;
        }
        match document::save(path.as_ref(), revision, bytes) {
            Ok(next) => {
                deliver(context, Bytes::from(next.as_bytes()), Bytes::from(&[]));
                0
            }
            Err(document::CHANGED) => 1,
            Err(document::UNKNOWN) => 2,
            Err(_) => -1,
        }
    })
    .unwrap_or(2)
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
    value
        .text(254)
        .is_ok_and(|name| email::valid_mailbox(name) || parse_user_id(name).is_some())
}

#[repr(C)]
pub struct Credentials {
    profile: Bytes,
    binding: Bytes,
    origin: Bytes,
    account: Bytes,
    password: Bytes,
    resume: Bytes,
    library: Bytes,
}

impl Credentials {
    fn login(&self) -> Result<Login<'_>> {
        Ok(Login {
            profile: self.profile.text(MAX_PROFILE_BYTES)?,
            binding: self.binding.text(64)?,
            origin: self.origin.text(267)?,
            account: self.account.text(254)?,
            password: self.password.text(password::MAX_USER_PASSWORD_BYTES)?,
            resume: self.resume.text(64)?,
            library: self.library.text(4096)?,
        })
    }
}

// Return a distinct failure for malformed discovery so a password never falls
// back to the ordinary endpoint after an invalid route.
#[unsafe(no_mangle)]
pub extern "C" fn ekdys_account_route(
    account: Bytes,
    management: Bytes,
    selectors: Bytes,
    user: Bytes,
    origin: Bytes,
    context: *mut c_void,
    selected: extern "C" fn(*mut c_void, Bytes),
) -> i32 {
    let select = || -> Result<i32> {
        let account = ServerProfile::parse_public(account.read(MAX_PROFILE_BYTES)?)?;
        let management = ServerProfile::parse_public(management.read(MAX_PROFILE_BYTES)?)?;
        let (authority, _) = management.password_selection()?.ok_or(FAILED)?;
        let selectors: Vec<&str> =
            serde_json::from_slice(selectors.read(150)?).map_err(|_| FAILED)?;
        if account.origin() != origin.text(267)?
            || !management.administrator_for(&account)
            || !(1..=2).contains(&selectors.len())
            || selectors
                .iter()
                .any(|selector| ekdys_core::encoding::parse_hex::<32>(selector).is_none())
        {
            return Err(FAILED);
        }
        let selector = administrator_selector(authority, user.text(254)?);
        if !selectors.contains(&selector.as_str()) {
            return Ok(0);
        }
        selected(context, Bytes::from(management.origin().as_bytes()));
        Ok(1)
    };
    std::panic::catch_unwind(select)
        .ok()
        .and_then(Result::ok)
        .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "C" fn ekdys_account_manage(
    channel: &Channel,
    fields: &Credentials,
    argument: Bytes,
    signing_in: bool,
    revoke: bool,
) -> bool {
    channel
        .run(|| {
            let login = fields.login()?;
            let selection = FrontendLogin::new(login.profile, login.binding)?;
            if selection.origin() != login.origin {
                return Err(FAILED);
            }
            let action = if signing_in || revoke {
                Action::Status
            } else {
                let action =
                    serde_json::from_slice(argument.read(MAX_BYTES)?).map_err(|_| FAILED)?;
                match action {
                    Action::Status
                    | Action::Start
                    | Action::Stop
                    | Action::Restart
                    | Action::CheckNativeUpdate
                    | Action::ApplyNativeUpdate(_)
                    | Action::PublishPackages(_)
                    | Action::Maintenance(_)
                    | Action::Registration(_)
                    | Action::Logs(_)
                    | Action::ReviewLogCleanup(_)
                    | Action::ClearLogs(_)
                    | Action::Users(_)
                    | Action::UserDetails { .. }
                    | Action::Announcement(_)
                    | Action::ProfileModeration(_)
                    | Action::FileTransferPolicy(_)
                    | Action::RuntimePolicy(_)
                    | Action::NetworkPolicy(_)
                    | Action::Plugin(_)
                    | Action::ReviewPlugin(_)
                    | Action::PluginLogo(_)
                    | Action::ConfigurePlugin(_)
                    | Action::PluginStorage(_) => action,
                    _ => return Err(FAILED),
                }
            };
            let token = login.new_token()?;
            let mut value = selection.manage(
                &mut &*channel,
                &mut &*channel,
                login.account,
                login.credential(&token),
                &action,
                revoke,
            )?;
            if signing_in {
                if !matches!(value["state"].as_str(), Some("ready" | "stopped"))
                    || !value["generation"].is_u64()
                {
                    return Err(FAILED);
                }
                let subject = if email::valid_mailbox(login.account) {
                    value
                        .as_object_mut()
                        .and_then(|status| status.remove("accountId"))
                        .ok_or(FAILED)?
                } else {
                    json!(login.account)
                };
                let user = subject
                    .as_str()
                    .filter(|id| parse_user_id(id).is_some())
                    .ok_or(FAILED)?;
                if let Some(token) = token {
                    (channel.remember)(
                        channel.context,
                        Bytes::from(user.as_bytes()),
                        Bytes::from(token.as_bytes()),
                    );
                }
                value = json!({"id":user, "role":"administrator", "status":value});
            }
            if !revoke {
                (channel.deliver)(
                    channel.context,
                    Bytes::from(value.to_string().as_bytes()),
                    Bytes::from(&[]),
                );
            }
            Ok(action.changes_state())
        })
        .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub extern "C" fn ekdys_account_login(
    channel: &Channel,
    fields: &Credentials,
) -> *mut FrontendSession {
    channel
        .run(|| {
            let login = fields.login()?;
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
