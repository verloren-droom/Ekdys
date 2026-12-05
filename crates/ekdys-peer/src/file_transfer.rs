//! A binary body on an already authenticated connection with a selected file.
//! Authorization, durable staging and the completion receipt belong to the caller.

mod encoding;
use encoding::FileEncoding;

use crate::{Control, Conversation, Listener, Pairing, Traffic};
use ring::digest::{Context, SHA256};
use std::{
    io::{Read, Write},
    net::SocketAddrV4,
    num::NonZeroU64,
    sync::{Mutex, RwLock, RwLockReadGuard},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

/// Stable candidate errors, including storage exhaustion during a final sync.
pub fn file_candidate_error(error: std::io::Error) -> &'static str {
    match error.kind() {
        std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => {
            "peer_file_storage_full"
        }
        _ => "peer_file_candidate_failed",
    }
}

const FILE_BUFFER_BYTES: usize = 256 * 1024;
const _: () = assert!(FILE_BUFFER_BYTES.is_multiple_of(ekdys_protection::MAX_PLAINTEXT_BYTES));
/// Explicitly paired per-file compression, with the same plaintext limits and receipts.
pub const COMPRESSIBLE_FILE_SCOPE: &str = "dev.ekdys.file-transfer.lz4";
pub const FILE_TRANSFER_SCOPE: &str = "dev.ekdys.file-transfer";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileContent {
    size: u64,
    sha256: [u8; 32],
}

impl FileContent {
    pub fn new(size: u64, sha256: [u8; 32]) -> Result<Self, &'static str> {
        if size == 0 {
            return Err("peer_file_size_invalid");
        }
        Ok(Self { size, sha256 })
    }

    pub fn size(self) -> u64 {
        self.size
    }

    pub fn sha256(self) -> [u8; 32] {
        self.sha256
    }

    fn descriptor(self) -> [u8; 40] {
        let mut bytes = [0; 40];
        bytes[..8].copy_from_slice(&self.size.to_be_bytes());
        bytes[8..].copy_from_slice(&self.sha256);
        bytes
    }

    fn check(self, digest: Context) -> Result<(), &'static str> {
        if digest.finish().as_ref() != self.sha256 {
            return Err("peer_file_digest_mismatch");
        }
        Ok(())
    }
}

/// Plaintext already verified against the selected private candidate. Only a
/// digest and a byte count survive the scan, never an unauthenticated wire state.
pub struct FilePrefix {
    bytes: u64,
    hash: Context,
}

impl Default for FilePrefix {
    fn default() -> Self {
        Self {
            bytes: 0,
            hash: Context::new(&SHA256),
        }
    }
}

impl FilePrefix {
    pub fn extend(&mut self, plaintext: &[u8]) -> std::io::Result<()> {
        self.bytes = self
            .bytes
            .checked_add(plaintext.len() as u64)
            .ok_or(std::io::ErrorKind::InvalidData)?;
        self.hash.update(plaintext);
        Ok(())
    }

    fn offer(&self) -> [u8; 46] {
        let mut offer = [0; 46];
        offer[..6].copy_from_slice(b"resume");
        offer[6..14].copy_from_slice(&self.bytes.to_be_bytes());
        offer[14..].copy_from_slice(self.hash.clone().finish().as_ref());
        offer
    }
}

/// Local body progress. Completion and durable publication have separate receipts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileProgress {
    pub total_bytes: u64,
    pub reused_bytes: u64,
    pub transferred_bytes: u64,
}

struct Progress<'a> {
    callback: &'a dyn Fn(FileProgress),
    value: FileProgress,
    last: Instant,
}

impl<'a> Progress<'a> {
    fn begin(
        callback: Option<&'a dyn Fn(FileProgress)>,
        total_bytes: u64,
        reused_bytes: u64,
    ) -> Option<Self> {
        let callback = callback?;
        let value = FileProgress {
            total_bytes,
            reused_bytes,
            transferred_bytes: 0,
        };
        callback(value);
        Some(Self {
            callback,
            value,
            last: Instant::now(),
        })
    }

