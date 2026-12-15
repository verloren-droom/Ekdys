//! Exercise the native private directory and publication handles on each desktop.
#[path = "../../../tests/support/peer_pki.rs"]
mod pki;

use ekdys_cli::host::peers::{
    Mode,
    record::{PairingRecord, RECORD_CHARS, RecordKey, RecordMaterial},
};
use ekdys_peer::Control;
use pki::{Pki, SCOPE, hash};
use std::{fs, time::Instant};
use zeroize::Zeroizing;

#[test]
fn private_record_keeps_one_owner_and_replaces_only_the_confirmed_revision() {
    let pki = Pki::new();
    let path = pki.record_path("records");
    #[cfg(windows)]
    let path = {
        let directory = path.with_file_name("private");
        ekdys_private::files::PrivateSecurity::current_user()
            .unwrap()
            .create_directory(&directory)
            .unwrap();
        directory.join("peer.enc")
    };
    let profile = "1".repeat(64);
    let key = || RecordKey::new(Zeroizing::new([7; 32])).unwrap();
    let control = Control::new(Instant::now(), &|| false);
    let pin = pki.pin(1);
    let crl = hash(&pki.crls);
    let material = || RecordMaterial {
        device: None,
        peer_sha256: &pin,
        crl_sha256: &crl,
        scope: SCOPE,
        server_name: "peer.ekdys.test",
        roots: &pki.root,
        crls: &pki.crls,
        chain: pki.chain(0),
        private_key: pki.key(0),
    };
    let open = |digest: &str| PairingRecord::open(&path, &profile, digest, key(), &control);
    let prepare = || PairingRecord::prepare(&path, &profile, key(), material(), &control);
    let first = prepare().unwrap();
    let original = first.details().record_sha256;
    assert_eq!(open(&original).err(), Some("peer_pairing_busy"));
    let record = first.commit(&original, &control).unwrap();
    let bytes = fs::read(&path).unwrap();
    assert_eq!(bytes.len(), RECORD_CHARS);
    assert_eq!(hash(&bytes), original);
    let update = record.prepare_update(material(), &control).unwrap();
    assert_eq!(
        update.commit(&original, &control).err(),
        Some("peer_pairing_confirmation")
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(prepare().err(), Some("peer_pairing_exists"));
    let update = open(&original)
        .unwrap()
        .prepare_update(material(), &control)
        .unwrap();
    let next = update.details().record_sha256;
    update.commit(&next, &control).unwrap().close().unwrap();
    assert_eq!(open(&original).err(), Some("peer_pairing_hash_mismatch"));
    let revoke = open(&next).unwrap().prepare_revocation(&control).unwrap();
    let tombstone = revoke.details().record_sha256;
    revoke
        .commit(&tombstone, &control)
        .unwrap()
        .close()
        .unwrap();
    assert_eq!(open(&next).err(), Some("peer_pairing_hash_mismatch"));
    let mut revoked = open(&tombstone).unwrap();
    assert_eq!(
        revoked
            .select(Mode::Connect, "127.0.0.1:1".parse().unwrap(), &control)
            .err(),
        Some("peer_pairing_revoked")
    );
    revoked.close().unwrap();
    let alias = path.with_file_name("alias.enc");
    fs::hard_link(&path, &alias).unwrap();
    assert_eq!(open(&tombstone).err(), Some("peer_pairing_target_invalid"));
    fs::remove_file(alias).unwrap();
    open(&tombstone).unwrap().close().unwrap();
}
