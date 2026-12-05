//! Fixed-size authenticated records for a caller-owned, private file candidate.
//! The independently selected binding identifies the object and its owner.
//! The caller owns admission, physical storage, durable publication and cleanup.
use crate::envelope::{ConfidentialKey, OVERHEAD_BYTES, SALT_BYTES};
use ring::digest::{Context, SHA256};
use std::io::{self, Read, Seek, SeekFrom, Write};
use zeroize::Zeroizing;

const BLOCK: usize = 256 * 1024;
const DOMAIN: &[u8] = b"Ekdys protected file block\0\x01";

struct Blocks<'a> {
    key: &'a ConfidentialKey,
    binding: Context,
    length: u64,
    processed: u64,
    record: Zeroizing<Vec<u8>>,
    failed: bool,
}

impl<'a> Blocks<'a> {
    fn new(key: &'a ConfidentialKey, object: &[u8; 32], length: u64) -> Self {
        let mut binding = Context::new(&SHA256);
        binding.update(DOMAIN);
        binding.update(object);
        binding.update(&length.to_be_bytes());
        Self {
            key,
            binding,
            length,
            processed: 0,
            record: Zeroizing::new(vec![0; length.min(BLOCK as u64) as usize + OVERHEAD_BYTES]),
            failed: false,
        }
    }
    fn binding(&self) -> [u8; 32] {
        let mut hash = self.binding.clone();
        hash.update(&self.processed.to_be_bytes());
        hash.finish().as_ref().try_into().expect("SHA-256 length")
    }
    fn next_len(&self) -> usize {
        (self.length - self.processed).min(BLOCK as u64) as usize
    }
    // I/O errors always propagate. Only the explicit copy-to-new operation can
    // retain an authenticated prefix after a later record fails authentication.
    fn scan_prefix(
        &mut self,
        source: &mut (impl Read + Seek),
        copy_valid_prefix: bool,
        mut authenticated: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut stored = source.seek(SeekFrom::End(0))?;
        source.rewind()?;
        while stored > 0 {
            let plaintext = self.next_len();
            if plaintext == 0 {
                if copy_valid_prefix {
                    break;
                }
                return Err(io::ErrorKind::InvalidData.into());
            }
            let encoded = plaintext + OVERHEAD_BYTES;
            if stored < encoded as u64 {
                break;
            }
            let binding = self.binding();
            let record = &mut self.record[..encoded];
            source.read_exact(record)?;
            if self.key.open_record(DOMAIN, &binding, record).is_err() {
                if copy_valid_prefix && self.processed > 0 {
                    break;
                }
                return Err(io::ErrorKind::InvalidData.into());
            }
            authenticated(&record[SALT_BYTES..SALT_BYTES + plaintext])?;
            self.processed += plaintext as u64;
            stored -= encoded as u64;
        }
        Ok(())
    }
    fn check(&self) -> io::Result<()> {
        if self.failed {
            return Err(io::Error::other("file_candidate_failed"));
        }
        Ok(())
    }
}

/// Stream bytes into an unpublished ciphertext candidate. After the declared
/// length, finish checks completeness and flushes the underlying writer.
pub struct SealedWriter<'a, W> {
    blocks: Blocks<'a>,
    target: W,
    filled: usize,
}

