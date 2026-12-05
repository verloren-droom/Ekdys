//! Actual SQLCipher compatibility checks with synthetic data, never product storage.
mod authorization_journey;
mod authorized;
mod recovery;

use rusqlite::{Connection, OpenFlags, params, types::ValueRef};
use serde_json::{Value, json};
use std::{
    fs::OpenOptions,
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    process::ExitCode,
    time::Duration,
};
use zeroize::Zeroizing;

const CONTEXT: &str = "ekdys.storage-check.synthetic.v1";
const MARKER: &str = "EKDYS_SQLCIPHER_SYNTHETIC_RECORD_2026_11_05";
const STORAGE_PLUGIN: &str = "dev.ekdys.storage";
const MAX_RECORD_BYTES: usize = 65_536;
type Result<T> = std::result::Result<T, &'static str>;

fn output(value: Value) -> Result<()> {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    serde_json::to_writer(&mut output, &value).map_err(|_| "storage_output_failed")?;
    output
        .write_all(b"\n")
        .and_then(|()| output.flush())
        .map_err(|_| "storage_output_failed")
}

fn output_engine(mut engine: Value, stage: &str) -> Result<()> {
    engine["stage"] = json!(stage);
    output(engine)
}

fn end_of_input(input: &mut impl Read) -> Result<()> {
    let mut extra = [0];
    if input.read(&mut extra).map_err(|_| "storage_input_failed")? != 0 {
        return Err("storage_input_trailing");
    }
    Ok(())
}

fn open(path: &Path, key: &[u8; 32]) -> Result<(Connection, Value)> {
    // Neither mode can silently create a missing database through SQLite.
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| "storage_open_failed")?;
    let mut encoded = Zeroizing::new(String::with_capacity(67));
    encoded.push_str("x'");
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for byte in key {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 15)]));
    }
    encoded.push('\'');
    // The key is the first database operation. The library may retain internal
    // SQL/key copies; zeroizing these caller buffers does not cover every copy.
    connection
        .pragma_update(None, "key", encoded.as_str())
        .map_err(|_| "storage_key_failed")?;
    connection
        .pragma_update(None, "cipher_memory_security", "ON")
        .map_err(|_| "storage_config_failed")?;
    connection
        .busy_timeout(Duration::from_millis(250))
        .map_err(|_| "storage_config_failed")?;
    // Setting a key alone does not authenticate an existing file. Read its
    // schema before issuing SQL that would otherwise obscure a wrong-key error.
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
    let provider: String = connection
        .pragma_query_value(None, "cipher_provider", |row| row.get(0))
        .map_err(|_| "storage_cipher_unavailable")?;
    if cipher.split_whitespace().next() != Some("4.20.0")
        || sqlite != "3.54.1"
        || provider != "commoncrypto"
    {
        return Err("storage_engine_mismatch");
    }
    let hmac: String = connection
        .pragma_query_value(None, "cipher_use_hmac", |row| row.get(0))
        .map_err(|_| "storage_config_failed")?;
    let algorithm: String = connection
        .pragma_query_value(None, "cipher_hmac_algorithm", |row| row.get(0))
        .map_err(|_| "storage_config_failed")?;
    let memory: String = connection
        .pragma_query_value(None, "cipher_memory_security", |row| row.get(0))
        .map_err(|_| "storage_config_failed")?;
    let (temporary, extensions): (bool, bool) = connection
        .query_row(
            "SELECT sqlite_compileoption_used('TEMP_STORE=3'), sqlite_compileoption_used('OMIT_LOAD_EXTENSION')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| "storage_config_failed")?;
    if hmac != "1" || algorithm != "HMAC_SHA512" || memory != "1" || !temporary || !extensions {
        return Err("storage_config_failed");
    }
    Ok((
        connection,
        json!({"cipher_version": cipher, "sqlite_version": sqlite, "provider": provider}),
    ))
}

fn verify_context(
    connection: &Connection,
    expected_store_id: &[u8; 16],
    expected_plugin: &str,
) -> Result<()> {
    let context_matches = connection
        .query_row(
            "SELECT context, store_id, plugin_id FROM verification_context WHERE id=1",
            [],
            |row| {
                let domain_matches = matches!(
                    row.get_ref(0)?,
                    ValueRef::Text(domain) if domain == CONTEXT.as_bytes()
                );
                let target_matches = matches!(
                    row.get_ref(1)?,
                    ValueRef::Blob(store_id) if store_id == expected_store_id
                );
                let plugin_matches = matches!(
                    row.get_ref(2)?,
                    ValueRef::Text(plugin) if plugin == expected_plugin.as_bytes()
                );
                Ok(domain_matches && target_matches && plugin_matches)
            },
        )
        .map_err(|_| "storage_context_failed")?;
    if !context_matches {
        return Err("storage_context_failed");
    }
    Ok(())
}

fn configure_writes(connection: &Connection) -> Result<()> {
    connection
        .execute_batch(
            "PRAGMA temp_store=MEMORY; PRAGMA synchronous=FULL; PRAGMA wal_autocheckpoint=0;",
        )
        .map_err(|_| "storage_config_failed")?;
    let journal: String = connection
        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
        .map_err(|_| "storage_config_failed")?;
    if journal != "wal" {
        return Err("storage_config_failed");
    }
    Ok(())
}

