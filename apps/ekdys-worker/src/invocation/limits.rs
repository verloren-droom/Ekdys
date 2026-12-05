/// Lower and verify only this worker's limits before reading its request.
pub(super) fn apply() -> Result<(), &'static str> {
    #[cfg(unix)]
    {
        use nix::sys::resource::{Resource, getrlimit, setrlimit};

        // Recheck in the actual child as well as the parent's launch boundary.
        // Do not try to drop privileges or retain a mixed real/effective identity.
        ekdys_executor::check_worker_identity().map_err(|_| "worker_limits_unavailable")?;
        for (resource, ceiling) in [
            (Resource::RLIMIT_CORE, 0),
            (Resource::RLIMIT_FSIZE, 0),
            (Resource::RLIMIT_NOFILE, 32),
            (Resource::RLIMIT_CPU, 2),
            (Resource::RLIMIT_NPROC, 0),
        ] {
            let (soft, hard) = getrlimit(resource).map_err(|_| "worker_limits_unavailable")?;
            let hard = hard.min(ceiling);
            let soft = soft.min(hard);
            setrlimit(resource, soft, hard).map_err(|_| "worker_limits_unavailable")?;
            if getrlimit(resource).map_err(|_| "worker_limits_unavailable")? != (soft, hard) {
                return Err("worker_limits_unavailable");
            }
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        Err("worker_limits_unavailable")
    }
}

#[cfg(all(test, unix))]
mod tests;
