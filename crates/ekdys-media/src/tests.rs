use super::*;
use ekdys_core::{Consent, Manifest};

const PLUGIN: &str = "dev.ekdys.media-probe";
fn host() -> Host {
    let mut manifest = Manifest::parse(include_str!(
        "../../../tests/fixtures/plugins/probe-js/plugin.json"
    ))
    .unwrap();
    manifest.name = PLUGIN.into();
    manifest.permissions.truncate(1);
    manifest.permissions[0].capability = Capability::MediaDecode;
    manifest.permissions[0].required = false;
    let mut host = Host::new().unwrap();
    host.install(manifest).unwrap();
    host.decide(
        PLUGIN,
        Capability::MediaDecode,
        Consent::Allow,
        Duration::from_secs(60),
    )
    .unwrap();
    host.enable(PLUGIN).unwrap();
    host
}
pub(crate) fn runtime() -> MediaRuntime {
    MediaRuntime {
        worker: "/media-worker".into(),
        backend: "/backend".into(),
        // Independent pinned output from the original qualified synthetic build.
        backend_sha256: ekdys_core::encoding::parse_hex(
            "acc2221ca89bd85d2084d5087542c237d4f518e4e019a4673bab007096bd15c3",
        )
        .unwrap(),
    }
}
#[test]
fn missing_grant_expiry_cancel_and_input_limit_do_not_spawn_or_expose_media() {
    let mut host = host();
    let runtime = runtime();
    let valid = || Ok(());
    let control = DecodeControl {
        deadline: Instant::now() + Duration::from_secs(15),
        current: &valid,
    };
    assert_eq!(
        runtime
            .preview(&host, PLUGIN, &[], Preview::RgbaFrame, &control)
            .unwrap_err()
            .code,
        "media_input_limit"
    );
    assert_eq!(
        runtime
            .preview(
                &host,
                PLUGIN,
                &vec![0; MAX_INPUT + 1],
                Preview::RgbaFrame,
                &control
            )
            .unwrap_err()
            .code,
        "media_input_limit"
    );
    let expired = DecodeControl {
        deadline: Instant::now(),
        current: &valid,
    };
    assert_eq!(
        runtime
            .preview(&host, PLUGIN, b"synthetic", Preview::RgbaFrame, &expired)
            .unwrap_err()
            .code,
        "media_deadline_exceeded"
    );
    let cancelled = || Err("operation_cancelled");
    let cancelled = DecodeControl {
        deadline: control.deadline,
        current: &cancelled,
    };
    assert_eq!(
        runtime
            .preview(&host, PLUGIN, b"synthetic", Preview::RgbaFrame, &cancelled)
            .unwrap_err()
            .code,
        "operation_cancelled"
    );
    host.decide(
        PLUGIN,
        Capability::MediaDecode,
        Consent::Deny,
        Duration::from_secs(60),
    )
    .unwrap();
    assert_eq!(
        runtime
            .preview(&host, PLUGIN, b"synthetic", Preview::RgbaFrame, &control)
            .unwrap_err()
            .code,
        "permission_denied"
    );
}

#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
#[test]
#[ignore = "actual isolated Linux qualification; requires the independently pinned backend and worker"]
fn actual_linux_preview_formats_errors_cancel_revoke_and_recovery() {
    use std::cell::Cell;
    let host = host();
    let runtime = runtime();
    let valid = || Ok(());
    let control = DecodeControl {
        deadline: Instant::now() + Duration::from_secs(15),
        current: &valid,
    };
    let cases: serde_json::Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/media/cases.json")).unwrap();
    for case in cases["cases"].as_array().unwrap() {
        let bytes =
            std::fs::read(PathBuf::from("/fixtures").join(case["file"].as_str().unwrap())).unwrap();
        let profile = if case["kind"] == "video" {
            Preview::RgbaFrame
        } else {
            Preview::MonoPcm
        };
        let result = runtime
            .preview(&host, PLUGIN, &bytes, profile, &control)
            .unwrap_or_else(|e| panic!("format={} {e}", case["name"]));
        let expected =
            std::fs::read(PathBuf::from("/expected").join(case["file"].as_str().unwrap())).unwrap();
        assert_eq!(&*result, &expected, "format={}", case["name"]);
    }
    let png = std::fs::read("/fixtures/png.bin").unwrap();
    let error = runtime
        .preview(
            &host,
            PLUGIN,
            b"synthetic-private-bad-media",
            Preview::RgbaFrame,
            &control,
        )
        .unwrap_err();
    assert_eq!(error.code, "media_backend_failed", "{error}");
    assert!(!error.to_string().contains("synthetic-private"));
    let mut wrong = self::runtime();
    wrong.backend_sha256 = [0; 32];
    assert_eq!(
        wrong
            .preview(&host, PLUGIN, &png, Preview::RgbaFrame, &control)
            .unwrap_err()
            .code,
        "media_backend_digest"
    );
    let checks = Cell::new(0);
    let revoked = || {
        checks.set(checks.get() + 1);
        if checks.get() >= 4 {
            Err("account_session_revoked")
        } else {
            Ok(())
        }
    };
    let cancelled = DecodeControl {
        deadline: control.deadline,
        current: &revoked,
    };
    assert_eq!(
        runtime
            .preview(&host, PLUGIN, &png, Preview::RgbaFrame, &cancelled)
            .unwrap_err()
            .code,
        "account_session_revoked"
    );
    assert_eq!(
        runtime
            .preview(&host, PLUGIN, &png, Preview::RgbaFrame, &control)
            .unwrap()
            .len(),
        16_384
    );
}

