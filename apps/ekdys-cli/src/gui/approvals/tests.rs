use super::*;
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    fs,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::Mutex,
};

// Two independent CLI channels share the platform's current selection.
// Capture it while the writer still holds the record lock.
fn supervise(mut peer: UnixStream, current: &Mutex<[u8; 32]>) {
    let mut command = [0];
    while peer.read_exact(&mut command).is_ok() {
        match command[0] {
            0 => {
                peer.write_all(&[9; 32]).unwrap();
                peer.write_all(&[7; 32]).unwrap();
                peer.write_all(&*current.lock().unwrap()).unwrap();
            }
            1 => {
                let mut digest = [0; 32];
                peer.read_exact(&mut digest).unwrap();
                *current.lock().unwrap() = digest;
                peer.write_all(&digest).unwrap();
            }
            2 => {
                let mut receipt = [0; 32];
                peer.read_exact(&mut receipt).unwrap();
            }
            other => panic!("unexpected custody command {other}"),
        }
    }
}

struct Directory(PathBuf);

impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn with_stores(test: impl FnOnce(&Path, SharedDecisions<'_>, SharedDecisions<'_>)) {
    let mut nonce = [0; 16];
    SystemRandom::new().fill(&mut nonce).unwrap();
    let directory =
        Directory(std::env::temp_dir().join(format!("ekdys-approval-test-{}", encode_hex(&nonce))));
    let current = Mutex::new([0; 32]);
    std::thread::scope(|threads| {
        let (first, peer) = UnixStream::pair().unwrap();
        threads.spawn(|| supervise(peer, &current));
        let (second, peer) = UnixStream::pair().unwrap();
        threads.spawn(|| supervise(peer, &current));
        let local = SharedDecisions::new(&directory.0, first.as_fd()).unwrap();
        let signed_in = SharedDecisions::new(&directory.0, second.as_fd()).unwrap();
        test(&directory.0, local, signed_in);
    });
}

#[test]
fn local_and_signed_in_workspaces_share_storage_but_not_decisions() {
    let digest = [1; 32];
    let a = encode_hex(&[2; 32]);
    let b = encode_hex(&[3; 32]);
    with_stores(|directory, local, signed_in| {
        local.update(&digest, &[Capability::Echo]).unwrap();
        signed_in
            .update_scoped(&digest, &[Capability::Status], Some(&a))
            .unwrap();
        assert_eq!(signed_in.get_scoped(&digest, Some(&b)).unwrap(), None);
        signed_in
            .update_scoped(&digest, &[Capability::AccountInvoke], Some(&b))
            .unwrap();
        for (account, capability) in [(&a, Capability::Status), (&b, Capability::AccountInvoke)] {
            let decisions =
                super::super::account::Decisions::for_account(&signed_in, account).unwrap();
            assert_eq!(decisions.len(), 1);
            assert_eq!(decisions[&digest], [capability]);
        }
        local.update(&digest, &[]).unwrap();
        assert_eq!(local.get(&digest).unwrap(), None);
        assert_eq!(
            local.get_scoped(&digest, Some(&a)).unwrap(),
            Some(vec![Capability::Status])
        );
        signed_in.update_scoped(&digest, &[], Some(&a)).unwrap();
        assert_eq!(local.get_scoped(&digest, Some(&a)).unwrap(), None);
        assert_eq!(
            local.get_scoped(&digest, Some(&b)).unwrap(),
            Some(vec![Capability::AccountInvoke])
        );
        let replacement = [4; 32];
        let unrelated = [5; 32];
        for package in [digest, replacement, unrelated] {
            local.update(&package, &[Capability::Echo]).unwrap();
            for account in [&a, &b] {
                signed_in
                    .update_scoped(&package, &[Capability::Status], Some(account))
                    .unwrap();
            }
        }
        local.revoke_packages(&[digest, replacement]).unwrap();
        let reopened = SharedDecisions::new(directory, signed_in.keeper).unwrap();
        for account in [None, Some(a.as_str()), Some(b.as_str())] {
            for package in [digest, replacement] {
                assert_eq!(reopened.get_scoped(&package, account).unwrap(), None);
            }
            assert!(reopened.get_scoped(&unrelated, account).unwrap().is_some());
        }
    });
}

