//! Real Host decisions around SQLCipher candidates, recovery and explicit close.
mod lifecycle;

use crate::{MARKER, MAX_RECORD_BYTES, Result, STORAGE_PLUGIN, authorized::Store, output_engine};
use ekdys_core::{Capability, Consent, Host, Manifest, Permission};
use std::{path::Path, time::Duration};
use zeroize::Zeroizing;

const REPLACEMENT: &[u8] = b"EKDYS_SQLCIPHER_AUTHORIZED_REPLACEMENT_2026_11_05";
const REJECTED: &[u8] = b"EKDYS_SQLCIPHER_REJECTED_CANDIDATE_2026_11_05";

fn check(condition: bool) -> Result<()> {
    if !condition {
        return Err("storage_authorization_check_failed");
    }
    Ok(())
}

fn rejected<T>(result: Result<T>, expected: &str) -> Result<()> {
    check(matches!(result, Err(error) if error == expected))
}

fn manifest() -> Manifest {
    Manifest {
        format_version: 1,
        description: None,
        id: STORAGE_PLUGIN.into(),
        version: "0.1.1".into(),
        publisher: "dev.ekdys".into(),
        api_version: 1,
        target: "server".into(),
        entry: ekdys_core::PluginEntry::JavaScript,
        dependencies: Vec::new(),
        permissions: [
            Capability::RecordRead,
            Capability::RecordWrite,
            Capability::StorageRead,
            Capability::StorageWrite,
        ]
        .into_iter()
        .map(|capability| Permission {
            capability,
            scope: "self".into(),
            purpose: "Check independent current Host authorization with synthetic records".into(),
            required: false,
        })
        .collect(),
    }
}

pub(crate) fn fresh_host() -> Result<Host> {
    let mut host = Host::new().map_err(|error| error.code())?;
    host.install(manifest()).map_err(|error| error.code())?;
    // Optional declarations allow an enabled instance without storage grants.
    // This does not install or execute JavaScript or approve any capability.
    host.enable(STORAGE_PLUGIN).map_err(|error| error.code())?;
    Ok(host)
}

pub(crate) fn decide(host: &mut Host, capability: Capability, consent: Consent) -> Result<()> {
    host.decide(STORAGE_PLUGIN, capability, consent, Duration::from_secs(60))
        .map_err(|error| error.code())
}

pub(crate) fn expect_value(store: &mut Store, host: &Host, expected: &[u8]) -> Result<()> {
    let value = store.begin_read(host)?.finish(host)?;
    check(value.as_slice() == expected)
}

fn write_next(store: &mut Store, host: &Host, value: &[u8], previous: u64) -> Result<u64> {
    let revision = store.begin_write(host, value)?.commit(host)?;
    check(previous.checked_add(1) == Some(revision))?;
    expect_value(store, host, value)?;
    Ok(revision)
}

pub(crate) fn close_result(store: Store, result: Result<()>) -> Result<()> {
    match (result, store.close()) {
        (Err("storage_commit_unknown"), Err(_)) => Err("storage_commit_unknown_close_failed"),
        (_, Err(error)) => Err(error),
        (result, Ok(())) => result,
    }
}

