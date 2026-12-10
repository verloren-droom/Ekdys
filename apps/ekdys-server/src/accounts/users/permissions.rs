//! Bounded policy history inside the original encrypted directory, no writer.
use super::*;

#[cfg(feature = "media")]
pub(super) mod media;
pub(super) const CAPACITY: usize = 64;
pub(super) const ROW: usize = 160;
const MAX_LIFETIME_MS: u64 = 900_000;

pub(super) struct Entry {
    pub revision: u64,
    pub user: [u8; 16],
    pub credential: Zeroizing<[u8; 32]>,
    pub issuer: [u8; 16],
    pub issuer_hash: [u8; 32],
    pub object: [u8; 32],
    pub issued: u64,
    pub expires: u64,
    pub granted: bool,
}

pub(super) fn encode(entries: &[Entry], bytes: &mut [u8]) {
    encode_selected(entries.iter(), bytes);
}

pub(super) fn encode_selected<'a>(
    entries: impl Iterator<Item = &'a Entry>,
    bytes: &mut [u8],
) -> usize {
    let mut count = 0;
    for (entry, row) in entries.zip(bytes.as_chunks_mut::<ROW>().0) {
        row[..8].copy_from_slice(&entry.revision.to_be_bytes());
        row[8..24].copy_from_slice(&entry.user);
        row[24..56].copy_from_slice(&*entry.credential);
        row[56..72].copy_from_slice(&entry.issuer);
        row[72..104].copy_from_slice(&entry.issuer_hash);
        row[104..136].copy_from_slice(&entry.object);
        row[136..144].copy_from_slice(&entry.issued.to_be_bytes());
        row[144..152].copy_from_slice(&entry.expires.to_be_bytes());
        row[152] = if entry.granted { 1 } else { 2 };
        count += 1;
    }
    count
}

pub(super) fn decode(
    bytes: &[u8],
    count: usize,
    revision: u64,
    has_user: &dyn Fn(&[u8; 16]) -> bool,
) -> Result<Vec<Entry>, &'static str> {
    let invalid = "user_directory_invalid";
    if count > CAPACITY || bytes[count * ROW..].iter().any(|b| *b != 0) {
        return Err(invalid);
    }
    let mut entries: Vec<Entry> = Vec::with_capacity(count);
    for row in bytes[..count * ROW].as_chunks::<ROW>().0 {
        let entry = Entry {
            revision: u64::from_be_bytes(row[..8].try_into().expect("fixed revision")),
            user: row[8..24].try_into().expect("fixed ID"),
            credential: Zeroizing::new(row[24..56].try_into().expect("fixed credential")),
            issuer: row[56..72].try_into().expect("fixed ID"),
            issuer_hash: row[72..104].try_into().expect("fixed digest"),
            object: row[104..136].try_into().expect("fixed digest"),
            issued: u64::from_be_bytes(row[136..144].try_into().expect("fixed time")),
            expires: u64::from_be_bytes(row[144..152].try_into().expect("fixed time")),
            granted: row[152] == 1,
        };
        if entry.revision == 0
            || entry.revision > revision
            || entry.issued == 0
            || entry.user == [0; 16]
            || !has_user(&entry.user)
            || *entry.credential == [0; 32]
            || entry.issuer == [0; 16]
            || entry.issuer_hash == [0; 32]
            || entry.object == [0; 32]
            || !matches!(row[152], 1 | 2)
            || row[153..].iter().any(|b| *b != 0)
            || entries
                .last()
                .is_some_and(|e| e.revision >= entry.revision || e.issued > entry.issued)
            || if entry.granted {
                entry.expires <= entry.issued || entry.expires - entry.issued > MAX_LIFETIME_MS
            } else {
                entry.expires != entry.issued
            }
        {
            return Err(invalid);
        }
        entries.push(entry);
    }
    Ok(entries)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Report {
    revision: String,
    user: String,
    issuer: String,
    issuer_hash: String,
    object: String,
    operation: &'static str,
    issued_millis: String,
    expires_millis: String,
}
pub(super) fn reports(entries: &[Entry]) -> Vec<Report> {
    entries
        .iter()
        .map(|e| Report {
            revision: e.revision.to_string(),
            user: format!("user:{}", encode_hex(&e.user)),
            issuer: format!("user:{}", encode_hex(&e.issuer)),
            issuer_hash: encode_hex(&e.issuer_hash),
            object: encode_hex(&e.object),
            operation: if e.granted { "grant" } else { "revoke" },
            issued_millis: e.issued.to_string(),
            expires_millis: e.expires.to_string(),
        })
        .collect()
}
