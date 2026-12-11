use super::*;
use std::{
    io::Write,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::mpsc,
    thread,
    time::Duration,
};

fn closed_input(bytes: &[u8]) -> ControlInput<UnixStream> {
    let (mut writer, reader) = UnixStream::pair().unwrap();
    writer.write_all(bytes).unwrap();
    ControlInput::new(reader)
}

#[test]
fn approvals_and_multiple_management_lines_share_buffer_then_reach_eof() {
    let mut input = closed_input(b"yes\nyes\nyes\nyes\nmetrics\nstop extension\nquit\n");
    for command in [
        "yes",
        "yes",
        "yes",
        "yes",
        "metrics",
        "stop extension",
        "quit",
    ] {
        assert_eq!(input.read_line(&[]), Ok(ControlRead::Line(command.into())));
    }
    assert_eq!(input.read_line(&[]), Ok(ControlRead::Eof));
}

#[test]
fn full_and_partial_prefetched_commands_cannot_run_after_owner_exit() {
    for remainder in [&b"metrics\n"[..], &b"metrics"[..]] {
        let (mut writer, reader) = UnixStream::pair().unwrap();
        let (owner, notification) = UnixStream::pair().unwrap();
        writer
            .write_all(&[&b"yes\n"[..], remainder].concat())
            .unwrap();
        let mut input = ControlInput::new(reader);
        assert_eq!(input.read_line(&[]), Ok(ControlRead::Line("yes".into())));
        assert_eq!(&input.buffered[input.start..input.end], remainder);
        drop(owner);
        assert_eq!(
            input.read_line(&[notification.as_fd()]),
            Ok(ControlRead::OwnerExited)
        );
        // The control writer stays open: neither EOF nor another command was
        // needed to stop management, including when a command was prefetched.
        drop(writer);
    }
}

#[test]
fn either_owner_exit_interrupts_an_open_control_stream_without_a_new_line() {
    for exiting_owner in [0, 1] {
        for partial in [&b""[..], &b"stop app"[..]] {
            let (mut writer, reader) = UnixStream::pair().unwrap();
            let (actor, actor_notification) = UnixStream::pair().unwrap();
            let (network, network_notification) = UnixStream::pair().unwrap();
            writer.write_all(b"metrics\n").unwrap();
            writer.write_all(partial).unwrap();
            let (started, waiting) = mpsc::sync_channel(1);
            let (finished, result) = mpsc::sync_channel(1);
            let owner = thread::spawn(move || {
                let mut input = ControlInput::new(reader);
                let owners = [actor_notification.as_fd(), network_notification.as_fd()];
                assert_eq!(
                    input.read_line(&owners),
                    Ok(ControlRead::Line("metrics".into()))
                );
                started.send(()).unwrap();
                let read = input.read_line(&owners);
                finished.send(read).unwrap();
            });
            waiting.recv_timeout(Duration::from_secs(1)).unwrap();
            // The first command was consumed. Keep control input open while
            // owner exit releases the next read, regardless of its scheduling.
            let survivor = if exiting_owner == 0 {
                drop(actor);
                network
            } else {
                drop(network);
                actor
            };
            let read = result.recv_timeout(Duration::from_secs(1));
            // Always release input before asserting, so a broken notification
            // test can still join its reader rather than leaking a test thread.
            drop(writer);
            owner.join().unwrap();
            assert_eq!(read, Ok(Ok(ControlRead::OwnerExited)));
            drop(survivor);

            let mut fresh = closed_input(b"metrics\nquit\n");
            assert_eq!(
                fresh.read_line(&[]),
                Ok(ControlRead::Line("metrics".into()))
            );
            assert_eq!(fresh.read_line(&[]), Ok(ControlRead::Line("quit".into())));
            assert_eq!(fresh.read_line(&[]), Ok(ControlRead::Eof));
        }
    }
}