#[test]
fn scoped_decisions_grow_and_shrink_by_page_without_advancing_custody_on_overflow() {
    let package = [1; 32];
    let selected = [
        Capability::AccountInvoke,
        Capability::BackgroundRun,
        Capability::NotificationShow,
        Capability::HttpsRequest,
        Capability::ClipboardRead,
        Capability::ClipboardWrite,
        Capability::FileRead,
        Capability::PeerConnect,
    ];
    let scope = |index: usize| format!("{index:064x}");
    let entry = |index| Decision {
        package: encode_hex(&package),
        account: Some(scope(index)),
        capabilities: selected.to_vec(),
    };
    let empty = Record {
        version: 1,
        decisions: vec![],
    };
    let header = LENGTH_BYTES + serde_json::to_vec(&empty).unwrap().len();
    // Adjacent entries have one comma between them.
    let stride = serde_json::to_vec(&entry(1)).unwrap().len() + 1;
    let capacity = (MAX_PLAIN_BYTES - header + 1) / stride;
    assert!(capacity > 128);
    with_stores(|_, writer, reader| {
        let bytes = || fs::read(&writer.path).unwrap();
        for count in [1, 65, 128, capacity] {
            // Seed all but the last decision in one transaction, then exercise
            // the regular read/update path through a different CLI connection.
            writer
                .with(|store| store.persist(count != 1, (1..count).map(entry).collect()))
                .unwrap();
            reader
                .update_scoped(&package, &selected, Some(&scope(count)))
                .unwrap();
            let padded = (header + count * stride - 1).next_multiple_of(PAGE_BYTES);
            assert_eq!(bytes().len(), (padded + OVERHEAD_BYTES) * 2);
            assert_eq!(
                writer
                    .get_scoped(&package, Some(&scope(count)))
                    .unwrap()
                    .as_deref(),
                Some(selected.as_slice())
            );
            assert_eq!(
                writer.with(|store| Ok(store.decisions.len())).unwrap(),
                count
            );
        }

        let before = bytes();
        let next = scope(capacity + 1);
        assert_eq!(
            writer.update_scoped(&package, &selected, Some(&next)),
            Err(LIMIT)
        );
        assert_eq!(
            writer.update(&package, &[Capability::Echo; 2]),
            Err(INVALID)
        );
        assert_eq!(
            writer.update_scoped(&package, &selected, Some("invalid")),
            Err(INVALID)
        );
        assert_eq!(bytes(), before);
        assert_eq!(reader.get_scoped(&package, Some(&next)).unwrap(), None);
        // Free just enough space by reducing one existing selection.
        writer
            .update_scoped(&package, &[Capability::AccountInvoke], Some(&scope(1)))
            .unwrap();
        reader
            .update_scoped(&package, &[Capability::AccountInvoke], Some(&next))
            .unwrap();
        writer.revoke_packages(&[package]).unwrap();
        assert_eq!(bytes().len(), (PAGE_BYTES + OVERHEAD_BYTES) * 2);
        assert!(reader.with(|store| Ok(store.decisions.is_empty())).unwrap());
    });
}

#[test]
fn an_oversized_file_cannot_drive_allocation_or_be_replaced() {
    with_stores(|_, writer, reader| {
        let package = [3; 32];
        writer.update(&package, &[Capability::Echo]).unwrap();
        let original = fs::read(&writer.path).unwrap();
        let file = fs::OpenOptions::new()
            .write(true)
            .open(&writer.path)
            .unwrap();
        let oversized = (PrivateRecord.max_bytes() + 1) as u64;
        file.set_len(oversized).unwrap();
        assert_eq!(reader.get(&package), Err(INVALID));
        assert_eq!(writer.update(&package, &[]), Err(INVALID));
        assert_eq!(file.metadata().unwrap().len(), oversized);
        file.set_len(original.len() as u64).unwrap();
        assert_eq!(fs::read(&writer.path).unwrap(), original);
        assert_eq!(reader.get(&package).unwrap(), Some(vec![Capability::Echo]));
    });
}

#[test]
fn invalid_lengths_padding_and_non_unique_selections_are_rejected() {
    let smallest = (PAGE_BYTES + OVERHEAD_BYTES) * 2;
    for size in [
        0,
        smallest - 2,
        smallest + 1,
        MAX_RECORD_CHARS + 2 * PAGE_BYTES,
    ] {
        assert!(!valid_record_size(size));
    }
    let padded = |json: &str| {
        let mut bytes = (json.len() as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(json.as_bytes());
        bytes.resize(PAGE_BYTES, 0);
        bytes
    };
    let mut plain = padded(r#"{"version":1,"decisions":[]}"#);
    assert!(Record::decode(&plain).is_ok());
    plain.resize(PAGE_BYTES * 2, 0);
    assert_eq!(Record::decode(&plain).err(), Some(INVALID));
    plain.truncate(PAGE_BYTES);
    plain[PAGE_BYTES - 1] = 1;
    assert_eq!(Record::decode(&plain).err(), Some(INVALID));
    plain[..LENGTH_BYTES].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(Record::decode(&plain).err(), Some(INVALID));

    let entry = serde_json::json!({"package": encode_hex(&[1; 32]), "capabilities": ["host.echo"]});
    for entries in [
        serde_json::json!([entry, entry]),
        serde_json::json!([{"package":entry["package"],"capabilities":[]}]),
        serde_json::json!([{"package":entry["package"],"capabilities":["unknown"]}]),
        serde_json::json!([{"package":entry["package"],"capabilities":["host.echo","host.echo"]}]),
    ] {
        let json = serde_json::json!({"version": 1, "decisions": entries}).to_string();
        assert_eq!(Record::decode(&padded(&json)).err(), Some(INVALID));
    }
}
