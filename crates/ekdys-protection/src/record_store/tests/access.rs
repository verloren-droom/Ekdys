use super::*;

#[test]
fn application_handling_does_not_authorize_record_reads_or_writes() {
    let mut manifest = Manifest::parse(MANIFEST).unwrap();
    manifest.permissions.truncate(1);
    manifest.permissions[0].capability = Capability::AppHandle;
    let mut host = Host::new().unwrap();
    host.install(manifest).unwrap();
    host.decide(PLUGIN, Capability::AppHandle, Consent::Allow, TTL)
        .unwrap();
    host.enable(PLUGIN).unwrap();
    let mut owner = KeyOwner::new().unwrap();
    owner.unlock().unwrap();
    let store = RecordStore::new(&host, &mut owner, PLUGIN, RECORD).unwrap();
    rejected(
        store.begin_write(
            &host,
            &mut owner,
            b"application rights are not write rights",
            Compression::Disabled,
        ),
        ProtectionError::Authorization(HostError::Undeclared),
    );
    rejected(
        store.begin_read(&host, &owner),
        ProtectionError::Authorization(HostError::Undeclared),
    );
    assert!(store.current.is_none());
    let probe = owner
        .key
        .seal(
            &store.associated_data,
            codec::encode(b"nonce probe", Compression::Disabled).unwrap(),
        )
        .unwrap();
    assert_eq!(probe.nonce, [0; 12]);

    host.uninstall(PLUGIN).unwrap();
    host.install(Manifest::parse(MANIFEST).unwrap()).unwrap();
    authorize(&mut host);
    let mut store = store;
    assert_eq!(
        write(&mut store, &host, &mut owner, b"explicit record access"),
        1
    );
    read(&store, &host, &owner, b"explicit record access");
}

#[test]
fn optional_read_and_write_grants_remain_independent_through_revocation_and_recovery() {
    let mut manifest = Manifest::parse(MANIFEST).unwrap();
    for permission in &mut manifest.permissions {
        permission.required = false;
    }
    let mut host = Host::new().unwrap();
    host.install(manifest).unwrap();
    host.enable(PLUGIN).unwrap();
    let mut owner = KeyOwner::new().unwrap();
    let mut store = RecordStore::new(&host, &mut owner, PLUGIN, RECORD).unwrap();
    owner.unlock().unwrap();

    // An unlocked owner and enabled plugin convey neither data access nor
    // whether a record exists. Denial must precede crypto and nonce use.
    rejected(
        store.begin_read(&host, &owner),
        ProtectionError::Authorization(HostError::PermissionDenied),
    );
    rejected(
        store.begin_write(&host, &mut owner, b"not granted", Compression::Disabled),
        ProtectionError::Authorization(HostError::PermissionDenied),
    );
    host.decide(PLUGIN, Capability::RecordWrite, Consent::Allow, TTL)
        .unwrap();
    assert_eq!(write(&mut store, &host, &mut owner, b"write-only draft"), 1);
    assert_eq!(current(&store).nonce, [0; 12]);
    rejected(
        store.begin_read(&host, &owner),
        ProtectionError::Authorization(HostError::PermissionDenied),
    );

    host.decide(PLUGIN, Capability::RecordRead, Consent::Allow, TTL)
        .unwrap();
    read(&store, &host, &owner, b"write-only draft");
    let old_read = store.begin_read(&host, &owner).unwrap();
    let old_write = store
        .begin_write(&host, &mut owner, b"revoked edit", Compression::Disabled)
        .unwrap();
    let original = copy_record(current(&store));
    host.decide(
        PLUGIN,
        Capability::RecordWrite,
        Consent::Deny,
        Duration::ZERO,
    )
    .unwrap();
    assert_eq!(
        host.status(PLUGIN).unwrap().state,
        ekdys_core::PluginState::Enabled
    );
    rejected(
        store.begin_write(
            &host,
            &mut owner,
            b"read-only must not write",
            Compression::Disabled,
        ),
        ProtectionError::Authorization(HostError::PermissionDenied),
    );
    rejected(
        store.commit_write(&host, &owner, old_write),
        ProtectionError::Authorization(HostError::StaleTicket),
    );
    // Every policy change invalidates existing tickets, including a read whose
    // own grant remains valid. A new read still works in the read-only phase.
    rejected(
        store.finish_read(&host, &owner, old_read),
        ProtectionError::Authorization(HostError::StaleTicket),
    );
    assert_eq!(store.revision(), 1);
    assert_eq!(current(&store).ciphertext, original.ciphertext);
    read(&store, &host, &owner, b"write-only draft");

    host.decide(PLUGIN, Capability::RecordWrite, Consent::Allow, TTL)
        .unwrap();
    assert_eq!(
        write(&mut store, &host, &mut owner, b"new authorized draft"),
        2
    );
    // Only the first write, the discarded candidate, and this write used nonces.
    assert_eq!(
        u64::from_be_bytes(current(&store).nonce[4..].try_into().unwrap()),
        2
    );
    let old_read = store.begin_read(&host, &owner).unwrap();
    let old_write = store
        .begin_write(&host, &mut owner, b"old policy edit", Compression::Disabled)
        .unwrap();
    host.decide(
        PLUGIN,
        Capability::RecordRead,
        Consent::Deny,
        Duration::ZERO,
    )
    .unwrap();
    rejected(
        store.begin_read(&host, &owner),
        ProtectionError::Authorization(HostError::PermissionDenied),
    );
    assert_eq!(
        write(&mut store, &host, &mut owner, b"write-only recovery"),
        3
    );
    // Authorization takes precedence even though a new write also changed the
    // record revision. Neither old plaintext nor an old edit can escape.
    rejected(
        store.finish_read(&host, &owner, old_read),
        ProtectionError::Authorization(HostError::StaleTicket),
    );
    rejected(
        store.commit_write(&host, &owner, old_write),
        ProtectionError::Authorization(HostError::StaleTicket),
    );
    assert_eq!(store.revision(), 3);
    host.decide(PLUGIN, Capability::RecordRead, Consent::Allow, TTL)
        .unwrap();
    read(&store, &host, &owner, b"write-only recovery");
}

#[test]
fn final_record_operations_reject_a_ticket_for_the_other_access_direction() {
    let (host, mut owner, mut store) = setup();
    assert_eq!(write(&mut store, &host, &mut owner, b"original draft"), 1);
    let mut pending_read = store.begin_read(&host, &owner).unwrap();
    let mut pending_write = store
        .begin_write(
            &host,
            &mut owner,
            b"uncommitted edit",
            Compression::Disabled,
        )
        .unwrap();
    // Fault injection stays private. Public Pending values cannot be inspected,
    // relabeled or cloned; final validation independently enforces direction.
    std::mem::swap(
        &mut pending_read.operation.ticket,
        &mut pending_write.operation.ticket,
    );
    rejected(
        store.commit_write(&host, &owner, pending_write),
        ProtectionError::Authorization(HostError::CapabilityChanged),
    );
    rejected(
        store.finish_read(&host, &owner, pending_read),
        ProtectionError::Authorization(HostError::CapabilityChanged),
    );
    assert_eq!(store.revision(), 1);
    read(&store, &host, &owner, b"original draft");
    assert_eq!(write(&mut store, &host, &mut owner, b"fresh edit"), 2);
    read(&store, &host, &owner, b"fresh edit");
}