fn verify(connection: &Connection, expected_store_id: &[u8; 16]) -> Result<()> {
    let checked: String = connection
        .pragma_query_value(None, "integrity_check", |row| row.get(0))
        .map_err(|_| "storage_integrity_failed")?;
    if checked != "ok" {
        return Err("storage_integrity_failed");
    }
    let mut statement = connection
        .prepare("PRAGMA cipher_integrity_check")
        .map_err(|_| "storage_integrity_failed")?;
    if statement
        .query([])
        .and_then(|mut rows| rows.next().map(|row| row.is_some()))
        .map_err(|_| "storage_integrity_failed")?
    {
        return Err("storage_integrity_failed");
    }
    // The expected target comes from the trusted caller, not the database.
    // A valid encrypted database for another target must not expose a record.
    verify_context(connection, expected_store_id, STORAGE_PLUGIN)?;
    let matches: bool = connection
        .query_row(
            "SELECT revision, value FROM verification_records WHERE id=1",
            [],
            |row| {
                Ok(row.get::<_, i64>(0)? > 0
                    && matches!(row.get_ref(1)?, ValueRef::Blob(value) if value == MARKER.as_bytes()))
            },
        )
        .map_err(|_| "storage_record_failed")?;
    if !matches {
        return Err("storage_context_failed");
    }
    Ok(())
}

fn close(connection: Connection) -> Result<()> {
    connection.close().map_err(|_| "storage_close_failed")
}

fn run() -> Result<()> {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let mode = arguments
        .first()
        .and_then(|argument| argument.to_str())
        .ok_or("storage_invalid_arguments")?;
    let expected_arguments = match mode {
        "create" | "open" | "authorized" | "failures" | "seal-recovery" => 2,
        "recover" => 3,
        _ => return Err("storage_invalid_arguments"),
    };
    if arguments.len() != expected_arguments {
        return Err("storage_invalid_arguments");
    }
    let path = Path::new(&arguments[1]);
    let stdin = io::stdin();
    let mut input = stdin.lock();
    if mode == "seal-recovery" {
        return recovery::seal(path, &mut input);
    }
    if mode == "recover" {
        return recovery::recover(path, Path::new(&arguments[2]), &mut input);
    }
    let create = mode == "create";
    let mut key = Zeroizing::new([0; 32]);
    input
        .read_exact(&mut *key)
        .map_err(|_| "storage_key_input")?;
    let mut store_id = [0; 16];
    input
        .read_exact(&mut store_id)
        .map_err(|_| "storage_context_input")?;
    if !create {
        end_of_input(&mut input)?;
    }
    if mode == "authorized" {
        return authorization_journey::run(path, &key, &store_id);
    }
    if mode == "failures" {
        return authorized::failures::run(path, &key, &store_id);
    }
    if create {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|_| "storage_create_failed")?;
    }
    let (mut connection, engine) = open(path, &key)?;
    drop(key);
    if !create {
        let result = verify(&connection, &store_id);
        close(connection)?;
        result?;
        return output_engine(engine, "verified");
    }
    configure_writes(&connection)?;
    let transaction = connection
        .transaction()
        .map_err(|_| "storage_write_failed")?;
    transaction
        .execute_batch("CREATE TABLE verification_context(id INTEGER PRIMARY KEY CHECK(id=1), context TEXT NOT NULL, store_id BLOB NOT NULL CHECK(length(store_id)=16), plugin_id TEXT NOT NULL); CREATE TABLE verification_records(id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision>0), value BLOB NOT NULL CHECK(typeof(value)='blob' AND length(value)<=65536));")
        .map_err(|_| "storage_write_failed")?;
    transaction
        .execute(
            "INSERT INTO verification_context VALUES(1, ?1, ?2, ?3)",
            params![CONTEXT, store_id.as_slice(), STORAGE_PLUGIN],
        )
        .map_err(|_| "storage_write_failed")?;
    transaction
        .execute(
            "INSERT INTO verification_records VALUES(1, 1, ?1)",
            [MARKER.as_bytes()],
        )
        .map_err(|_| "storage_write_failed")?;
    transaction.commit().map_err(|_| "storage_commit_failed")?;
    verify(&connection, &store_id)?;
    output_engine(engine, "wal_ready")?;
    let mut acknowledgement = [0];
    input
        .read_exact(&mut acknowledgement)
        .map_err(|_| "storage_input_failed")?;
    if acknowledgement != *b"c" {
        return Err("storage_input_invalid");
    }
    end_of_input(&mut input)?;
    let (busy, log, checkpointed): (i64, i64, i64) = connection
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(|_| "storage_checkpoint_failed")?;
    if (busy, log, checkpointed) != (0, 0, 0) {
        return Err("storage_checkpoint_failed");
    }
    close(connection)?;
    output(json!({"stage": "closed"}))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => {
            let stderr = io::stderr();
            let mut error = stderr.lock();
            let _ = writeln!(error, "{code}").and_then(|()| error.flush());
            ExitCode::FAILURE
        }
    }
}
