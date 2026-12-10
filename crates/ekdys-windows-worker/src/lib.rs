//! Native Windows process policy for the dedicated computation worker.
#![cfg(windows)]

// The Win32 bindings are unsafe. Keep them inside the OS adapter so the
// executor and worker entry point can continue to forbid unsafe Rust.
#[allow(unsafe_code)]
mod environment;
#[allow(unsafe_code)]
mod error_reporting;
#[allow(unsafe_code)]
mod isolation;
#[allow(unsafe_code)]
mod process;
#[allow(unsafe_code)]
mod setup;

pub use error_reporting::disable_error_reporting;
pub use isolation::admit_current_worker;
pub use process::WorkerProcess;
pub use setup::prepare_worker_image;

struct LocalMemory(*mut std::ffi::c_void);

impl Drop for LocalMemory {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // The Win32 adapter wraps only LocalAlloc-owned results.
        unsafe { windows_sys::Win32::Foundation::LocalFree(self.0) };
    }
}