#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
#[test]
#[ignore = "actual syscall witnesses in the isolated Linux reference"]
fn actual_linux_syscall_limits_overflow_cancel_and_recovery() {
    use ring::digest::{SHA256, digest};
    let host = host();
    let mut runtime = runtime();
    runtime.backend = "/witness".into();
    runtime.backend_sha256 = digest(&SHA256, &std::fs::read("/witness").unwrap())
        .as_ref()
        .try_into()
        .unwrap();
    let valid = || Ok(());
    for operation in b"fntximspr" {
        let control = DecodeControl {
            deadline: Instant::now() + Duration::from_secs(15),
            current: &valid,
        };
        let error = runtime
            .preview(&host, PLUGIN, &[*operation], Preview::MonoPcm, &control)
            .unwrap_err();
        assert_eq!(
            error.exit_status,
            Some(31),
            "operation={} {error}",
            *operation as char
        );
    }
    for operation in b"aeg" {
        let control = DecodeControl {
            deadline: Instant::now() + Duration::from_secs(15),
            current: &valid,
        };
        assert_eq!(
            &*runtime
                .preview(&host, PLUGIN, &[*operation], Preview::MonoPcm, &control)
                .unwrap_or_else(|e| panic!("operation={} {e}", *operation as char)),
            b"OK"
        );
    }
    for (operation, code) in [
        (b'o', "media_output_limit"),
        (b'd', "media_diagnostic_limit"),
    ] {
        let control = DecodeControl {
            deadline: Instant::now() + Duration::from_secs(15),
            current: &valid,
        };
        assert_eq!(
            runtime
                .preview(&host, PLUGIN, &[operation], Preview::MonoPcm, &control)
                .unwrap_err()
                .code,
            code
        );
    }
    let control = DecodeControl {
        deadline: Instant::now() + Duration::from_secs(15),
        current: &valid,
    };
    let before = Instant::now();
    let error = runtime
        .preview(&host, PLUGIN, b"c", Preview::MonoPcm, &control)
        .unwrap_err();
    assert_eq!(error.exit_status, Some(9), "{error}");
    assert!(before.elapsed() < Duration::from_secs(8));
    let control = DecodeControl {
        deadline: Instant::now() + Duration::from_millis(50),
        current: &valid,
    };
    assert_eq!(
        runtime
            .preview(&host, PLUGIN, b"c", Preview::MonoPcm, &control)
            .unwrap_err()
            .code,
        "media_deadline_exceeded"
    );
    let before = Instant::now();
    let cancel = || {
        if before.elapsed() > Duration::from_millis(50) {
            Err("operation_cancelled")
        } else {
            Ok(())
        }
    };
    let control = DecodeControl {
        deadline: before + Duration::from_secs(15),
        current: &cancel,
    };
    assert_eq!(
        runtime
            .preview(&host, PLUGIN, b"c", Preview::MonoPcm, &control)
            .unwrap_err()
            .code,
        "operation_cancelled"
    );
    let control = DecodeControl {
        deadline: Instant::now() + Duration::from_secs(15),
        current: &valid,
    };
    assert_eq!(
        &*runtime
            .preview(&host, PLUGIN, b"g", Preview::MonoPcm, &control)
            .unwrap(),
        b"OK"
    );
}

