//! One bounded record envelope; no keys, authentication, streams or shared dictionaries.
//! The trusted caller must authenticate stored bytes before inspecting or decoding
//! them, using its AEAD or SQLCipher page authentication. Integrity checks during
//! trusted opening need not grant plaintext access; ordinary access and delivery
//! still require the owner's authorization. Encoding itself supplies no protection;
//! the caller must authorize writes and authenticate and encrypt the result.

use crate::{
    Compression, ENCODED_HEADER_BYTES, MAX_ENCODED_BYTES, MAX_PLAINTEXT_BYTES, ProtectionError,
};
use lz4_flex::block::{compress_into, decompress_into, get_maximum_output_size};
use zeroize::{Zeroize, Zeroizing};

const VERSION: u8 = 1;
const RAW: u8 = 0;
/// Zero-based offset of the encoding byte, for bounded storage-side slicing.
pub const ENCODING_OFFSET: usize = 1;
/// Encoding marker used when an authenticated envelope contains one LZ4 block.
pub const COMPRESSED_ENCODING: u8 = 1;

/// Validated structure, not proof of authentication or a valid compressed block.
/// Only the envelope contains the authoritative original byte length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordHeader {
    original_bytes: usize,
    compressed: bool,
}

impl RecordHeader {
    pub fn original_bytes(&self) -> usize {
        self.original_bytes
    }

    pub fn is_compressed(&self) -> bool {
        self.compressed
    }
}

/// Check exactly one header against the full authenticated encoded length.
/// Compressed payload syntax is checked by validate or decode, not by this
/// metadata-only operation. No bytes are copied or allocated here.
pub fn parse_header(header: &[u8], encoded_bytes: usize) -> Result<RecordHeader, ProtectionError> {
    if header.len() != ENCODED_HEADER_BYTES
        || !(ENCODED_HEADER_BYTES..=MAX_ENCODED_BYTES).contains(&encoded_bytes)
        || header[0] != VERSION
    {
        return Err(ProtectionError::InvalidEncoding);
    }
    let original_bytes = u32::from_be_bytes(
        header[2..6]
            .try_into()
            .map_err(|_| ProtectionError::InvalidEncoding)?,
    ) as usize;
    let payload_bytes = u32::from_be_bytes(
        header[6..ENCODED_HEADER_BYTES]
            .try_into()
            .map_err(|_| ProtectionError::InvalidEncoding)?,
    ) as usize;
    if original_bytes > MAX_PLAINTEXT_BYTES || payload_bytes != encoded_bytes - ENCODED_HEADER_BYTES
    {
        return Err(ProtectionError::InvalidEncoding);
    }
    let compressed = match header[ENCODING_OFFSET] {
        RAW if payload_bytes == original_bytes => false,
        COMPRESSED_ENCODING if payload_bytes > 0 && payload_bytes < original_bytes => true,
        _ => return Err(ProtectionError::InvalidEncoding),
    };
    Ok(RecordHeader {
        original_bytes,
        compressed,
    })
}

/// Encode after the caller's current authorization check, before encryption.
/// The trusted caller chooses whether the record has a safe compression boundary.
pub fn encode(
    plaintext: &[u8],
    compression: Compression,
) -> Result<Zeroizing<Vec<u8>>, ProtectionError> {
    if plaintext.len() > MAX_PLAINTEXT_BYTES {
        return Err(ProtectionError::InvalidInput);
    }
    let capacity = match compression {
        Compression::Disabled => plaintext.len(),
        Compression::IfSmaller => get_maximum_output_size(plaintext.len()),
    };
    let mut encoded = Zeroizing::new(vec![0; ENCODED_HEADER_BYTES + capacity]);
    let compressed = match compression {
        Compression::Disabled => None,
        Compression::IfSmaller => {
            let length = compress_into(plaintext, &mut encoded[ENCODED_HEADER_BYTES..])
                .map_err(|_| ProtectionError::Encoding)?;
            (length < plaintext.len()).then_some(length)
        }
    };
    let (encoding, length) = match compressed {
        Some(length) => (COMPRESSED_ENCODING, length),
        None => {
            encoded[ENCODED_HEADER_BYTES..ENCODED_HEADER_BYTES + plaintext.len()]
                .copy_from_slice(plaintext);
            (RAW, plaintext.len())
        }
    };
    encoded[0] = VERSION;
    encoded[ENCODING_OFFSET] = encoding;
    // Both lengths were bounded before allocation and fit in the fixed format.
    encoded[2..6].copy_from_slice(&(plaintext.len() as u32).to_be_bytes());
    encoded[6..ENCODED_HEADER_BYTES].copy_from_slice(&(length as u32).to_be_bytes());
    let end = ENCODED_HEADER_BYTES + length;
    encoded[end..].zeroize();
    encoded.truncate(end);
    Ok(encoded)
}

