//! The launcher owns the endpoints. Observers borrow only the original input.
#[cfg(unix)]
pub(super) use ekdys_executor::local_channel::LocalChannel;
#[cfg(unix)]
pub(super) fn with_channel<T>(
    separate_output: bool,
    run: impl FnOnce(&mut LocalChannel<'_>) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    use std::os::fd::AsFd;
    let input = std::io::stdin();
    let output = std::io::stdout();
    let mut channel = if separate_output {
        LocalChannel::with_output(input.as_fd(), output.as_fd())?
    } else {
        LocalChannel::new(input.as_fd())?
    };
    run(&mut channel)
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(super) use windows::{LocalChannel, with_channel};
