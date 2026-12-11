use super::*;

#[test]
fn rewrite_is_atomic_and_recreation_invalidates_old_revisions() {
    const RELATED: &str = "shared:second";
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut store = fixture.create(&host);
    let first = write(&mut store, &host, None, ORIGINAL);
    let second = store
        .begin_write(&host, RELATED, None, ORIGINAL, Compression::Disabled)
        .unwrap()
        .commit(&host)
        .unwrap();
    let original = store.usage;

    let plan = |id: &str, record: &Record, related: &RecordLookup<'_>| {
        assert_eq!(record.value.as_slice(), ORIGINAL);
        if id == RECORD {
            assert_eq!(related.read(RELATED)?.unwrap().revision, second);
            Ok(RecordEdit::Delete)
        } else {
            assert_eq!(id, RELATED);
            Ok(RecordEdit::Replace(Zeroizing::new(CANDIDATE.to_vec())))
        }
    };
    let declined = store.prepare_record_rewrite(&host, &|| false, |id, _, _| {
        if id == RECORD {
            Ok(RecordEdit::Delete)
        } else {
            Err("account_deletion_blocked")
        }
    });
    assert_eq!(declined.err(), Some("account_deletion_blocked"));
    store
        .prepare_record_rewrite(&host, &|| false, plan)
        .unwrap()
        .cancel();
    assert_eq!(
        store
            .prepare_record_rewrite(&host, &|| false, plan)
            .unwrap()
            .commit(&host, || Err("cancelled_at_commit")),
        Err("cancelled_at_commit")
    );
    assert!(store.usage == original);
    expect_record(&mut store, &host, first, ORIGINAL);
    assert_eq!(
        store
            .begin_read(&host, RELATED)
            .unwrap()
            .finish(&host)
            .unwrap()
            .unwrap()
            .value
            .as_slice(),
        ORIGINAL
    );

    store
        .prepare_record_rewrite(&host, &|| false, plan)
        .unwrap()
        .commit(&host, || Ok(()))
        .unwrap();
    assert!(store.usage.revision == original.revision + 1 && store.usage.records == 1);
    store.close().unwrap();
    drop(store);
    let mut store = fixture.open(&host);
    assert!(
        store
            .begin_read(&host, RECORD)
            .unwrap()
            .finish(&host)
            .unwrap()
            .is_none()
    );
    let retained = store
        .begin_read(&host, RELATED)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(retained.value.as_slice(), CANDIDATE);
    assert_eq!(retained.revision, second + 1);
    let recreated = write(&mut store, &host, None, RECOVERED);
    assert!(recreated > second && recreated > first);
    assert_eq!(
        store
            .begin_write(&host, RECORD, Some(first), ORIGINAL, Compression::Disabled)
            .err(),
        Some("storage_revision_conflict")
    );
    assert_eq!(
        store
            .begin_read_range(
                &host,
                RECORD,
                crate::ReadRange::new(Some(first), 0, 1).unwrap()
            )
            .err(),
        Some("storage_revision_conflict")
    );
    expect_record(&mut store, &host, recreated, RECOVERED);
    store.close().unwrap();
}

#[test]
fn rewrite_refuses_unowned_event_history() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut store = fixture.create(&host);
    let event = EventKey::new([1; 32], "subject:1", [1; 16]).unwrap();
    assert_eq!(
        store
            .begin_event_write(&host, &event, ORIGINAL)
            .unwrap()
            .commit(&host)
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .prepare_record_rewrite(&host, &|| false, |_, _, _| panic!(
                "event crossed policy boundary"
            ))
            .err(),
        Some("storage_event_history_retained")
    );
    assert_eq!(
        store
            .begin_event_read(&host, &event)
            .unwrap()
            .finish(&host)
            .unwrap()
            .unwrap()
            .value
            .as_slice(),
        ORIGINAL
    );
    store.close().unwrap();
}
