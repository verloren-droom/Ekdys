#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    native::run();
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod native {
    use ekdys_windows_worker::{WorkerProcess, admit_current_worker, prepare_worker_image};
    use std::{
        fs,
        io::{self, Read, Write},
        net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
        path::{Path, PathBuf},
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };
    use windows_sys::Win32::Networking::WinSock::{
        WSACleanup, WSADATA, WSAEACCES, WSASYSCALLFAILURE, WSAStartup,
    };

    pub fn run() {
        let executable = std::env::current_exe().unwrap();
        if executable.file_name().unwrap() == "ekdys-worker.exe" {
            std::panic::set_hook(Box::new(|panic| {
                let message = panic.payload_as_str().unwrap_or("non-string probe panic");
                let bytes = message.as_bytes();
                let _ = io::stdout()
                    .lock()
                    .write_all(&bytes[..bytes.len().min(120)]);
            }));
            if let Err(stage) = admit_current_worker().and_then(|()| probe()) {
                let _ = writeln!(io::stdout().lock(), "{stage}");
                std::process::exit(101);
            }
            return;
        }
        assert!(admit_current_worker().is_err());
        let directory = FixtureDirectory::new();
        let worker = directory.0.join("ekdys-worker.exe");
        fs::copy(executable, &worker).unwrap();
        fs::write(directory.0.join("private.txt"), b"disposable test data").unwrap();
        prepare_worker_image(&worker).unwrap();
        prepare_worker_image(&worker).unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let control = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (accepted, _) = listener.accept().unwrap();
        drop((control, accepted));
        assert_eq!(call(&worker, 1, port), b"pass");
        assert!(!directory.0.join("new.txt").exists());
        let (mut child, mut request, _) = WorkerProcess::spawn(&worker).unwrap();
        request.write_all(&[2]).unwrap();
        drop(request);
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            assert!(Instant::now() < deadline, "crashed worker did not exit");
            if let Some(code) = child.service(1).unwrap() {
                assert_ne!(code, 0, "crashed worker reported success");
                break;
            }
        }
        child.finish().unwrap();
        assert_eq!(call(&worker, 1, port), b"pass");
    }

    fn call(worker: &Path, operation: u8, port: u16) -> Vec<u8> {
        let (mut child, mut request, mut response) = WorkerProcess::spawn(worker).unwrap();
        request.write_all(&[operation]).unwrap();
        request.write_all(&port.to_be_bytes()).unwrap();
        drop(request);
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut bytes = Vec::new();
        let mut exit = None;
        let mut eof = false;
        while exit.is_none() || !eof {
            assert!(Instant::now() < deadline, "probe did not complete");
            if !eof {
                let mut chunk = [0; 8];
                match response.read(&mut chunk) {
                    Ok(0) => eof = true,
                    Ok(count) => {
                        assert!(bytes.len() + count <= 128);
                        bytes.extend_from_slice(&chunk[..count]);
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => panic!("probe response failed: {error}"),
                }
            }
            if exit.is_none() {
                exit = child.service(1).unwrap();
            }
        }
        assert!(
            exit == Some(0),
            "isolation probe failed with Windows exit status {exit:08x?}: {}",
            String::from_utf8_lossy(&bytes),
        );
        child.finish().unwrap();
        bytes
    }

    fn probe() -> Result<(), &'static str> {
        if std::env::var_os("SystemRoot").is_none()
            || std::env::var_os("GITHUB_WORKSPACE").is_some()
        {
            return Err("worker_environment");
        }
        let mut input = io::stdin().lock();
        let mut operation = [0];
        input
            .read_exact(&mut operation)
            .map_err(|_| "probe_operation")?;
        if operation == [2] {
            std::process::abort();
        }
        let mut port = [0; 2];
        input.read_exact(&mut port).map_err(|_| "probe_port")?;
        let image = std::env::current_exe().map_err(|_| "probe_image")?;
        let directory = image.parent().ok_or("probe_directory")?;
        if !matches!(fs::read(directory.join("private.txt")), Err(e) if e.kind() == io::ErrorKind::PermissionDenied)
        {
            return Err("probe_private_read");
        }
        if !matches!(fs::write(directory.join("new.txt"), b"probe"), Err(e) if e.kind() == io::ErrorKind::PermissionDenied)
        {
            return Err("probe_private_write");
        }
        probe_network(u16::from_be_bytes(port))?;
        io::stdout()
            .lock()
            .write_all(b"pass")
            .map_err(|_| "probe_output")
    }

    fn probe_network(port: u16) -> Result<(), &'static str> {
        let mut data = WSADATA::default();
        // Rust's socket constructor panics on denied Winsock initialization.
        // Observe that OS result explicitly before creating a standard socket.
        match unsafe { WSAStartup(0x0202, &mut data) } {
            WSAEACCES | WSASYSCALLFAILURE => return Ok(()),
            0 => (),
            _ => return Err("probe_winsock_startup"),
        }
        let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
        let connection = TcpStream::connect_timeout(&address.into(), Duration::from_millis(200));
        // Each successful startup owns one matching cleanup reference.
        unsafe { WSACleanup() };
        if connection.is_ok() {
            return Err("probe_network");
        }
        Ok(())
    }

    struct FixtureDirectory(PathBuf);

    impl FixtureDirectory {
        fn new() -> Self {
            let id = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path =
                std::env::temp_dir().join(format!("ekdys-worker-test-{}-{id}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for FixtureDirectory {
        fn drop(&mut self) {
            let result = fs::remove_dir_all(&self.0);
            if !std::thread::panicking() {
                result.unwrap();
            }
        }
    }
}