#[test]
fn exact_line_budget_invalid_encoding_and_truncation_remain_explicit() {
    let mut exact = vec![b'x'; MAX_LINE_BYTES - 1];
    exact.push(b'\n');
    exact.extend_from_slice(b"quit\n");
    let mut input = closed_input(&exact);
    assert_eq!(
        input.read_line(&[]),
        Ok(ControlRead::Line("x".repeat(MAX_LINE_BYTES - 1)))
    );
    assert_eq!(input.read_line(&[]), Ok(ControlRead::Line("quit".into())));
    assert_eq!(input.read_line(&[]), Ok(ControlRead::Eof));

    let mut oversized = vec![b'x'; MAX_LINE_BYTES];
    oversized.push(b'\n');
    assert_eq!(
        closed_input(&oversized).read_line(&[]),
        Err("control_too_large")
    );
    assert_eq!(
        closed_input(&[b'x'; MAX_LINE_BYTES + 1]).read_line(&[]),
        Err("control_too_large")
    );
    assert_eq!(
        closed_input(b"\xff\n").read_line(&[]),
        Err("invalid_control")
    );
    assert_eq!(
        closed_input(b"metrics").read_line(&[]),
        Err("control_truncated")
    );
    assert_eq!(closed_input(b"").read_line(&[]), Ok(ControlRead::Eof));
}

#[test]
fn full_unterminated_line_is_rejected_while_input_stays_open_then_fresh_input_recovers() {
    let (mut writer, reader) = UnixStream::pair().unwrap();
    let exact = "界".repeat(85);
    writer
        .write_all(format!("metrics\n{exact}\n").as_bytes())
        .unwrap();
    let (started, normal_results) = mpsc::sync_channel(1);
    let (finished, completion) = mpsc::sync_channel(1);
    let owner = thread::spawn(move || {
        let mut input = ControlInput::new(reader);
        let normal = started.send([input.read_line(&[]), input.read_line(&[])]);
        let rejected = input.read_line(&[]);
        let completed = finished.send(());
        (normal, completed, rejected)
    });
    let normal = normal_results.recv_timeout(Duration::from_secs(1));
    let fault = format!("{exact}x");
    let fault_write = normal
        .as_ref()
        .ok()
        .map(|_| writer.write_all(fault.as_bytes()));
    let before_close = fault_write
        .as_ref()
        .filter(|result| result.is_ok())
        .map(|_| completion.recv_timeout(Duration::from_secs(1)));
    // The observation budget only detects a pending read. Always close the
    // writer and join before checking it, including against the old reader.
    drop(writer);
    let joined = owner.join();
    let mut fresh = closed_input(b"metrics\nquit\n");
    let recovered = [
        fresh.read_line(&[]),
        fresh.read_line(&[]),
        fresh.read_line(&[]),
    ];

    let (normal_sent, completion_sent, rejected) = joined.unwrap();
    normal_sent.unwrap();
    completion_sent.unwrap();
    assert_eq!(
        normal.unwrap(),
        [
            Ok(ControlRead::Line("metrics".into())),
            Ok(ControlRead::Line(exact)),
        ]
    );
    fault_write.unwrap().unwrap();
    assert_eq!(
        before_close,
        Some(Ok(())),
        "a full unterminated line still waited for input; result after closing writer: {rejected:?}"
    );
    assert_eq!(rejected, Err("control_too_large"));
    assert_eq!(
        recovered,
        [
            Ok(ControlRead::Line("metrics".into())),
            Ok(ControlRead::Line("quit".into())),
            Ok(ControlRead::Eof),
        ]
    );
}

#[test]
fn owner_exit_takes_priority_when_control_is_already_readable() {
    let (mut writer, reader) = UnixStream::pair().unwrap();
    let (owner, notification) = UnixStream::pair().unwrap();
    writer.write_all(b"quit\n").unwrap();
    drop(owner);
    assert_eq!(
        ControlInput::new(reader).read_line(&[notification.as_fd()]),
        Ok(ControlRead::OwnerExited)
    );
}

#[test]
fn null_control_input_reaches_eof_without_a_readiness_error() {
    let input = std::fs::File::open("/dev/null").unwrap();
    assert_eq!(
        ControlInput::new(input).read_line(&[]),
        Ok(ControlRead::Eof)
    );
}

#[cfg(feature = "sqlcipher")]
#[test]
fn storage_secret_frames_preserve_following_commands_and_clear_consumed_buffer_slots() {
    check_secret_frame_stream::<32>();
    check_secret_frame_stream::<{ ekdys_server::bootstrap::provider::RESPONSE_BYTES }>();
}

