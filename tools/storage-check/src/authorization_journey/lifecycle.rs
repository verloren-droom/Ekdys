//! Host lifecycle changes must invalidate real decrypted and transactional work.
use super::{REJECTED, REPLACEMENT, decide, expect_value, manifest, rejected, write_next};
use crate::{Result, STORAGE_PLUGIN, authorized::Store};
use ekdys_core::{Capability, Consent, Host};

fn approve(host: &mut Host) -> Result<()> {
    decide(host, Capability::StorageRead, Consent::Allow)?;
    decide(host, Capability::StorageWrite, Consent::Allow)
}

fn approve_after_unlock(host: &mut Host) -> Result<()> {
    host.unlock_authorization().map_err(|error| error.code())?;
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        rejected(
            host.check_call(STORAGE_PLUGIN, capability)
                .map_err(|error| error.code()),
            "plugin_disabled",
        )?;
    }
    host.enable(STORAGE_PLUGIN).map_err(|error| error.code())?;
    // Activation of optional declarations cannot restore their old grants.
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        rejected(
            host.check_call(STORAGE_PLUGIN, capability)
                .map_err(|error| error.code()),
            "permission_denied",
        )?;
    }
    approve(host)
}

fn reinstall(host: &mut Host) -> Result<()> {
    host.uninstall(STORAGE_PLUGIN)
        .map_err(|error| error.code())?;
    host.install(manifest()).map_err(|error| error.code())?;
    host.enable(STORAGE_PLUGIN).map_err(|error| error.code())?;
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        rejected(
            host.check_call(STORAGE_PLUGIN, capability)
                .map_err(|error| error.code()),
            "permission_denied",
        )?;
    }
    Ok(())
}

pub(super) fn run(store: &mut Store, host: &mut Host, mut revision: u64) -> Result<u64> {
    expect_value(store, host, REPLACEMENT)?;
    let pending = store.begin_read(host)?;
    host.disable(STORAGE_PLUGIN).map_err(|error| error.code())?;
    rejected(
        host.check_call(STORAGE_PLUGIN, Capability::StorageRead)
            .map_err(|error| error.code()),
        "plugin_disabled",
    )?;
    host.enable(STORAGE_PLUGIN).map_err(|error| error.code())?;
    rejected(pending.finish(host), "stale_ticket")?;
    expect_value(store, host, REPLACEMENT)?;
    revision = write_next(store, host, REPLACEMENT, revision)?;

    let pending = store.begin_write(host, REJECTED)?;
    host.disable(STORAGE_PLUGIN).map_err(|error| error.code())?;
    rejected(
        host.check_call(STORAGE_PLUGIN, Capability::StorageWrite)
            .map_err(|error| error.code()),
        "plugin_disabled",
    )?;
    host.enable(STORAGE_PLUGIN).map_err(|error| error.code())?;
    rejected(pending.commit(host), "stale_ticket")?;
    expect_value(store, host, REPLACEMENT)?;
    // A new real commit proves the rejected candidate did not consume a revision.
    revision = write_next(store, host, REPLACEMENT, revision)?;

    // Locking must reject already decrypted output and roll back a real UPDATE.
    // Reopening the control plane and approving again cannot revive either
    // candidate, including when it completes after the new authorization.
    for approved_before_finish in [false, true] {
        let pending = store.begin_read(host)?;
        host.lock_authorization();
        if approved_before_finish {
            approve_after_unlock(host)?;
        }
        let expected = if approved_before_finish {
            "stale_ticket"
        } else {
            "authorization_locked"
        };
        rejected(pending.finish(host), expected)?;
        if !approved_before_finish {
            rejected(store.begin_read(host), "authorization_locked")?;
            rejected(store.begin_write(host, REJECTED), "authorization_locked")?;
            approve_after_unlock(host)?;
        }
        expect_value(store, host, REPLACEMENT)?;
        revision = write_next(store, host, REPLACEMENT, revision)?;

        let pending = store.begin_write(host, REJECTED)?;
        host.lock_authorization();
        if approved_before_finish {
            approve_after_unlock(host)?;
        }
        rejected(pending.commit(host), expected)?;
        if !approved_before_finish {
            rejected(store.begin_read(host), "authorization_locked")?;
            rejected(store.begin_write(host, REJECTED), "authorization_locked")?;
            approve_after_unlock(host)?;
        }
        expect_value(store, host, REPLACEMENT)?;
        revision = write_next(store, host, REPLACEMENT, revision)?;
    }

    // Consume old candidates both before and after new approval. Neither a
    // matching plugin ID nor fresh grants may restore their former generation.
    for approved_before_finish in [false, true] {
        let pending = store.begin_read(host)?;
        reinstall(host)?;
        if approved_before_finish {
            approve(host)?;
        }
        rejected(pending.finish(host), "stale_ticket")?;
        if !approved_before_finish {
            rejected(store.begin_read(host), "permission_denied")?;
            rejected(store.begin_write(host, REJECTED), "permission_denied")?;
            approve(host)?;
        }
        expect_value(store, host, REPLACEMENT)?;
        revision = write_next(store, host, REPLACEMENT, revision)?;

        let pending = store.begin_write(host, REJECTED)?;
        reinstall(host)?;
        if approved_before_finish {
            approve(host)?;
        }
        rejected(pending.commit(host), "stale_ticket")?;
        if !approved_before_finish {
            rejected(store.begin_read(host), "permission_denied")?;
            rejected(store.begin_write(host, REJECTED), "permission_denied")?;
            approve(host)?;
        }
        expect_value(store, host, REPLACEMENT)?;
        revision = write_next(store, host, REPLACEMENT, revision)?;
    }
    Ok(revision)
}