fn exercise(store: &mut Store, host: &mut Host) -> Result<()> {
    rejected(store.begin_read(host), "permission_denied")?;
    rejected(store.begin_write(host, REJECTED), "permission_denied")?;
    decide(host, Capability::RecordRead, Consent::Allow)?;
    decide(host, Capability::RecordWrite, Consent::Allow)?;
    rejected(store.begin_read(host), "permission_denied")?;
    rejected(store.begin_write(host, REJECTED), "permission_denied")?;

    decide(host, Capability::StorageRead, Consent::Allow)?;
    expect_value(store, host, MARKER.as_bytes())?;
    rejected(store.begin_write(host, REJECTED), "permission_denied")?;
    decide(host, Capability::StorageWrite, Consent::Allow)?;
    let mut revision = store.begin_write(host, REPLACEMENT)?.commit(host)?;
    check(revision > 1)?;
    expect_value(store, host, REPLACEMENT)?;

    let pending = store.begin_read(host)?;
    decide(host, Capability::StorageRead, Consent::Deny)?;
    rejected(pending.finish(host), "stale_ticket")?;
    rejected(store.begin_read(host), "permission_denied")?;
    decide(host, Capability::StorageRead, Consent::Allow)?;
    expect_value(store, host, REPLACEMENT)?;

    let pending = store.begin_read(host)?;
    decide(host, Capability::StorageRead, Consent::Deny)?;
    decide(host, Capability::StorageRead, Consent::Allow)?;
    rejected(pending.finish(host), "stale_ticket")?;
    expect_value(store, host, REPLACEMENT)?;

    let pending = store.begin_write(host, REJECTED)?;
    decide(host, Capability::StorageWrite, Consent::Deny)?;
    rejected(pending.commit(host), "stale_ticket")?;
    rejected(store.begin_write(host, REJECTED), "permission_denied")?;
    expect_value(store, host, REPLACEMENT)?;
    decide(host, Capability::StorageWrite, Consent::Allow)?;

    let pending = store.begin_write(host, REJECTED)?;
    decide(host, Capability::StorageWrite, Consent::Deny)?;
    decide(host, Capability::StorageWrite, Consent::Allow)?;
    rejected(pending.commit(host), "stale_ticket")?;
    expect_value(store, host, REPLACEMENT)?;
    revision = write_next(store, host, REPLACEMENT, revision)?;

    revision = lifecycle::run(store, host, revision)?;

    let mut other_host = fresh_host()?;
    decide(&mut other_host, Capability::StorageRead, Consent::Allow)?;
    decide(&mut other_host, Capability::StorageWrite, Consent::Allow)?;
    rejected(store.begin_read(&other_host), "storage_wrong_host")?;
    rejected(
        store.begin_write(&other_host, REJECTED),
        "storage_wrong_host",
    )?;
    rejected(
        store.begin_read(host)?.finish(&other_host),
        "storage_wrong_host",
    )?;
    rejected(
        store.begin_write(host, REJECTED)?.commit(&other_host),
        "storage_wrong_host",
    )?;
    expect_value(store, host, REPLACEMENT)?;

    store.begin_write(host, REJECTED)?.cancel()?;
    expect_value(store, host, REPLACEMENT)?;
    revision = write_next(store, host, REPLACEMENT, revision)?;

    let oversized = Zeroizing::new(vec![0xa7; MAX_RECORD_BYTES + 1]);
    rejected(
        store.begin_write(host, oversized.as_slice()),
        "storage_invalid_input",
    )?;
    expect_value(store, host, REPLACEMENT)?;
    revision = write_next(store, host, b"", revision)?;
    let maximum = Zeroizing::new(vec![0xa7; MAX_RECORD_BYTES]);
    revision = write_next(store, host, maximum.as_slice(), revision)?;
    write_next(store, host, MARKER.as_bytes(), revision)?;

    // An abandoned transaction retires this connection even if fallback
    // rollback happens to succeed. Recovery must explicitly open a new owner.
    drop(store.begin_write(host, REJECTED)?);
    rejected(store.begin_read(host), "storage_unavailable")?;
    rejected(store.begin_write(host, REJECTED), "storage_unavailable")
}

pub(crate) fn run(path: &Path, key: &[u8; 32], store_id: &[u8; 16]) -> Result<()> {
    let mut host = fresh_host()?;
    let mut store = Store::open(path, key, store_id, &host, STORAGE_PLUGIN)?;
    let exercised = exercise(&mut store, &mut host);
    let engine = store.engine().clone();
    close_result(store, exercised)?;

    // The same encrypted record does not carry a former Host's approvals.
    let mut recovered_host = fresh_host()?;
    let mut recovered = Store::open(path, key, store_id, &recovered_host, STORAGE_PLUGIN)?;
    let restored = (|| {
        rejected(recovered.begin_read(&recovered_host), "permission_denied")?;
        rejected(
            recovered.begin_write(&recovered_host, REJECTED),
            "permission_denied",
        )?;
        decide(&mut recovered_host, Capability::StorageRead, Consent::Allow)?;
        expect_value(&mut recovered, &recovered_host, MARKER.as_bytes())?;
        rejected(
            recovered.begin_write(&recovered_host, REJECTED),
            "permission_denied",
        )
    })();
    close_result(recovered, restored)?;
    output_engine(engine, "authorized_verified")
}