/// Validate a complete authenticated record without copying its encoded bytes.
/// Raw payloads require only structural checks. Compressed payloads are actually
/// decoded into a fresh bounded buffer which is erased before return or error.
pub fn validate(encoded: &[u8]) -> Result<RecordHeader, ProtectionError> {
    let header = encoded_header(encoded)?;
    if header.is_compressed() {
        drop(decompress(&encoded[ENCODED_HEADER_BYTES..], header)?);
    }
    Ok(header)
}

/// Decode only after the caller's AEAD or SQLCipher authentication succeeds.
/// This consumes the caller's owned buffer. No partial result escapes.
pub fn decode(mut encoded: Zeroizing<Vec<u8>>) -> Result<Zeroizing<Vec<u8>>, ProtectionError> {
    let header = encoded_header(&encoded)?;
    if header.is_compressed() {
        decompress(&encoded[ENCODED_HEADER_BYTES..], header)
    } else {
        // Reuse the authenticated buffer; no second raw-plaintext allocation.
        encoded.copy_within(ENCODED_HEADER_BYTES.., 0);
        encoded[header.original_bytes()..].zeroize();
        encoded.truncate(header.original_bytes());
        Ok(encoded)
    }
}

/// Decode an authenticated owner-borrowed record into one owned plaintext buffer.
/// SQLCipher callers can borrow a row until this call returns; no reference is
/// retained. The source owner remains responsible for its original bytes.
/// Header bounds and the complete compressed block are checked before delivery;
/// malformed input never returns a partial plaintext buffer.
pub fn decode_borrowed(encoded: &[u8]) -> Result<Zeroizing<Vec<u8>>, ProtectionError> {
    let header = encoded_header(encoded)?;
    let payload = &encoded[ENCODED_HEADER_BYTES..];
    if header.is_compressed() {
        decompress(payload, header)
    } else {
        // Copy only the raw plaintext, without an encoded temporary or shifting
        // the copied header out of a second buffer.
        Ok(Zeroizing::new(payload.to_vec()))
    }
}

/// Decode an authenticated record directly into an exact-size caller buffer.
/// A failed decompression erases any partially produced output.
pub fn decode_into(encoded: &[u8], output: &mut [u8]) -> Result<(), ProtectionError> {
    let header = encoded_header(encoded)?;
    if output.len() != header.original_bytes() {
        return Err(ProtectionError::InvalidEncoding);
    }
    let payload = &encoded[ENCODED_HEADER_BYTES..];
    if header.is_compressed() {
        decompress_exact(payload, output)
    } else {
        output.copy_from_slice(payload);
        Ok(())
    }
}

fn encoded_header(encoded: &[u8]) -> Result<RecordHeader, ProtectionError> {
    parse_header(
        encoded
            .get(..ENCODED_HEADER_BYTES)
            .ok_or(ProtectionError::InvalidEncoding)?,
        encoded.len(),
    )
}

fn decompress(payload: &[u8], header: RecordHeader) -> Result<Zeroizing<Vec<u8>>, ProtectionError> {
    // Only validated headers reach this private helper. A false authenticated
    // length still cannot allocate beyond the fixed plaintext bound. The output
    // starts zeroed and is erased on failure or when validation discards it.
    let mut plaintext = Zeroizing::new(vec![0; header.original_bytes()]);
    decompress_exact(payload, &mut plaintext)?;
    Ok(plaintext)
}

fn decompress_exact(payload: &[u8], output: &mut [u8]) -> Result<(), ProtectionError> {
    if decompress_into(payload, output).is_ok_and(|written| written == output.len()) {
        Ok(())
    } else {
        output.zeroize();
        Err(ProtectionError::InvalidEncoding)
    }
}

#[cfg(test)]
mod tests;
