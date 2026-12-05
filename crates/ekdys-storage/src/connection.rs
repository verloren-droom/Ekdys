//! Explicit SQLCipher backend configuration, independent of a platform provider.

use crate::{MAX_RECORD_BYTES, Result, location::Location};
use rusqlite::{Connection, OpenFlags, config::DbConfig, limits::Limit};
use std::time::Duration;
use zeroize::Zeroizing;

// Maintenance floors from the verified upstream releases. Updating the native
// build also requires actual engine/security and recovery qualification.
const MIN_SQLCIPHER: [u32; 3] = [4, 20, 0];
const MIN_SQLITE: [u32; 3] = [3, 54, 1];

/// Retain a native connection whenever explicit close could not confirm release.
pub(crate) struct Failure {
    pub(crate) code: &'static str,
    // Only failed explicit cleanup needs retained ownership. Keep this rare
    // error small even when Connection includes compiled statement storage.
    pub(crate) connection: Option<Box<Connection>>,
}

impl Failure {
    pub(crate) fn new(code: &'static str) -> Self {
        Self {
            code,
            connection: None,
        }
    }
}

fn version(value: &str) -> Option<[u32; 3]> {
    let mut parts = value.split_whitespace().next()?.split('.');
    let result = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    if parts.next().is_some() {
        return None;
    }
    Some(result)
}

pub(crate) fn open(
    location: &Location,
    key: Zeroizing<[u8; 32]>,
) -> std::result::Result<Connection, Failure> {
    location.verify().map_err(Failure::new)?;
    let connection = Connection::open_with_flags(
        location.path(),
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| Failure::new("storage_unavailable"))?;
    // Only the three fixed record-read programs use this connection-local cache.
    // rusqlite resets each statement and clears its bindings before reuse; rows
    // remain request-owned, and closing this connection finalizes the programs.
    connection.set_prepared_statement_cache_capacity(3);
    let prepared = (|| {
        // The pragma helper copies its value into an ordinary SQL String.
        // Build the complete fixed statement under one zeroizing owner instead;
        // single-quoted SQL preserves the same x'hex' raw-key value.
        const PREFIX: &str = "PRAGMA key='x''";
        const SUFFIX: &str = "''';";
        let mut key_sql = Zeroizing::new(String::with_capacity(
            PREFIX.len() + key.len() * 2 + SUFFIX.len(),
        ));
        key_sql.push_str(PREFIX);
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for byte in key.iter() {
            key_sql.push(char::from(HEX[usize::from(byte >> 4)]));
            key_sql.push(char::from(HEX[usize::from(byte & 15)]));
        }
        key_sql.push_str(SUFFIX);
        connection
            .execute_batch(key_sql.as_str())
            .map_err(|_| "storage_key_failed")?;
        drop(key_sql);
        connection
            .pragma_update(None, "cipher_memory_security", "ON")
            .map_err(|_| "storage_config_failed")?;
        connection
            .pragma_update(None, "temp_store", "MEMORY")
            .map_err(|_| "storage_config_failed")?;
        connection
            .pragma_update(None, "trusted_schema", "OFF")
            .map_err(|_| "storage_config_failed")?;
        connection
            .set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)
            .map_err(|_| "storage_config_failed")?;
        // Bound SQLite's own row materialization before it can hand a value to
        // the Rust decoder. These are per connection, never process globals.
        connection
            .set_limit(Limit::SQLITE_LIMIT_LENGTH, (MAX_RECORD_BYTES + 4096) as i32)
            .map_err(|_| "storage_config_failed")?;
        connection
            .set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)
            .map_err(|_| "storage_config_failed")?;
        connection
            .busy_timeout(Duration::from_millis(250))
            .map_err(|_| "storage_config_failed")?;
        connection
            .query_row("SELECT count(*) FROM sqlite_schema", [], |row| {
                row.get::<_, i64>(0)
            })
            .map_err(|_| "storage_integrity_failed")?;
        let cipher: String = connection
            .pragma_query_value(None, "cipher_version", |row| row.get(0))
            .map_err(|_| "storage_cipher_unavailable")?;
        let sqlite: String = connection
            .query_row("SELECT sqlite_version()", [], |row| row.get(0))
            .map_err(|_| "storage_cipher_unavailable")?;
        let cipher = version(&cipher).ok_or("storage_engine_mismatch")?;
        let sqlite = version(&sqlite).ok_or("storage_engine_mismatch")?;
        if cipher[0] != MIN_SQLCIPHER[0]
            || cipher < MIN_SQLCIPHER
            || sqlite[0] != MIN_SQLITE[0]
            || sqlite < MIN_SQLITE
        {
            return Err("storage_engine_mismatch");
        }
        for (name, expected) in [
            ("cipher_use_hmac", "1"),
            ("cipher_hmac_algorithm", "HMAC_SHA512"),
            ("cipher_kdf_algorithm", "PBKDF2_HMAC_SHA512"),
            ("cipher_plaintext_header_size", "0"),
            ("cipher_memory_security", "1"),
        ] {
            let actual: String = connection
                .pragma_query_value(None, name, |row| row.get(0))
                .map_err(|_| "storage_config_failed")?;
            if actual != expected {
                return Err("storage_config_failed");
            }
        }
        let (temporary, extensions): (bool, bool) = connection.query_row(
            "SELECT sqlite_compileoption_used('TEMP_STORE=3'), sqlite_compileoption_used('OMIT_LOAD_EXTENSION')",
            [], |row| Ok((row.get(0)?, row.get(1)?)),
        ).map_err(|_| "storage_config_failed")?;
        if !temporary || !extensions {
            return Err("storage_config_failed");
        }
        location.verify()
    })();
    if let Err(error) = prepared {
        return Err(reject(connection, error));
    }
    Ok(connection)
}

pub(crate) fn configure_writes(connection: &Connection) -> Result<()> {
    connection
        .execute_batch("PRAGMA synchronous=FULL; PRAGMA wal_autocheckpoint=0;")
        .map_err(|_| "storage_config_failed")?;
    let journal: String = connection
        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
        .map_err(|_| "storage_config_failed")?;
    let synchronous: i64 = connection
        .pragma_query_value(None, "synchronous", |row| row.get(0))
        .map_err(|_| "storage_config_failed")?;
    if journal != "wal" || synchronous != 2 {
        return Err("storage_config_failed");
    }
    Ok(())
}

pub(crate) fn reject(connection: Connection, code: &'static str) -> Failure {
    match close(connection) {
        Ok(()) => Failure::new(code),
        Err(connection) => Failure {
            code: match code {
                "storage_initialization_unknown" => "storage_initialization_unknown_close_failed",
                "storage_initialization_unknown_rollback_failed" => {
                    "storage_initialization_unknown_rollback_close_failed"
                }
                "storage_rollback_failed" => "storage_rollback_close_failed",
                _ => "storage_close_failed",
            },
            connection: Some(Box::new(connection)),
        },
    }
}

pub(crate) fn close(connection: Connection) -> std::result::Result<(), Connection> {
    connection.close().map_err(|(connection, _)| connection)
}