#[cfg(feature = "sqlcipher")]
fn check_secret_frame_stream<const BYTES: usize>() {
    let mut expected = [0x6b; BYTES];
    expected[0] = b'\n';
    expected[1] = 0;
    expected[2] = 0xff;
    expected[BYTES - 1] = 0x80;
    // Exercise an untouched descriptor, a completely prefetched root, and a
    // root split between the fixed input buffer and the next descriptor read.
    for command in [
        None,
        Some("unlock storage".to_owned()),
        Some("x".repeat(MAX_LINE_BYTES - 17)),
    ] {
        let mut bytes = Zeroizing::new(Vec::new());
        if let Some(command) = &command {
            bytes.extend_from_slice(command.as_bytes());
            bytes.push(b'\n');
        }
        bytes.extend_from_slice(&expected);
        bytes.extend_from_slice(b"metrics\nquit\n");
        let mut input = closed_input(&bytes);
        if let Some(command) = command {
            assert_eq!(input.read_line(&[]), Ok(ControlRead::Line(command)));
            assert!(input.buffered[..input.start].iter().all(|byte| *byte == 0));
            assert!(input.start < input.end, "binary root was not prefetched");
        }
        let root = input
            .read_secret_frame::<BYTES>(&[])
            .unwrap()
            .expect("no background owner can exit this fixture");
        assert!(
            root.as_slice() == expected.as_slice(),
            "binary root framing changed"
        );
        assert!(input.buffered[..input.start].iter().all(|byte| *byte == 0));
        for command in ["metrics", "quit"] {
            assert_eq!(
                input.read_line(&[]),
                Ok(ControlRead::Line(command.to_owned()))
            );
            assert!(input.buffered[..input.start].iter().all(|byte| *byte == 0));
        }
        assert_eq!(input.read_line(&[]), Ok(ControlRead::Eof));
        assert!(input.buffered.iter().all(|byte| *byte == 0));
    }
}

#[cfg(feature = "sqlcipher")]
#[test]
fn storage_secret_frames_require_complete_input_and_fresh_control_input_recovers() {
    check_incomplete_secret_frame::<32>();
    check_incomplete_secret_frame::<{ ekdys_server::bootstrap::provider::RESPONSE_BYTES }>();
}

#[cfg(feature = "sqlcipher")]
fn check_incomplete_secret_frame<const BYTES: usize>() {
    for length in [0, BYTES - 1] {
        let mut input = closed_input(&[0xa7; BYTES][..length]);
        assert!(matches!(
            input.read_secret_frame::<BYTES>(&[]),
            Err("invalid_storage_root")
        ));
        assert!(input.buffered.iter().all(|byte| *byte == 0));
        let mut fresh = closed_input(b"metrics\nquit\n");
        for command in ["metrics", "quit"] {
            assert_eq!(
                fresh.read_line(&[]),
                Ok(ControlRead::Line(command.to_owned()))
            );
        }
        assert_eq!(fresh.read_line(&[]), Ok(ControlRead::Eof));
    }
}

#[cfg(feature = "sqlcipher")]
#[test]
fn either_owner_interrupts_partial_storage_secret_frames_while_control_input_stays_open() {
    check_partial_secret_frame_owner_exit::<32>();
    check_partial_secret_frame_owner_exit::<{ ekdys_server::bootstrap::provider::RESPONSE_BYTES }>(
    );
}

