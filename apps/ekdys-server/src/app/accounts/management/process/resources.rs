//! Read the supervised service's own counters only when management requests status.
use serde::Serialize;
use std::time::Instant;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::app::accounts::management) struct Usage {
    resident_bytes: u64,
    cpu_basis_points: u32,
}

pub(super) struct Resources {
    previous: (Instant, u128),
}

impl Resources {
    pub(super) fn new() -> Self {
        Self {
            previous: (Instant::now(), 0),
        }
    }

    pub(super) fn sample(&mut self, pid: u32, deadline: Instant) -> Option<Usage> {
        let now = Instant::now();
        let (resident_bytes, cpu) = counters(pid, deadline)?;
        let (last, last_cpu) = std::mem::replace(&mut self.previous, (now, cpu));
        let elapsed = now.duration_since(last).as_nanos();
        let scaled = cpu.checked_sub(last_cpu)?.checked_mul(10_000)?;
        Some(Usage {
            resident_bytes,
            cpu_basis_points: u32::try_from(scaled.checked_div(elapsed)?).ok()?,
        })
    }
}

#[cfg(target_os = "macos")]
fn counters(pid: u32, deadline: Instant) -> Option<(u64, u128)> {
    use ekdys_executor::with_launch;
    use nix::poll::{PollTimeout, poll};
    use std::{
        io::Read,
        os::fd::OwnedFd,
        os::unix::net::UnixStream,
        process::{Command, Stdio},
        time::Duration,
    };

    let deadline = deadline.min(Instant::now() + Duration::from_millis(200));
    let mut child = with_launch(
        Some(deadline),
        || Ok(()),
        "management_sample_failed",
        || {
            let (output, writer) = UnixStream::pair().map_err(|_| "management_sample_failed")?;
            output
                .set_nonblocking(true)
                .map_err(|_| "management_sample_failed")?;
            let child = Command::new("/bin/ps")
                .args(["-p", &pid.to_string(), "-o", "rss=", "-o", "time="])
                .env_clear()
                .env("LC_ALL", "C")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .stdout(Stdio::from(OwnedFd::from(writer)))
                .spawn()
                .map_err(|_| "management_sample_failed")?;
            Ok((child, output))
        },
    )
    .ok()?;
    let (process, stream) = &mut child;
    let status = loop {
        match process.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                let _ = poll(&mut [], PollTimeout::from(2u8));
            }
            _ => {
                let _ = process.kill();
                let _ = process.wait();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }
    let mut text = String::new();
    stream.take(128).read_to_string(&mut text).ok()?;
    let mut fields = text.split_ascii_whitespace();
    let rss = fields.next()?.parse::<u64>().ok()?.checked_mul(1024)?;
    let (whole, fraction) = fields.next()?.rsplit_once('.')?;
    if fraction.len() != 2 || fields.next().is_some() {
        return None;
    }
    let seconds = whole.split(':').try_fold(0u64, |total, part| {
        total.checked_mul(60)?.checked_add(part.parse().ok()?)
    })?;
    let cpu =
        u128::from(seconds) * 1_000_000_000 + u128::from(fraction.parse::<u8>().ok()?) * 10_000_000;
    Some((rss, cpu))
}

#[cfg(target_os = "linux")]
fn counters(pid: u32, _deadline: Instant) -> Option<(u64, u128)> {
    use nix::unistd::{SysconfVar, sysconf};
    use std::{fs::File, io::Read};

    let mut stat = String::new();
    File::open(format!("/proc/{pid}/stat"))
        .ok()?
        .take(4097)
        .read_to_string(&mut stat)
        .ok()?;
    if stat.len() > 4096 {
        return None;
    }
    // The command name may contain spaces and parentheses. The final ')' ends it.
    let (_, fields) = stat.rsplit_once(')')?;
    let mut fields = fields.split_ascii_whitespace();
    let user = fields.nth(11)?.parse::<u64>().ok()?;
    let system = fields.next()?.parse::<u64>().ok()?;
    let pages = fields.nth(8)?.parse::<u64>().ok()?;
    let clock = u64::try_from(sysconf(SysconfVar::CLK_TCK).ok()??).ok()?;
    let page_size = u64::try_from(sysconf(SysconfVar::PAGE_SIZE).ok()??).ok()?;
    let ticks = u128::from(user) + u128::from(system);
    let cpu = (ticks * 1_000_000_000).checked_div(u128::from(clock))?;
    Some((pages.checked_mul(page_size)?, cpu))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn counters(_pid: u32, _deadline: Instant) -> Option<(u64, u128)> {
    None
}