    fn advance(&mut self, count: usize) {
        self.value.transferred_bytes += count as u64;
        let now = Instant::now();
        if self.value.transferred_bytes == self.value.total_bytes - self.value.reused_bytes
            || now.duration_since(self.last) >= Duration::from_millis(125)
        {
            (self.callback)(self.value);
            self.last = now;
        }
    }
}

/// A single independently authorized file. Only the dedicated pairing scope
/// may use this lifetime. Buffers are allocated after descriptor agreement.
pub struct FileTransfer<'a> {
    expected: FileContent,
    control: Control<'a>,
    admission: &'a FileTransfers,
    progress: Option<&'a dyn Fn(FileProgress)>,
    principal: [u8; 32],
}

/// One admission owner is shared by the data workers of a deployment. The
/// caller supplies an independent authenticated principal, never a wire ID.
pub struct FileTransfers {
    active: Mutex<Vec<[u8; 32]>>,
    parallel: usize,
    per_principal: usize,
    max_bytes: RwLock<Option<NonZeroU64>>,
}

impl FileTransfers {
    pub fn new(
        parallel: usize,
        per_principal: usize,
        max_bytes: Option<NonZeroU64>,
    ) -> Result<Self, &'static str> {
        if parallel == 0 || !(1..=parallel).contains(&per_principal) {
            return Err("peer_file_limits_invalid");
        }
        Ok(Self {
            active: Mutex::new(Vec::new()),
            parallel,
            per_principal,
            max_bytes: RwLock::new(max_bytes),
        })
    }

    /// Update the deployment's active policy. A cleared limit leaves the wire
    /// length and the caller's authorization, deadline and storage checks in force.
    pub fn set_max_bytes(&self, limit: Option<NonZeroU64>) {
        *self
            .max_bytes
            .write()
            .unwrap_or_else(|error| error.into_inner()) = limit;
    }

    fn size_guard(
        &self,
        size: u64,
    ) -> Result<RwLockReadGuard<'_, Option<NonZeroU64>>, &'static str> {
        let limit = self
            .max_bytes
            .read()
            .map_err(|_| "peer_file_admission_failed")?;
        if limit.is_some_and(|limit| size > limit.get()) {
            Err("file_transfer_too_large")
        } else {
            Ok(limit)
        }
    }

    fn check_size(&self, size: u64) -> Result<(), &'static str> {
        self.size_guard(size).map(drop)
    }

    pub fn admit<'a>(
        &'a self,
        principal: [u8; 32],
        expected: FileContent,
        authorized_until: Instant,
        cancelled: &'a dyn Fn() -> bool,
        before_release: &'a dyn Fn() -> Result<(), &'static str>,
    ) -> Result<FileTransfer<'a>, &'static str> {
        self.check_size(expected.size)?;
        let control = Control {
            deadline: authorized_until,
            before_release: Some(before_release),
            ..Control::new(Instant::now(), cancelled)
        };
        control.check_release()?;
        let mut active = self
            .active
            .lock()
            .map_err(|_| "peer_file_admission_failed")?;
        if active.len() >= self.parallel
            || active.iter().filter(|id| **id == principal).count() >= self.per_principal
        {
            return Err("peer_file_busy");
        }
        active.push(principal);
        Ok(FileTransfer {
            expected,
            control,
            admission: self,
            progress: None,
            principal,
        })
    }
}

impl Drop for FileTransfer<'_> {
    fn drop(&mut self) {
        let mut active = self
            .admission
            .active
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(index) = active.iter().position(|id| id == &self.principal) {
            active.swap_remove(index);
        }
    }
}

impl<'a> FileTransfer<'a> {
    /// Reports the initial checkpoint, periodic local body progress, and the
    /// last body byte. The callback should return promptly.
    pub fn with_progress(mut self, callback: &'a dyn Fn(FileProgress)) -> Self {
        self.progress = Some(callback);
        self
    }

    pub fn with_traffic(mut self, traffic: &'a Traffic) -> Self {
        self.control.traffic = Some(traffic);
        self
    }

