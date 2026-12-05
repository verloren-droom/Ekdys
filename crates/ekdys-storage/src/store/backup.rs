//! A committed copy becomes a closed, synchronized single-file backup.
//! Its public receipt is not a current-selection or key-custody authority.

use super::{PendingCopy, Store, candidate::StorageTickets};
use crate::Result;
use ekdys_core::Host;

/// Exact closed ciphertext identity. Retain it independently with the matching
/// sealed key reference; neither value proves global freshness or retirement.
pub struct BackupReceipt {
    ciphertext_hash: [u8; 32],
    bytes: u64,
}

impl BackupReceipt {
    pub fn ciphertext_hash(&self) -> &[u8; 32] {
        &self.ciphertext_hash
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

impl PendingCopy<'_> {
    /// Preserve normal copy admission and COMMIT authorization, then finalize
    /// only the destination under its original directory lease. After COMMIT,
    /// cancellation cannot undo the backup. A second pair of Host tickets gates
    /// delivery of its receipt; failure leaves the committed target for explicit
    /// reconciliation rather than deleting, overwriting or repeating the copy.
    pub fn commit_backup(self, host: &Host) -> Result<BackupReceipt> {
        let mut destination = self.commit(host)?;
        destination.backup_receipt(host)
    }
}

impl Store {
    fn backup_receipt(&mut self, host: &Host) -> Result<BackupReceipt> {
        let mut close_attempted = false;
        let finalized = (|| {
            // The copy's original tickets already admitted its COMMIT. These
            // additional tickets cover finalization and receipt delivery using
            // the same Host, with no cancellation after that admission point.
            let committed = || false;
            let tickets = StorageTickets::begin(self, host, &committed)
                .map_err(|_| "storage_backup_committed_authorization_failed")?;
            self.location
                .verify()
                .map_err(|_| "storage_backup_committed_file_failed")?;
            let connection = self
                .connection()
                .map_err(|_| "storage_backup_committed_checkpoint_failed")?;
            let checkpoint: (i64, i64, i64) = connection
                .query_row("PRAGMA main.wal_checkpoint(TRUNCATE)", [], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .map_err(|_| "storage_backup_committed_checkpoint_failed")?;
            match checkpoint {
                (0, 0, 0) => {}
                (1, _, _) => return Err("storage_backup_committed_checkpoint_busy"),
                _ => return Err("storage_backup_committed_checkpoint_failed"),
            }
            close_attempted = true;
            self.close()
                .map_err(|_| "storage_backup_committed_close_failed")?;
            let (ciphertext_hash, bytes) = self.location.backup_hash()?;
            tickets
                .finish(host, &self.context)
                .map_err(|_| "storage_backup_committed_authorization_failed")?;
            Ok(BackupReceipt {
                ciphertext_hash,
                bytes,
            })
        })();
        if let Err(error) = finalized {
            if !close_attempted && self.close().is_err() {
                return Err(match error {
                    "storage_backup_committed_authorization_failed" => {
                        "storage_backup_committed_authorization_close_failed"
                    }
                    "storage_backup_committed_file_failed" => {
                        "storage_backup_committed_file_close_failed"
                    }
                    "storage_backup_committed_checkpoint_busy" => {
                        "storage_backup_committed_checkpoint_busy_close_failed"
                    }
                    _ => "storage_backup_committed_checkpoint_close_failed",
                });
            }
            return Err(error);
        }
        finalized
    }
}

#[cfg(test)]
mod tests;
