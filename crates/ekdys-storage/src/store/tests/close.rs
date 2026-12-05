//! SQLite refuses close while an unfinalized statement exists. Keep that
//! intentional native leak inside a bounded child; process exit reclaims it.

use super::*;
use std::{
    io::{Read, Write},
    process::{Child, Command, Stdio},
    time::Instant,
};

const CHILD_MODE: &str = "EKDYS_STORAGE_CLOSE_TEST_MODE";
const CHILD_DIRECTORY: &str = "EKDYS_STORAGE_CLOSE_TEST_DIRECTORY";
const TEST_NAME: &str = "store::tests::close::native_busy_close_preserves_owner_until_process_exit_and_new_authorized_recovery";
const INPUT_BYTES: usize = 32 + crate::SEALED_KEY_BYTES + 16 + crate::SEALED_KEY_BYTES;

struct ChildOwner(Child);

impl ChildOwner {
    fn wait(&mut self) {
        let started = Instant::now();
        loop {
            if let Some(status) = self.0.try_wait().expect("observe native-close child") {
                assert!(status.success(), "native-close child failed: {status}");
                return;
            }
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "native-close child deadline"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for ChildOwner {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            // This child only executes the exact private test, never spawns
            // workers or a service. Always reap it, including parent unwinding.
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn child(mode: &str) {
    let directory = PathBuf::from(
        std::env::var_os(CHILD_DIRECTORY).expect("private native-close child directory"),
    );
    let mut input = Zeroizing::new([0; INPUT_BYTES]);
    let mut stdin = std::io::stdin().lock();
    stdin.read_exact(input.as_mut()).expect("pipe-only keys");
    let mut trailing = [0; 1];
    assert_eq!(stdin.read(&mut trailing).unwrap(), 0);
    drop(stdin);
    let root = Zeroizing::new(<[u8; 32]>::try_from(&input[..32]).unwrap());
    let source_end = 32 + crate::SEALED_KEY_BYTES;
    let store_end = source_end + 16;
    let context = Context::new(
        input[source_end..store_end].try_into().unwrap(),
        PLUGIN,
        "subject:synthetic",
        Limits::new(4, 4 * MAX_RECORD_BYTES as u64).unwrap(),
    )
    .unwrap();
    let key = |range: std::ops::Range<usize>, epoch| {
        let sealed = &input[range];
        let expected = ring::digest::digest(&ring::digest::SHA256, sealed);
        SealedKey::open(
            sealed,
            expected.as_ref().try_into().unwrap(),
            Zeroizing::new(*root),
            &context,
            epoch,
        )
        .unwrap()
    };
    let host = authorized_host();
    let path = directory.join("records.db");
    let mut store = Store::open(
        &path,
        key(32..source_end, KEY_EPOCH),
        context.clone(),
        &host,
    )
    .unwrap();
    expect_record(&mut store, &host, 1, ORIGINAL);
    let usage = store.usage;
    let statement = store
        .connection
        .as_ref()
        .unwrap()
        .prepare("SELECT 1")
        .unwrap();
    // Safe Rust deliberately leaves an actual SQLite statement unfinalized.
    // Only this child can leak its native allocation; the parent cannot enter
    // this branch without the exact mode and separate anonymous-pipe input.
    std::mem::forget(statement);
    let result = match mode {
        "close" => store.close(),
        "lock" => store.lock(),
        "handoff" => store
            .begin_handoff(
                &host,
                &directory.join("copy/records.db"),
                key(store_end..INPUT_BYTES, KEY_EPOCH + 1),
                &|| false,
            )
            .unwrap()
            .commit(&host),
        _ => panic!("invalid native-close child mode"),
    };
    assert_eq!(
        result,
        Err(if mode == "handoff" {
            "storage_handoff_source_close_failed"
        } else {
            "storage_close_failed"
        })
    );
    assert!(store.state == State::Retired);
    assert!(store.usage == usage);
    assert!(store.connection.is_some());
    assert_eq!(
        store.begin_read(&host, RECORD).err(),
        Some("storage_unavailable")
    );
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(1),
                CANDIDATE,
                crate::Compression::Disabled
            )
            .err(),
        Some("storage_unavailable")
    );
    assert_eq!(store.lock(), Err("storage_unavailable"));
    assert_eq!(
        store.unlock(key(32..source_end, KEY_EPOCH), &host),
        Err("storage_unavailable")
    );
    assert_eq!(
        Store::open(&path, key(32..source_end, KEY_EPOCH), context, &host).err(),
        Some("storage_busy")
    );
    // A second, explicitly requested cleanup still refuses. No reported close
    // can destroy the owner or release its cooperating-directory lease.
    assert_eq!(store.close(), Err("storage_close_failed"));
    assert!(store.connection.is_some());
    // libtest writes its test label without a trailing newline in this mode.
    // Delimit the receipt so the parent can require one complete exact line.
    println!("\nstorage_close_child_ok {mode}");
    std::io::stdout().flush().unwrap();
    // Do not run a destructor retry after these assertions. Process exit is
    // this isolated fixture's cleanup boundary and reclaims the busy handle.
    std::process::exit(0);
}

#[test]
fn native_busy_close_preserves_owner_until_process_exit_and_new_authorized_recovery() {
    if let Ok(mode) = std::env::var(CHILD_MODE) {
        child(&mode);
        return;
    }
    for mode in ["close", "lock", "handoff"] {
        let fixture = Fixture::new();
        let host = authorized_host();
        let mut store = fixture.create(&host);
        assert_eq!(write(&mut store, &host, None, ORIGINAL), 1);
        let target_key = SealedKey::generate(
            Zeroizing::new(*fixture.wrapping_root),
            &fixture.context,
            KEY_EPOCH + 1,
        )
        .unwrap();
        if mode == "handoff" {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(fixture.directory.join("copy"))
                .unwrap();
            let target = SealedKey::open(
                target_key.as_bytes(),
                &target_key.hash(),
                Zeroizing::new(*fixture.wrapping_root),
                &fixture.context,
                KEY_EPOCH + 1,
            )
            .unwrap();
            let mut copy = store
                .begin_copy(
                    &host,
                    &fixture.directory.join("copy/records.db"),
                    target,
                    &|| false,
                )
                .unwrap()
                .commit(&host)
                .unwrap();
            copy.close().unwrap();
            drop(copy);
        }
        store.close().unwrap();
        assert!(store.state == State::Retired);
        assert!(store.connection.is_none());
        assert_eq!(store.close(), Ok(()));
        assert_eq!(
            store.begin_read(&host, RECORD).err(),
            Some("storage_unavailable")
        );
        assert_eq!(
            Store::open(
                &fixture.directory.join("records.db"),
                fixture.key(),
                fixture.context.clone(),
                &host,
            )
            .err(),
            Some("storage_busy")
        );
        drop(store);

        let process = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST_NAME, "--nocapture", "--test-threads=1"])
            .env(CHILD_MODE, mode)
            .env(CHILD_DIRECTORY, &fixture.directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn exact private native-close test");
        let mut owner = ChildOwner(process);
        let mut pipe = owner.0.stdin.take().unwrap();
        pipe.write_all(fixture.wrapping_root.as_ref()).unwrap();
        pipe.write_all(fixture.sealed_key.as_bytes()).unwrap();
        pipe.write_all(fixture.context.store_id()).unwrap();
        pipe.write_all(target_key.as_bytes()).unwrap();
        drop(pipe);
        owner.wait();
        let mut output = Vec::new();
        owner
            .0
            .stdout
            .take()
            .unwrap()
            .take(4097)
            .read_to_end(&mut output)
            .unwrap();
        assert!(output.len() <= 4096, "native-close child output budget");
        let output = std::str::from_utf8(&output).unwrap();
        let expected = format!("storage_close_child_ok {mode}");
        assert_eq!(
            output.lines().filter(|line| *line == expected).count(),
            1,
            "native-close child did not confirm its exact scenario"
        );

        let fresh_host = authorized_host();
        let mut recovered = fixture.open(&fresh_host);
        expect_record(&mut recovered, &fresh_host, 1, ORIGINAL);
        assert_eq!(write(&mut recovered, &fresh_host, Some(1), RECOVERED), 2);
        recovered.close().unwrap();
        drop(recovered);
        let confirmation_host = authorized_host();
        let mut confirmed = fixture.open(&confirmation_host);
        // Opening a new owner does not make the previous Host's tickets valid.
        assert_eq!(
            confirmed.begin_read(&fresh_host, RECORD).err(),
            Some("storage_wrong_host")
        );
        expect_record(&mut confirmed, &confirmation_host, 2, RECOVERED);
        confirmed.close().unwrap();
        drop(confirmed);
    }
    println!("storage_close_summary modes=3 recovered=3 explicit_close=1 lock=1 handoff=1");
}
