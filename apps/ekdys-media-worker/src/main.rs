fn main() -> std::process::ExitCode {
    #[cfg(unix)]
    if let Err(error) = ekdys_executor::disable_core_dumps() {
        eprintln!("{error}");
        return std::process::ExitCode::from(78);
    }
    match ekdys_media::worker(std::env::args_os().skip(1).collect()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::from(78)
        }
    }
}
