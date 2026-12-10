//! Native probes use the actual worker limits and filter, in a disposable VM only.
#![cfg(target_os = "linux")]

#[path = "../../../apps/ekdys-worker/src/invocation/limits.rs"]
mod limits;
#[path = "../../../apps/ekdys-worker/src/invocation/linux_sandbox.rs"]
mod linux_sandbox;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::{fs::symlink, net::UnixStream},
    process::{self, Command, Stdio},
};

// The outer Linux test becomes a subreaper and owns both processes. This helper
// launches from its own socketpair so the kernel peer identity matches the real
// worker launcher, then waits without running a competing wait on the worker.
fn parent(program: &str, mode: &str) -> ! {
    use std::os::fd::{AsFd, OwnedFd};

    let (mut channel, peer) = UnixStream::pair().unwrap();
    let input = if mode == "forwarded" {
        io::stdin().as_fd().try_clone_to_owned().unwrap()
    } else {
        OwnedFd::from(peer.try_clone().unwrap())
    };
    let mut command = Command::new(program);
    command
        .stdin(Stdio::from(input))
        .stdout(Stdio::from(OwnedFd::from(peer)))
        .stderr(Stdio::null());
    let mut child = command.spawn().unwrap();
    drop(command);
    println!("{}", child.id());
    io::stdout().flush().unwrap();
    if mode == "compute" {
        channel
            .set_read_timeout(Some(std::time::Duration::from_secs(1)))
            .unwrap();
        let body = br#"{"protocolVersion":1,"mode":"call","source":"","input":"\"hold\""}"#;
        channel
            .write_all(&(body.len() as u32).to_be_bytes())
            .unwrap();
        channel.write_all(body).unwrap();
        channel.shutdown(std::net::Shutdown::Write).unwrap();
        let mut header = [0; 4];
        channel.read_exact(&mut header).unwrap();
        let size = u32::from_be_bytes(header) as usize;
        assert!(size < 256);
        let mut frame = vec![0; size];
        channel.read_exact(&mut frame).unwrap();
        assert!(
            frame
                .windows(b"holding".len())
                .any(|part| part == b"holding")
        );
        println!("ready");
        io::stdout().flush().unwrap();
    }
    let status = child.wait().unwrap();
    drop(channel);
    process::exit(status.code().unwrap_or(1));
}

fn main() {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    if let [command, program, mode] = &arguments[..] {
        assert_eq!(command, "--parent");
        parent(program, mode);
    }
    assert!(arguments.is_empty());
    let parent_pid = nix::unistd::getppid();
    ekdys_executor::disable_process_dumps().unwrap();
    limits::apply().unwrap();
    // Read no action until the exact production isolation has been installed.
    if linux_sandbox::apply().is_err() {
        process::exit(i32::from(ekdys_executor::WORKER_LIMITS_EXIT_CODE));
    }
    let request = ekdys_executor::read_request(io::stdin().lock()).unwrap();
    match &*request.input {
        "\"read\"" => drop(File::open("/tmp/marker")),
        "\"create\"" => drop(File::create("/tmp/created")),
        "\"unlink\"" => drop(fs::remove_file("/tmp/marker")),
        "\"rename\"" => drop(fs::rename("/tmp/marker", "/tmp/renamed")),
        "\"symlink\"" => drop(symlink("/tmp/marker", "/tmp/link")),
        "\"directory\"" => drop(fs::create_dir("/tmp/created-dir")),
        "\"chdir\"" => drop(std::env::set_current_dir("/tmp")),
        "\"connect\"" => drop(TcpStream::connect("127.0.0.1:1")),
        "\"listen\"" => drop(TcpListener::bind("127.0.0.1:0")),
        "\"unix-ipc\"" => drop(UnixStream::pair()),
        "\"execute\"" => drop(Command::new("/bin/true").status()),
        "\"self-execute\"" => drop(nix::unistd::execve(
            c"/bin/true",
            &[c"/bin/true"],
            &[] as &[&std::ffi::CStr],
        )),
        // Signal zero tests access without sending a signal to the supervisor.
        "\"parent-signal\"" => drop(nix::sys::signal::kill(parent_pid, None)),
        "\"parent-memory\"" => drop(File::open(format!("/proc/{parent_pid}/mem"))),
        "\"device\"" => drop(File::open("/dev/zero")),
        "\"shared-memory\"" => drop(nix::sys::memfd::memfd_create(
            c"synthetic",
            nix::sys::memfd::MFdFlags::MFD_CLOEXEC,
        )),
        "\"duplicate-channel\"" => drop(nix::unistd::dup(io::stdin())),
        "\"restore-dumpable\"" => drop(nix::sys::prctl::set_dumpable(true)),
        "\"thread\"" => drop(std::thread::spawn(|| {})),
        "\"session\"" => drop(nix::unistd::setsid()),
        "\"raise-limits\"" => drop(nix::sys::resource::setrlimit(
            nix::sys::resource::Resource::RLIMIT_AS,
            128 * 1024 * 1024,
            128 * 1024 * 1024,
        )),
        "\"clear-parent\"" => drop(nix::sys::prctl::set_pdeathsig(None)),
        "\"hold\"" => {
            let response = ekdys_executor::Response::success("\"holding\"".into()).unwrap();
            ekdys_executor::write_response(io::stdout().lock(), &response).unwrap();
            loop {
                std::hint::spin_loop();
            }
        }
        "\"memory\"" => {
            let mut allocation = Vec::<u8>::new();
            assert!(allocation.try_reserve_exact(128 * 1024 * 1024).is_err());
            let response = ekdys_executor::Response::success("\"memory_bound\"".into()).unwrap();
            ekdys_executor::write_response(io::stdout().lock(), &response).unwrap();
            process::exit(0);
        }
        "\"echo\"" => {
            // Original channel read/write remain available; no extra handles.
            let mut eof = [0];
            assert_eq!(io::stdin().read(&mut eof).unwrap(), 0);
            let response = ekdys_executor::Response::success("\"channel_ok\"".into()).unwrap();
            ekdys_executor::write_response(io::stdout().lock(), &response).unwrap();
            process::exit(0);
        }
        _ => process::exit(3),
    }
    // Any syscall returning instead of being killed makes the witness fail.
    process::exit(4);
}