    pub fn send(
        self,
        pairing: Pairing,
        address: SocketAddrV4,
        name: &str,
        source: &mut impl Read,
    ) -> Result<(), &'static str> {
        let encoding = FileEncoding::from_pairing(&pairing)?;
        pairing.converse(address, name, &self.control, |wire| {
            wire.send(&self.expected.descriptor())?;
            let offer = wire.receive()?;
            let resume = match offer.as_slice() {
                b"ready" => None,
                frame if frame.len() == 46 && frame.starts_with(b"resume") => {
                    let offset = u64::from_be_bytes(frame[6..14].try_into().unwrap());
                    if offset == 0 || offset > self.expected.size {
                        return Err("peer_file_checkpoint_invalid");
                    }
                    Some((offset, &frame[14..]))
                }
                _ => return Err("peer_file_descriptor_mismatch"),
            };
            wire.send_file_body(
                self.expected,
                source,
                self.admission,
                resume,
                self.progress,
                encoding,
            )?;
            self.admission.check_size(self.expected.size)?;
            wire.send(b"finish")?;
            wire.expect_file_frame(b"received")
        })
    }

    /// On error the caller must discard or reconcile its private candidate.
    /// A successful transfer still needs a separate authorized durable commit.
    pub fn receive(
        self,
        listener: &Listener,
        pairing: Pairing,
        candidate: &mut impl Write,
    ) -> Result<(), &'static str> {
        self.receive_from(listener, pairing, candidate, FilePrefix::default())
    }

    /// The caller has authenticated the prefix from this candidate and holds
    /// exclusive write ownership at its first missing byte.
    pub fn receive_from(
        self,
        listener: &Listener,
        pairing: Pairing,
        candidate: &mut impl Write,
        prefix: FilePrefix,
    ) -> Result<(), &'static str> {
        if prefix.bytes > self.expected.size {
            return Err("peer_file_checkpoint_invalid");
        }
        let encoding = FileEncoding::from_pairing(&pairing)?;
        listener.converse(pairing, &self.control, |wire| {
            wire.expect_file_frame(&self.expected.descriptor())?;
            self.admission.check_size(self.expected.size)?;
            if prefix.bytes == 0 {
                wire.send(b"ready")?;
            } else {
                wire.send(&prefix.offer())?;
            }
            wire.receive_file_body(
                self.expected,
                candidate,
                self.admission,
                prefix,
                self.progress,
                encoding,
            )?;
            wire.expect_file_frame(b"finish")?;
            wire.check_release()?;
            candidate.flush().map_err(file_candidate_error)?;
            self.admission.check_size(self.expected.size)?;
            wire.send(b"received")
        })
    }
}

