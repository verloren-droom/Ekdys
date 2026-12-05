//! An explicitly paired file may use independent bounded LZ4 records until
//! the first poor saving. A zero marker switches the entire suffix to raw TLS.
use super::{COMPRESSIBLE_FILE_SCOPE, FILE_TRANSFER_SCOPE};
use crate::{Pairing, tls::Stream};
use ekdys_protection::{Compression, ENCODED_HEADER_BYTES, MAX_PLAINTEXT_BYTES, codec};
use std::io::{Read, Write};
use zeroize::Zeroizing;

pub(super) enum FileEncoding {
    Raw,
    Adaptive,
}

impl FileEncoding {
    pub(super) fn from_pairing(pairing: &Pairing) -> Result<Self, &'static str> {
        if pairing.has_scope(FILE_TRANSFER_SCOPE) {
            Ok(Self::Raw)
        } else if pairing.has_scope(COMPRESSIBLE_FILE_SCOPE) {
            Ok(Self::Adaptive)
        } else {
            Err("peer_scope_mismatch")
        }
    }

    pub(super) fn send(
        &mut self,
        stream: &mut Stream<'_, '_>,
        mut bytes: &[u8],
    ) -> Result<(), &'static str> {
        while matches!(self, Self::Adaptive) && !bytes.is_empty() {
            let (part, rest) = bytes.split_at(MAX_PLAINTEXT_BYTES.min(bytes.len()));
            let encoded = codec::encode(part, Compression::IfSmaller)
                .map_err(|_| "peer_file_encoding_invalid")?;
            // Include the envelope in the savings. Already encoded media incurs
            // one trial, then uses the same bulk writer as an ordinary file.
            if encoded.len() > part.len() - part.len() / 8 {
                stream
                    .write_all(&[0])
                    .and_then(|()| stream.flush())
                    .map_err(|_| "peer_transport_failed")?;
                *self = Self::Raw;
                break;
            }
            stream
                .write_all(&encoded)
                .map_err(|_| "peer_transport_failed")?;
            bytes = rest;
        }
        if !bytes.is_empty() {
            stream
                .write_file_block(bytes)
                .map_err(|_| "peer_transport_failed")?;
        }
        Ok(())
    }

    pub(super) fn receive(
        &mut self,
        stream: &mut impl Read,
        mut bytes: &mut [u8],
    ) -> Result<(), &'static str> {
        let invalid = "peer_file_encoding_invalid";
        while matches!(self, Self::Adaptive) && !bytes.is_empty() {
            let mut header = [0; ENCODED_HEADER_BYTES];
            stream
                .read_exact(&mut header[..1])
                .map_err(|_| "peer_transport_failed")?;
            if header[0] == 0 {
                *self = Self::Raw;
                break;
            }
            stream
                .read_exact(&mut header[1..])
                .map_err(|_| "peer_transport_failed")?;
            let length = u32::from_be_bytes(header[6..].try_into().unwrap()) as usize;
            let expected = bytes.len().min(MAX_PLAINTEXT_BYTES);
            if length >= expected {
                return Err(invalid);
            }
            let total = ENCODED_HEADER_BYTES + length;
            let record = codec::parse_header(&header, total).map_err(|_| invalid)?;
            if record.original_bytes() != expected || !record.is_compressed() {
                return Err(invalid);
            }
            let mut encoded = Zeroizing::new(vec![0; total]);
            encoded[..ENCODED_HEADER_BYTES].copy_from_slice(&header);
            stream
                .read_exact(&mut encoded[ENCODED_HEADER_BYTES..])
                .map_err(|_| "peer_transport_failed")?;
            let (part, rest) = bytes.split_at_mut(expected);
            codec::decode_into(&encoded, part).map_err(|_| invalid)?;
            bytes = rest;
        }
        stream
            .read_exact(bytes)
            .map_err(|_| "peer_transport_failed")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_record_extent_and_switches_to_raw_for_the_rest_of_the_stream() {
        let plaintext = vec![0xab; MAX_PLAINTEXT_BYTES];
        let record = codec::encode(&plaintext, Compression::IfSmaller).unwrap();
        let mut input = record.to_vec();
        input.extend_from_slice(b"\0media");
        let mut out = vec![0; plaintext.len() + 2];
        let mut stream = input.as_slice();
        let mut encoding = FileEncoding::Adaptive;
        encoding.receive(&mut stream, &mut out).unwrap();
        assert_eq!(out[..plaintext.len()], plaintext);
        assert_eq!(&out[plaintext.len()..], b"me");
        let mut tail = [0; 3];
        encoding.receive(&mut stream, &mut tail).unwrap();
        assert_eq!(&tail, b"dia");
        assert!(stream.is_empty());
        assert!(
            FileEncoding::Adaptive
                .receive(&mut record.as_slice(), &mut [0; 8])
                .is_err()
        );
        let mut truncated = &record[..record.len() - 1];
        assert!(
            FileEncoding::Adaptive
                .receive(&mut truncated, &mut out)
                .is_err()
        );
    }
}
