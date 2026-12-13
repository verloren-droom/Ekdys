//! Transfer one native socket endpoint to the shared account engine.

use ekdys_cli::account_channel::{PreparedLogin, manage, open_cipher, register, validate_binding};
use ekdys_executor::{disable_process_dumps, local_channel::LocalChannel};
use nix::libc;
use std::{
    ffi::{c_int, c_void},
    os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd},
    slice, str,
};

type Finished = extern "C" fn(*mut c_void, *const u8, usize);

enum Operation {
    Login,
    Manage,
    Register,
}

impl TryFrom<u8> for Operation {
    type Error = &'static str;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Login),
            1 => Ok(Self::Manage),
            2 => Ok(Self::Register),
            _ => Err("server_arguments_invalid"),
        }
    }
}

/// # Safety
/// `socket` must be a valid connected descriptor whose ownership is transferred
/// on entry. The caller cannot close or use that descriptor after transfer.
/// The binding and callback context must remain valid until the call returns.
/// The callback must consume or copy its error bytes before returning.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ekdys_ios_account_run(
    socket: c_int,
    operation: u8,
    binding: *const u8,
    binding_bytes: usize,
    context: *mut c_void,
    finished: Finished,
) {
    // Take ownership before validating any other input so all returns close it.
    let socket = unsafe { OwnedFd::from_raw_fd(socket) };
    let result = std::panic::catch_unwind(move || {
        let operation = Operation::try_from(operation)?;
        if binding.is_null() || binding_bytes != 64 {
            return Err("server_arguments_invalid");
        }
        let binding = unsafe { slice::from_raw_parts(binding, binding_bytes) };
        let binding = str::from_utf8(binding).map_err(|_| "server_arguments_invalid")?;
        validate_binding(binding)?;
        let mut channel = LocalChannel::new(socket.as_fd())?;
        disable_process_dumps()?;
        // The adapter is embedded in the app, which may retain the default
        // SIGPIPE action. Restrict the change to this owned descriptor.
        if unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_SETNOSIGPIPE, 1) } != 0 {
            return Err("local_channel_io");
        }
        let cipher = open_cipher(binding, &mut channel)?;
        match operation {
            Operation::Login => PreparedLogin::read(binding, &cipher, &mut channel)?.run(
                None,
                &cipher,
                &mut channel,
            ),
            Operation::Manage => manage(binding, &cipher, &mut channel),
            Operation::Register => register(binding, &cipher, &mut channel),
        }
    })
    .unwrap_or(Err("server_channel_failed"));
    match result {
        Ok(()) => finished(context, std::ptr::null(), 0),
        Err(error) => finished(context, error.as_ptr(), error.len()),
    }
}

#[cfg(test)]
#[allow(unsafe_code)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::Shutdown,
        os::{fd::IntoRawFd, unix::net::UnixStream},
        time::Duration,
    };

    struct Completion {
        peer: UnixStream,
        error: Option<String>,
        closed: bool,
    }

    extern "C" fn completed(context: *mut c_void, error: *const u8, bytes: usize) {
        // The synchronous bridge callback borrows this stack value and error.
        let result = unsafe { &mut *context.cast::<Completion>() };
        result.error = if bytes == 0 {
            None
        } else {
            Some(
                String::from_utf8_lossy(unsafe { slice::from_raw_parts(error, bytes) })
                    .into_owned(),
            )
        };
        result.closed = result.peer.read(&mut [0]).is_ok_and(|count| count == 0);
    }

    #[test]
    fn account_binding_reports_terminal_errors_after_releasing_its_endpoint() {
        for (operation, frame, expected) in [
            (255, &[][..], "server_arguments_invalid"),
            (0, &[][..], "server_channel_failed"),
            (0, &[9; 36][..], "server_channel_invalid"),
            (1, &[9; 36][..], "server_channel_invalid"),
            (2, &[9; 36][..], "server_channel_invalid"),
        ] {
            let (mut peer, socket) = UnixStream::pair().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
            peer.write_all(frame).unwrap();
            peer.shutdown(Shutdown::Write).unwrap();
            let mut result = Completion {
                peer,
                error: None,
                closed: false,
            };
            let binding = [b'a'; 64];
            unsafe {
                ekdys_ios_account_run(
                    socket.into_raw_fd(),
                    operation,
                    binding.as_ptr(),
                    binding.len(),
                    std::ptr::from_mut(&mut result).cast(),
                    completed,
                );
            }
            assert_eq!(result.error.as_deref(), Some(expected));
            assert!(result.closed);
        }
    }
}
