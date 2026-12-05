//! Replace an authenticated record's snapshot selection, optionally with a new root.

use super::{ProviderRecordReceipt, RecordChange, parse_hex, parse_reference, transfer};
use crate::authorization::sealed::AuthorizationKey;
use std::path::Path;
use zeroize::Zeroizing;

/// Independently selected source and replacement snapshot. This plan owns no
/// secret and cannot change deployment, purposes, status, signer, caller or root.
pub struct ProviderSnapshotPlan {
    expected: [u8; 32],
    deployment: [u8; 16],
    snapshot: [u8; 32],
}

impl ProviderSnapshotPlan {
    pub fn from_hex(
        source_hash: &str,
        deployment_id: &str,
        snapshot_hash: &str,
    ) -> Result<Self, &'static str> {
        let (expected, deployment) = parse_reference(source_hash, deployment_id)?;
        let snapshot = parse_hex(snapshot_hash)
            .filter(|value| *value != [0; 32])
            .ok_or("invalid_provider_record_snapshot")?;
        Ok(Self {
            expected,
            deployment,
            snapshot,
        })
    }

    /// Authenticate the source and retain its protected contents under a new
    /// external master and exact snapshot. The source remains usable; publishing
    /// a current selection and retiring old credentials are external duties.
    pub fn store(
        &self,
        source: &Path,
        source_master: &AuthorizationKey,
        destination: &Path,
        destination_master: Zeroizing<[u8; 32]>,
    ) -> Result<ProviderRecordReceipt, &'static str> {
        transfer(
            source,
            (&self.expected, &self.deployment),
            source_master,
            destination,
            destination_master,
            RecordChange::Snapshot(self.snapshot),
        )
    }
}

/// Independently selected source and successor snapshot for a supplied-root
/// replacement. The existing authenticated signer and caller stay opaque.
pub struct ProviderRootPlan {
    selection: ProviderSnapshotPlan,
}

impl ProviderRootPlan {
    pub fn from_hex(
        source_hash: &str,
        deployment_id: &str,
        snapshot_hash: &str,
    ) -> Result<Self, &'static str> {
        Ok(Self {
            selection: ProviderSnapshotPlan::from_hex(source_hash, deployment_id, snapshot_hash)?,
        })
    }

    /// Retain a Ready successor with a different root, snapshot and external
    /// master. This does not inspect the snapshot, publish current selection,
    /// rotate inner data keys, or revoke the still-usable source credentials.
    pub fn store(
        &self,
        source: &Path,
        source_master: &AuthorizationKey,
        destination: &Path,
        destination_master: Zeroizing<[u8; 32]>,
        root: Zeroizing<[u8; 32]>,
    ) -> Result<ProviderRecordReceipt, &'static str> {
        transfer(
            source,
            (&self.selection.expected, &self.selection.deployment),
            source_master,
            destination,
            destination_master,
            RecordChange::Root {
                snapshot: self.selection.snapshot,
                root,
            },
        )
    }
}
