//! The Runner's synchronous C boundary. Rust owns account and TLS policy.

#[cfg(target_vendor = "apple")]
mod account;

use ekdys_cli::server_profile::{
    Control, INSPECTION_TIMEOUT, MAX_PROFILE_BYTES, PROBE_TIMEOUT, public_profile_response,
};
use std::{ffi::c_void, slice, str, time::Instant};

type Cancelled = extern "C" fn(*mut c_void) -> bool;
type Deliver = extern "C" fn(*mut c_void, bool, *const u8, usize);

/// # Safety
/// Nonempty input buffers remain readable and immutable for the call.
/// Callbacks and their context remain valid until return. The delivery callback
/// may read its result buffer only while it runs.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ekdys_ios_server_profile(
    profile: *const u8,
    profile_bytes: usize,
    origin: *const u8,
    origin_bytes: usize,
    discover: bool,
    context: *mut c_void,
    cancelled: Cancelled,
    deliver: Deliver,
) {
    let result = std::panic::catch_unwind(|| {
        if profile.is_null() || !(1..=MAX_PROFILE_BYTES).contains(&profile_bytes) {
            return Err("server_request_invalid");
        }
        // The Runner borrows these buffers from Swift for the entire call.
        let profile = unsafe { slice::from_raw_parts(profile, profile_bytes) };
        let origin = if origin_bytes == 0 {
            None
        } else {
            // A valid public origin fits a DNS name, scheme, and port.
            if origin.is_null() || origin_bytes > 267 {
                return Err("server_origin_invalid");
            }
            let bytes = unsafe { slice::from_raw_parts(origin, origin_bytes) };
            Some(str::from_utf8(bytes).map_err(|_| "server_origin_invalid")?)
        };
        let budget = if origin.is_some() {
            PROBE_TIMEOUT
        } else {
            INSPECTION_TIMEOUT
        };
        let is_cancelled = || cancelled(context);
        let control = Control::new(Instant::now() + budget, &is_cancelled);
        public_profile_response(profile, origin, discover, &control).map(|value| value.to_string())
    })
    .unwrap_or(Err("server_profile_response_invalid"));
    let (success, bytes) = match &result {
        Ok(value) => (true, value.as_bytes()),
        Err(code) => (false, code.as_bytes()),
    };
    deliver(context, success, bytes.as_ptr(), bytes.len());
}
