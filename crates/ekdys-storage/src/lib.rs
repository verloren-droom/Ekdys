//! Host-authorized encrypted records with an explicit native SQLCipher backend.
//! Namespace selection belongs to the trusted caller; it is not a subject ACL.

pub type Result<T> = std::result::Result<T, &'static str>;

#[cfg(all(feature = "sqlcipher", unix))]
pub use ekdys_protection::Compression;

#[cfg(all(feature = "sqlcipher", not(unix)))]
compile_error!("the SQLCipher storage adapter currently requires a Unix target");

#[cfg(all(feature = "sqlcipher", unix))]
mod connection;
#[cfg(all(feature = "sqlcipher", unix))]
mod keys;
#[cfg(all(feature = "sqlcipher", unix))]
mod location;
#[cfg(all(feature = "sqlcipher", unix))]
mod model;
#[cfg(all(feature = "sqlcipher", unix))]
mod store;

#[cfg(all(feature = "sqlcipher", unix))]
pub use keys::{DataKey, SEALED_KEY_BYTES, SealedKey};
#[cfg(all(feature = "sqlcipher", unix))]
pub use model::{
    Context, Limits, MAX_READ_RANGE_BYTES, MAX_RECORD_BYTES, ReadRange, Record, RecordChunk,
    valid_identifier,
};
#[cfg(all(feature = "sqlcipher", unix))]
pub use store::{
    BackupReceipt, EventKey, PendingCopy, PendingHandoff, PendingRead, PendingReadRange,
    PendingRecordRewrite, PendingWrite, RecordEdit, RecordLookup, Store,
};
