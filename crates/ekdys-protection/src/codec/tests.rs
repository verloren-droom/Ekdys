use super::*;

#[test]
fn every_truncated_compressed_record_is_refused_before_a_new_record_recovers() {
    let original = b"synthetic repeated record ".repeat(100);
    let encoded = encode(&original, Compression::IfSmaller).unwrap();
    assert_eq!(encoded[ENCODING_OFFSET], COMPRESSED_ENCODING);
    for end in 0..encoded.len() {
        assert_eq!(
            validate(&encoded[..end]).unwrap_err(),
            ProtectionError::InvalidEncoding
        );
        assert_eq!(
            decode_borrowed(&encoded[..end]).unwrap_err(),
            ProtectionError::InvalidEncoding
        );
        let truncated = Zeroizing::new(encoded[..end].to_vec());
        assert_eq!(
            decode(truncated).unwrap_err(),
            ProtectionError::InvalidEncoding
        );
        let valid = encode(&original, Compression::IfSmaller).unwrap();
        assert_eq!(decode(valid).unwrap().as_slice(), original);
    }
    let mut trailing = Zeroizing::new(encoded.to_vec());
    trailing.push(0);
    assert_eq!(
        validate(&trailing).unwrap_err(),
        ProtectionError::InvalidEncoding
    );
    assert_eq!(
        decode_borrowed(&trailing).unwrap_err(),
        ProtectionError::InvalidEncoding
    );
    assert_eq!(
        decode(trailing).unwrap_err(),
        ProtectionError::InvalidEncoding
    );
    assert_eq!(decode(encoded).unwrap().as_slice(), original);
}

#[test]
fn bounded_bad_matches_never_return_output_from_a_previous_decode() {
    let input = vec![0xa5; MAX_PLAINTEXT_BYTES];
    assert_eq!(
        decode(encode(&input, Compression::IfSmaller).unwrap())
            .unwrap()
            .as_slice(),
        input
    );
    // Malformed match offsets from the upstream class of buffer-leak bugs.
    // Each call owns fresh zeroed output, including after an earlier success.
    for payload in [
        &[0x00, 0x00, 0x00][..],
        &[0x00, 0x01, 0x00][..],
        &[0xf0, 0xff][..],
    ] {
        let mut encoded = vec![VERSION, COMPRESSED_ENCODING];
        encoded.extend_from_slice(&(MAX_PLAINTEXT_BYTES as u32).to_be_bytes());
        encoded.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        encoded.extend_from_slice(payload);
        // A structurally valid header cannot certify a malformed compressed
        // payload. Full validation and decoding must both execute the decoder.
        let header = parse_header(&encoded[..ENCODED_HEADER_BYTES], encoded.len()).unwrap();
        assert_eq!(header.original_bytes(), MAX_PLAINTEXT_BYTES);
        assert!(header.is_compressed());
        assert_eq!(
            validate(&encoded).unwrap_err(),
            ProtectionError::InvalidEncoding
        );
        assert_eq!(
            decode_borrowed(&encoded).unwrap_err(),
            ProtectionError::InvalidEncoding
        );
        assert_eq!(
            decode(Zeroizing::new(encoded)).unwrap_err(),
            ProtectionError::InvalidEncoding
        );
        assert_eq!(
            decode(encode(b"new independent value", Compression::Disabled).unwrap())
                .unwrap()
                .as_slice(),
            b"new independent value"
        );
    }
}