impl Conversation<'_, '_> {
    fn expect_file_frame(&mut self, expected: &[u8]) -> Result<(), &'static str> {
        if self.receive()?.as_slice() != expected {
            return Err("peer_file_descriptor_mismatch");
        }
        self.control.check_release()
    }

    /// Send only after the caller selects and authorizes the same descriptor
    /// at both ends. A framing or I/O failure retires this exchange.
    fn send_file_body(
        &mut self,
        expected: FileContent,
        source: &mut impl Read,
        limits: &FileTransfers,
        resume: Option<(u64, &[u8])>,
        progress: Option<&dyn Fn(FileProgress)>,
        mut encoding: FileEncoding,
    ) -> Result<(), &'static str> {
        self.control.check_release()?;
        self.released = true;
        let mut buffer = Zeroizing::new(vec![
            0;
            expected.size.min(FILE_BUFFER_BYTES as u64) as usize
        ]);
        let mut digest = Context::new(&SHA256);
        let mut remaining = expected.size;
        if let Some((offset, expected_prefix)) = resume {
            let mut unread = offset;
            while unread > 0 {
                self.control.check_release()?;
                limits.check_size(expected.size)?;
                let bytes = &mut buffer[..unread.min(FILE_BUFFER_BYTES as u64) as usize];
                source
                    .read_exact(bytes)
                    .map_err(|_| "peer_file_source_failed")?;
                digest.update(bytes);
                unread -= bytes.len() as u64;
            }
            if digest.clone().finish().as_ref() != expected_prefix {
                return Err("peer_file_checkpoint_mismatch");
            }
            remaining -= offset;
        }
        let mut progress = Progress::begin(progress, expected.size, expected.size - remaining);
        while remaining > 0 {
            self.control.check()?;
            limits.check_size(expected.size)?;
            let bytes = &mut buffer[..remaining.min(FILE_BUFFER_BYTES as u64) as usize];
            source
                .read_exact(bytes)
                .map_err(|_| "peer_file_source_failed")?;
            digest.update(bytes);
            self.control.check_release()?;
            limits.check_size(expected.size)?;
            encoding.send(&mut self.stream, bytes)?;
            remaining -= bytes.len() as u64;
            if let Some(progress) = &mut progress {
                progress.advance(bytes.len());
            }
        }
        self.control.check()?;
        loop {
            match source.read(&mut buffer[..1]) {
                Ok(0) => break,
                Ok(_) => return Err("peer_file_size_invalid"),
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {
                    self.control.check()?
                }
                Err(_) => return Err("peer_file_source_failed"),
            }
        }
        expected.check(digest)?;
        self.control.check_release()?;
        self.stream.flush().map_err(|_| "peer_transport_failed")
    }

    /// Write into a private candidate. Only a successful return authorizes the
    /// caller to attempt its separately controlled commit. Failure may leave
    /// partial data in the candidate and the caller owns its cleanup.
    fn receive_file_body(
        &mut self,
        expected: FileContent,
        candidate: &mut impl Write,
        limits: &FileTransfers,
        prefix: FilePrefix,
        progress: Option<&dyn Fn(FileProgress)>,
        mut encoding: FileEncoding,
    ) -> Result<(), &'static str> {
        self.control.check_release()?;
        let mut buffer = Zeroizing::new(vec![
            0;
            expected.size.min(FILE_BUFFER_BYTES as u64) as usize
        ]);
        let mut digest = prefix.hash;
        let mut remaining = expected.size - prefix.bytes;
        let mut progress = Progress::begin(progress, expected.size, expected.size - remaining);
        while remaining > 0 {
            self.control.check()?;
            limits.check_size(expected.size)?;
            let bytes = &mut buffer[..remaining.min(FILE_BUFFER_BYTES as u64) as usize];
            encoding.receive(&mut self.stream, bytes)?;
            digest.update(bytes);
            self.control.check_release()?;
            {
                let _limit = limits.size_guard(expected.size)?;
                candidate.write_all(bytes).map_err(file_candidate_error)?;
            }
            remaining -= bytes.len() as u64;
            if let Some(progress) = &mut progress {
                progress.advance(bytes.len());
            }
        }
        expected.check(digest)?;
        self.control.check_release()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn independent_owners_share_capacity_and_authority_precedes_admission() {
        let slots = FileTransfers::new(2, 1, None).unwrap();
        let content = FileContent::new(u64::MAX, [1; 32]).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let admit =
            |principal| slots.admit([principal; 32], content, deadline, &|| false, &|| Ok(()));
        slots.set_max_bytes(NonZeroU64::new(1 << 30));
        assert_eq!(slots.check_size(1 << 30), Ok(()));
        assert_eq!(admit(1).err(), Some("file_transfer_too_large"));
        slots.set_max_bytes(None);
        let one = admit(1).unwrap();
        assert_eq!(admit(1).err(), Some("peer_file_busy"));
        let two = admit(2).unwrap();
        assert_eq!(admit(3).err(), Some("peer_file_busy"));
        drop(one);
        let three = admit(3).unwrap();
        drop((two, three));
        assert_eq!(
            slots
                .admit([1; 32], content, Instant::now(), &|| false, &|| Ok(()))
                .err(),
            Some("peer_deadline_exceeded")
        );
        assert_eq!(
            slots
                .admit([1; 32], content, deadline, &|| true, &|| Ok(()))
                .err(),
            Some("peer_cancelled")
        );
        assert_eq!(
            slots
                .admit([1; 32], content, deadline, &|| false, &|| Err("revoked"))
                .err(),
            Some("revoked")
        );
        assert!(admit(1).is_ok());
    }
}