#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
#[test]
#[ignore = "actual worker entry rejection, busy admission and parent death in Linux reference"]
fn actual_linux_entry_refusal_busy_and_parent_death() {
    use nix::fcntl::{FcntlArg, FdFlag, fcntl};
    use std::{
        fs,
        io::{BufRead, BufReader},
        os::{
            fd::{AsFd, OwnedFd},
            unix::net::UnixStream,
        },
        process::{Command, Stdio},
    };
    let runtime = runtime();
    let hash = ekdys_core::encoding::encode_hex(&runtime.backend_sha256);
    let out = Command::new(&runtime.worker)
        .args([runtime.backend.to_str().unwrap(), &hash, "rgba"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(78));
    assert!(out.stderr.starts_with(b"media_parent_binding"));
    let extra = fs::File::open("/fixtures/png.bin").unwrap();
    let flags = fcntl(extra.as_fd(), FcntlArg::F_GETFD).unwrap();
    fcntl(extra.as_fd(), FcntlArg::F_SETFD(FdFlag::empty())).unwrap();
    let (channel, peer) = UnixStream::pair().unwrap();
    let spawned = Command::new(&runtime.worker)
        .args([runtime.backend.to_str().unwrap(), &hash, "rgba"])
        .stdin(Stdio::from(OwnedFd::from(peer.try_clone().unwrap())))
        .stdout(Stdio::from(OwnedFd::from(peer)))
        .stderr(Stdio::piped())
        .spawn();
    fcntl(
        extra.as_fd(),
        FcntlArg::F_SETFD(FdFlag::from_bits_retain(flags)),
    )
    .unwrap();
    let out = spawned.unwrap().wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(78));
    assert!(out.stderr.starts_with(b"media_inherited_descriptors"));
    drop(channel);
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "tests::parent_death_launcher",
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .env("EKDYS_MEDIA_PARENT_TEST", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut owner = output;
    let mut pid = None;
    for line in BufReader::new(owner.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        if let Some(value) = line.strip_prefix("media_parent_child_pid=") {
            pid = Some(value.parse::<u32>().unwrap());
        }
    }
    assert!(owner.wait().unwrap().success());
    let pid = pid.unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match fs::read_to_string(format!("/proc/{pid}/status")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Ok(status)
                if status
                    .lines()
                    .any(|l| l.starts_with("State:") && l.contains("Z (zombie)")) =>
            {
                break;
            }
            Ok(_) => {}
            Err(e) => panic!("parent death status: {e}"),
        }
        assert!(Instant::now() < deadline, "parent-death worker stayed live");
        std::thread::sleep(Duration::from_millis(1));
    }
    let host = host();
    let mut witness = self::runtime();
    witness.backend = "/witness".into();
    witness.backend_sha256 =
        ring::digest::digest(&ring::digest::SHA256, &fs::read("/witness").unwrap())
            .as_ref()
            .try_into()
            .unwrap();
    std::thread::scope(|threads| {
        let running = threads.spawn(|| {
            let start = Instant::now();
            let current = || {
                if start.elapsed() > Duration::from_millis(100) {
                    Err("operation_cancelled")
                } else {
                    Ok(())
                }
            };
            witness.preview(
                &host,
                PLUGIN,
                b"c",
                Preview::MonoPcm,
                &DecodeControl {
                    deadline: start + Duration::from_secs(15),
                    current: &current,
                },
            )
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while !BUSY.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        let current = || Ok(());
        assert_eq!(
            witness
                .preview(
                    &host,
                    PLUGIN,
                    b"g",
                    Preview::MonoPcm,
                    &DecodeControl {
                        deadline,
                        current: &current
                    }
                )
                .unwrap_err()
                .code,
            "media_busy"
        );
        assert_eq!(
            running.join().unwrap().unwrap_err().code,
            "operation_cancelled"
        );
    });
    let current = || Ok(());
    assert_eq!(
        &*witness
            .preview(
                &host,
                PLUGIN,
                b"g",
                Preview::MonoPcm,
                &DecodeControl {
                    deadline: Instant::now() + Duration::from_secs(15),
                    current: &current
                }
            )
            .unwrap(),
        b"OK"
    );
}

#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
#[test]
#[ignore = "test-only child launcher; called by actual_linux_entry_refusal_busy_and_parent_death"]
fn parent_death_launcher() {
    use std::{
        fs,
        io::Write,
        os::{fd::OwnedFd, unix::net::UnixStream},
        process::{Command, Stdio},
    };
    if std::env::var_os("EKDYS_MEDIA_PARENT_TEST").is_none() {
        return;
    }
    let hash = ekdys_core::encoding::encode_hex(
        ring::digest::digest(&ring::digest::SHA256, &fs::read("/witness").unwrap()).as_ref(),
    );
    let (mut channel, peer) = UnixStream::pair().unwrap();
    let child = Command::new("/media-worker")
        .args(["/witness", &hash, "pcm"])
        .stdin(Stdio::from(OwnedFd::from(peer.try_clone().unwrap())))
        .stdout(Stdio::from(OwnedFd::from(peer)))
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    channel.write_all(b"c").unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while fs::read_to_string(format!("/proc/{}/comm", child.id()))
        .unwrap()
        .trim()
        != "witness"
    {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    println!("media_parent_child_pid={}", child.id());
    std::io::stdout().flush().unwrap();
    std::process::exit(0);
}