#[test]
fn authenticated_record_metadata_keeps_logical_size_and_encoded_bytes_independent() {
    for original in [
        Vec::new(),
        vec![0x7f],
        b"private independent repeated record ".repeat(100),
        vec![0xa5; MAX_PLAINTEXT_BYTES],
    ] {
        for compression in [Compression::Disabled, Compression::IfSmaller] {
            let encoded = encode(&original, compression).unwrap();
            let unchanged = encoded.to_vec();
            let header = parse_header(&encoded[..ENCODED_HEADER_BYTES], encoded.len()).unwrap();
            assert_eq!(header.original_bytes(), original.len());
            assert_eq!(validate(&encoded).unwrap(), header);
            assert_eq!(encoded.as_slice(), unchanged);
            assert_eq!(
                header.is_compressed(),
                encoded.len() < original.len() + ENCODED_HEADER_BYTES
            );
            if compression == Compression::Disabled {
                assert!(!header.is_compressed());
                assert_eq!(encoded.len(), original.len() + ENCODED_HEADER_BYTES);
            }
            assert_eq!(decode_borrowed(&encoded).unwrap().as_slice(), original);
            assert_eq!(encoded.as_slice(), unchanged);
            assert_eq!(decode(encoded).unwrap().as_slice(), original);
        }
    }
}

#[test]
fn stored_headers_refuse_ambiguous_or_unbounded_metadata_before_a_valid_record_recovers() {
    let original = b"independent record";
    let encoded = encode(original, Compression::Disabled).unwrap();
    let header = &encoded[..ENCODED_HEADER_BYTES];
    for end in 0..ENCODED_HEADER_BYTES {
        assert_eq!(
            parse_header(&header[..end], encoded.len()).unwrap_err(),
            ProtectionError::InvalidEncoding
        );
    }
    assert_eq!(
        parse_header(&encoded, encoded.len()).unwrap_err(),
        ProtectionError::InvalidEncoding
    );
    for full_length in [
        0,
        ENCODED_HEADER_BYTES - 1,
        encoded.len() - 1,
        encoded.len() + 1,
        MAX_ENCODED_BYTES + 1,
        usize::MAX,
    ] {
        assert_eq!(
            parse_header(header, full_length).unwrap_err(),
            ProtectionError::InvalidEncoding
        );
    }
    let mut invalid_headers = Vec::new();
    for (index, byte) in [
        (0, 0),
        (0, VERSION + 1),
        (ENCODING_OFFSET, COMPRESSED_ENCODING + 1),
        (ENCODING_OFFSET, COMPRESSED_ENCODING),
    ] {
        let mut invalid = header.to_vec();
        invalid[index] = byte;
        invalid_headers.push(invalid);
    }
    for (start, number) in [
        (2, (MAX_PLAINTEXT_BYTES + 1) as u32),
        (2, u32::MAX),
        (6, 0),
        (6, u32::MAX),
    ] {
        let mut invalid = header.to_vec();
        invalid[start..start + 4].copy_from_slice(&number.to_be_bytes());
        invalid_headers.push(invalid);
    }
    for invalid in invalid_headers {
        assert_eq!(
            parse_header(&invalid, encoded.len()).unwrap_err(),
            ProtectionError::InvalidEncoding
        );
        let mut stored = invalid;
        stored.extend_from_slice(original);
        assert_eq!(
            validate(&stored).unwrap_err(),
            ProtectionError::InvalidEncoding
        );
        assert_eq!(
            decode_borrowed(&stored).unwrap_err(),
            ProtectionError::InvalidEncoding
        );
        assert_eq!(
            decode(Zeroizing::new(stored)).unwrap_err(),
            ProtectionError::InvalidEncoding
        );
        assert_eq!(validate(&encoded).unwrap().original_bytes(), original.len());
    }
    // An authenticated compressed marker must describe a nonempty payload
    // strictly smaller than its nonempty original, even before decompression.
    for original_bytes in [0u32, 1, u32::MAX] {
        let mut empty = vec![VERSION, COMPRESSED_ENCODING];
        empty.extend_from_slice(&original_bytes.to_be_bytes());
        empty.extend_from_slice(&0u32.to_be_bytes());
        assert_eq!(
            validate(&empty).unwrap_err(),
            ProtectionError::InvalidEncoding
        );
        assert_eq!(
            decode_borrowed(&empty).unwrap_err(),
            ProtectionError::InvalidEncoding
        );
    }
    assert_eq!(decode(encoded).unwrap().as_slice(), original);
}