impl<'a, W: Write> SealedWriter<'a, W> {
    pub fn new(target: W, key: &'a ConfidentialKey, object: &[u8; 32], length: u64) -> Self {
        Self {
            blocks: Blocks::new(key, object, length),
            target,
            filled: 0,
        }
    }
    pub fn finish(mut self) -> io::Result<W> {
        self.flush()?;
        if self.blocks.processed != self.blocks.length {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(self.target)
    }
}

impl<'a, W: Read + Write + Seek> SealedWriter<'a, W> {
    /// Reopen the same exclusively owned candidate. Verify each complete record
    /// in order and overwrite a torn final record only when its replacement is ready.
    pub fn resume(
        target: W,
        key: &'a ConfidentialKey,
        object: &[u8; 32],
        length: u64,
        authenticated: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<Self> {
        let mut writer = Self::new(target, key, object, length);
        writer
            .blocks
            .scan_prefix(&mut writer.target, false, authenticated)?;
        Ok(writer)
    }
}

impl<'a, W: Write + Seek> SealedWriter<'a, W> {
    /// Copy only the verified prefix of an independently selected, read-only
    /// source to an empty, exclusively owned target. Keep the original intact.
    pub fn recover_from(
        mut target: W,
        mut source: impl Read + Seek,
        key: &'a ConfidentialKey,
        object: &[u8; 32],
        length: u64,
        mut authenticated: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<Self> {
        if target.seek(SeekFrom::End(0))? != 0 {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let mut writer = Self::new(target, key, object, length);
        let mut input = Blocks::new(key, object, length);
        input.scan_prefix(&mut source, true, |bytes| {
            authenticated(bytes)?;
            writer.write_all(bytes)
        })?;
        Ok(writer)
    }
}

impl<W: Write> Write for SealedWriter<'_, W> {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        let blocks = &mut self.blocks;
        blocks.check()?;
        if input.is_empty() {
            return Ok(0);
        }
        let length = blocks.next_len();
        if length == 0 {
            blocks.failed = true;
            return Err(io::ErrorKind::InvalidData.into());
        }
        let count = input.len().min(length - self.filled);
        let start = SALT_BYTES + self.filled;
        blocks.record[start..start + count].copy_from_slice(&input[..count]);
        self.filled += count;
        if self.filled == length {
            blocks.failed = true;
            let binding = blocks.binding();
            let record = &mut blocks.record[..length + OVERHEAD_BYTES];
            blocks
                .key
                .seal_record(DOMAIN, &binding, record)
                .map_err(|_| io::Error::other("file_candidate_seal_failed"))?;
            self.target.write_all(record)?;
            blocks.processed += length as u64;
            self.filled = 0;
            blocks.failed = false;
        }
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.blocks.check()?;
        if let Err(error) = self.target.flush() {
            self.blocks.failed = true;
            return Err(error);
        }
        Ok(())
    }
}

/// Authenticate each record before returning any bytes of that record. The
/// consumer checks EOF and the expected complete digest before publication.
pub struct SealedReader<'a, R> {
    blocks: Blocks<'a>,
    source: R,
    available: std::ops::Range<usize>,
    eof: bool,
}

impl<'a, R: Read> SealedReader<'a, R> {
    pub fn new(source: R, key: &'a ConfidentialKey, object: &[u8; 32], length: u64) -> Self {
        Self {
            blocks: Blocks::new(key, object, length),
            source,
            available: 0..0,
            eof: false,
        }
    }
}

impl<R: Read> Read for SealedReader<'_, R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let blocks = &mut self.blocks;
        blocks.check()?;
        if out.is_empty() || self.eof {
            return Ok(0);
        }
        if self.available.is_empty() {
            let length = blocks.next_len();
            blocks.failed = true;
            if length == 0 {
                if self.source.read(&mut [0])? != 0 {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                self.eof = true;
                blocks.failed = false;
                return Ok(0);
            }
            let binding = blocks.binding();
            let record = &mut blocks.record[..length + OVERHEAD_BYTES];
            self.source.read_exact(record)?;
            blocks
                .key
                .open_record(DOMAIN, &binding, record)
                .map_err(|_| io::Error::other("file_candidate_integrity"))?;
            blocks.processed += length as u64;
            self.available = SALT_BYTES..SALT_BYTES + length;
            blocks.failed = false;
        }
        let count = out.len().min(self.available.len());
        let start = self.available.start;
        out[..count].copy_from_slice(&blocks.record[start..start + count]);
        self.available.start += count;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn resume_recovers_only_authenticated_records_and_rejects_corruption() {
        let key = ConfidentialKey::new(Zeroizing::new([3; 32]));
        let object = [5; 32];
        let data = vec![23; 2 * BLOCK + 17];
        let length = data.len() as u64;
        let mut fresh = SealedWriter::new(Vec::new(), &key, &object, length);
        fresh.write_all(&data).unwrap();
        let ciphertext = fresh.finish().unwrap();
        let frame = BLOCK + OVERHEAD_BYTES;
        for end in [
            0,
            13,
            frame,
            frame + 19,
            ciphertext.len() - 1,
            ciphertext.len(),
        ] {
            let mut recovered = 0;
            let mut writer = SealedWriter::resume(
                Cursor::new(ciphertext[..end].to_vec()),
                &key,
                &object,
                length,
                |bytes| {
                    assert_eq!(bytes, &data[recovered..recovered + bytes.len()]);
                    recovered += bytes.len();
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(
                recovered,
                if end == ciphertext.len() {
                    data.len()
                } else {
                    end / frame * BLOCK
                }
            );
            writer.write_all(&data[recovered..]).unwrap();
            let complete = writer.finish().unwrap().into_inner();
            assert_eq!(complete.len(), ciphertext.len());
            let mut result = Vec::new();
            SealedReader::new(complete.as_slice(), &key, &object, length)
                .read_to_end(&mut result)
                .unwrap();
            assert_eq!(result, data);
        }
        let mut extra = ciphertext.clone();
        extra.push(0);
        let mut corrupt = ciphertext.clone();
        corrupt[frame - 1] ^= 1;
        for (input, binding, total) in [
            (&extra, &object, length),
            (&corrupt, &object, length),
            (&ciphertext, &[6; 32], length),
            (&ciphertext, &object, length + 1),
        ] {
            assert!(
                SealedWriter::resume(Cursor::new(input.clone()), &key, binding, total, |_| Ok(()))
                    .is_err()
            );
        }
    }

    #[test]
    fn recovery_preserves_a_damaged_source_and_refuses_an_existing_destination() {
        let key = ConfidentialKey::new(Zeroizing::new([8; 32]));
        let object = [11; 32];
        let length = BLOCK as u64 + 79;
        let mut writer = SealedWriter::new(Vec::new(), &key, &object, length);
        writer.write_all(&vec![3; length as usize]).unwrap();
        let mut source = writer.finish().unwrap();
        let fresh = || Cursor::new(Vec::new());
        source[0] ^= 1;
        assert!(
            SealedWriter::recover_from(
                fresh(),
                Cursor::new(&source),
                &key,
                &object,
                length,
                |_| Ok(())
            )
            .is_err()
        );
        let mut target = Cursor::new(vec![17; 9]);
        assert!(
            SealedWriter::recover_from(
                &mut target,
                Cursor::new(&source),
                &key,
                &object,
                length,
                |_| Ok(())
            )
            .is_err()
        );
        assert_eq!(target.into_inner(), vec![17; 9]);
    }

    #[test]
    fn authenticated_stream_checks_length_key_order_and_full_records() {
        let key = ConfidentialKey::new(Zeroizing::new([3; 32]));
        let other = ConfidentialKey::new(Zeroizing::new([4; 32]));
        let id = [7; 32];
        let mut data = vec![5; 2 * BLOCK + 13];
        data[BLOCK..].fill(6);
        let length = data.len() as u64;
        let mut writer = SealedWriter::new(Vec::new(), &key, &id, length);
        for part in data.chunks(27_113) {
            writer.write_all(part).unwrap();
        }
        let sealed = writer.finish().unwrap();
        let mut output = vec![];
        let mut reader = SealedReader::new(sealed.as_slice(), &key, &id, length);
        reader.read_to_end(&mut output).unwrap();
        assert_eq!(data, output);
        let mut reordered = sealed.clone();
        let record = BLOCK + crate::envelope::OVERHEAD_BYTES;
        let (first, rest) = reordered.split_at_mut(record);
        first.swap_with_slice(&mut rest[..record]);
        for (input, owner, binding, size) in [
            (reordered.as_slice(), &key, &id, length),
            (sealed.as_slice(), &other, &id, length),
            (sealed.as_slice(), &key, &[8; 32], length),
            (sealed.as_slice(), &key, &id, length - 1),
            (&sealed[..record - 1], &key, &id, length),
        ] {
            let mut reader = SealedReader::new(input, owner, binding, size);
            assert!(reader.read(&mut [0; 16]).is_err());
            assert!(reader.read(&mut [0; 16]).is_err());
        }
        let mut trailing = sealed;
        trailing.push(0);
        assert!(
            SealedReader::new(trailing.as_slice(), &key, &id, length)
                .read_to_end(&mut Vec::new())
                .is_err()
        );
        let mut short = SealedWriter::new(Vec::new(), &key, &id, length);
        short.write_all(&data[..17]).unwrap();
        assert!(short.finish().is_err());
        let mut short_target = [0; 1];
        let mut failed = SealedWriter::new(Cursor::new(&mut short_target[..]), &key, &id, 1);
        assert!(failed.write_all(&[1]).is_err());
        assert!(failed.finish().is_err());
    }
}