#[cfg(feature = "sqlcipher")]
fn check_partial_secret_frame_owner_exit<const BYTES: usize>() {
    for exiting_owner in [0, 1] {
        let (mut writer, reader) = UnixStream::pair().unwrap();
        let (actor, actor_notification) = UnixStream::pair().unwrap();
        let (network, network_notification) = UnixStream::pair().unwrap();
        writer.write_all(b"unlock storage\n").unwrap();
        writer.write_all(&[0xa7; 13]).unwrap();
        let (started, waiting) = mpsc::sync_channel(1);
        let (finished, result) = mpsc::sync_channel(1);
        let owner = thread::spawn(move || {
            let mut input = ControlInput::new(reader);
            let owners = [actor_notification.as_fd(), network_notification.as_fd()];
            assert_eq!(
                input.read_line(&owners),
                Ok(ControlRead::Line("unlock storage".to_owned()))
            );
            started.send(()).unwrap();
            let read = input.read_secret_frame::<BYTES>(&owners);
            finished.send(read).unwrap();
        });
        let started = waiting.recv_timeout(Duration::from_secs(1));
        // A partial frame must remain pending while both owners and the input
        // writer are live. This observation does not close or complete input.
        let incomplete = result.recv_timeout(Duration::from_millis(50));
        let survivor = if exiting_owner == 0 {
            drop(actor);
            network
        } else {
            drop(network);
            actor
        };
        let cancelled = result.recv_timeout(Duration::from_secs(1));
        // Always release the input before joining, even if cancellation broke.
        drop(writer);
        owner.join().unwrap();
        started.unwrap();
        assert!(matches!(incomplete, Err(mpsc::RecvTimeoutError::Timeout)));
        assert!(matches!(cancelled, Ok(Ok(None))));
        drop(survivor);

        let mut fresh = closed_input(b"metrics\nquit\n");
        assert_eq!(
            fresh.read_line(&[]),
            Ok(ControlRead::Line("metrics".to_owned()))
        );
        assert_eq!(
            fresh.read_line(&[]),
            Ok(ControlRead::Line("quit".to_owned()))
        );
        assert_eq!(fresh.read_line(&[]), Ok(ControlRead::Eof));
    }
}

#[cfg(feature = "sqlcipher")]
#[test]
fn owner_exit_precedes_complete_prefetched_storage_secret_frames() {
    check_prefetched_secret_frame_owner_exit::<32>();
    check_prefetched_secret_frame_owner_exit::<{ ekdys_server::bootstrap::provider::RESPONSE_BYTES }>(
    );
}

#[cfg(feature = "sqlcipher")]
fn check_prefetched_secret_frame_owner_exit<const BYTES: usize>() {
    let (mut writer, reader) = UnixStream::pair().unwrap();
    let (owner, notification) = UnixStream::pair().unwrap();
    let mut bytes = Zeroizing::new(Vec::from(&b"unlock storage\n"[..]));
    bytes.extend_from_slice(&[0xa7; BYTES]);
    bytes.extend_from_slice(b"metrics\n");
    writer.write_all(&bytes).unwrap();
    let mut input = ControlInput::new(reader);
    assert_eq!(
        input.read_line(&[]),
        Ok(ControlRead::Line("unlock storage".to_owned()))
    );
    assert!(input.end - input.start >= BYTES);
    drop(owner);
    assert!(matches!(
        input.read_secret_frame::<BYTES>(&[notification.as_fd()]),
        Ok(None)
    ));
    drop(writer);
}

#[cfg(feature = "sqlcipher")]
#[test]
fn production_storage_root_source_requires_fifo_without_consuming_other_input() {
    let (reader, writer) = nix::unistd::pipe().unwrap();
    assert_eq!(nix::unistd::write(&writer, &[0xa7; 32]), Ok(32));
    assert_eq!(nix::unistd::write(&writer, b"metrics\n"), Ok(8));
    let mut pipe_input = ControlInput::new(reader);
    assert_eq!(pipe_input.require_secret_source(), Ok(()));
    assert!(matches!(
        pipe_input.read_secret_frame::<32>(&[]),
        Ok(Some(_))
    ));
    assert_eq!(
        pipe_input.read_line(&[]),
        Ok(ControlRead::Line("metrics".to_owned()))
    );
    drop(writer);
    assert_eq!(pipe_input.read_line(&[]), Ok(ControlRead::Eof));

    let mut socket_input = closed_input(b"metrics\n");
    assert_eq!(
        socket_input.require_secret_source(),
        Err("storage_root_requires_pipe")
    );
    assert_eq!(
        socket_input.read_line(&[]),
        Ok(ControlRead::Line("metrics".to_owned()))
    );
    let null_input = ControlInput::new(std::fs::File::open("/dev/null").unwrap());
    assert_eq!(
        null_input.require_secret_source(),
        Err("storage_root_requires_pipe")
    );
}
