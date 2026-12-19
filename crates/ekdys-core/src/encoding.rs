//! Canonical lowercase hexadecimal for bounded protocol metadata.
//!
//! Encoding and decoding provide no authenticity, authorization or freshness.
//! Callers retain their own field lengths, purpose checks and secret owners.

/// Decode exactly `SIZE` bytes. Uppercase, whitespace and non-ASCII are refused.
/// No temporary string or heap allocation is needed; the caller owns the array.
pub fn parse_hex<const SIZE: usize>(value: &str) -> Option<[u8; SIZE]> {
    let mut decoded = [0; SIZE];
    decode_hex(value, &mut decoded)?;
    Some(decoded)
}

/// Decode the public nonzero account identifier used by views and management.
pub fn parse_user_id(value: &str) -> Option<[u8; 16]> {
    value
        .strip_prefix("user:")
        .and_then(parse_hex)
        .filter(|id| *id != [0; 16])
}

/// Encode an account ID without allocating an intermediate hex string.
pub fn encode_user_id(id: &[u8; 16]) -> String {
    let mut text = String::new();
    write_user_id(&mut text, id);
    text
}

/// Replace a scratch buffer while scanning public account identifiers.
pub fn write_user_id(text: &mut String, id: &[u8; 16]) {
    text.clear();
    text.reserve("user:".len() + 2 * id.len());
    text.push_str("user:");
    append_hex(text, id);
}

/// Decode canonical hex into a caller-sized buffer.
pub fn decode_hex(value: &str, decoded: &mut [u8]) -> Option<()> {
    fn digit(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        }
    }
    if value.len() != decoded.len().checked_mul(2)? {
        return None;
    }
    for (target, pair) in decoded.iter_mut().zip(value.as_bytes().as_chunks::<2>().0) {
        *target = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(())
}

/// Encode public metadata into one canonical string. Secret output needs a
/// caller-owned zeroizing buffer instead of this ordinary returned String.
pub fn encode_hex(bytes: &[u8]) -> String {
    let mut encoded = String::with_capacity(bytes.len() * 2);
    append_hex(&mut encoded, bytes);
    encoded
}

/// Append public metadata to an existing buffer, e.g. a prefixed identifier.
pub fn append_hex(encoded: &mut String, bytes: &[u8]) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    for byte in bytes {
        encoded.push(char::from(DIGITS[usize::from(byte >> 4)]));
        encoded.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_text_reuses_the_buffer_and_matches_the_canonical_parser() {
        let mut text = encode_user_id(&[1; 16]);
        assert_eq!(text, "user:01010101010101010101010101010101");
        let capacity = text.capacity();
        write_user_id(&mut text, &[0xaf; 16]);
        assert_eq!(text.capacity(), capacity);
        assert_eq!(parse_user_id(&text), Some([0xaf; 16]));
        assert!(parse_user_id(&text.to_ascii_uppercase()).is_none());
        assert!(parse_user_id(&encode_user_id(&[0; 16])).is_none());
    }

    #[test]
    fn canonical_bytes_and_malformed_input_do_not_change_later_decoding() {
        let bytes = std::array::from_fn::<_, 256, _>(|n| n as u8);
        let text = encode_hex(&bytes);
        let mut prefixed = String::from("prefix:");
        append_hex(&mut prefixed, &bytes);
        assert_eq!(&prefixed[7..], text);
        assert_eq!(text.len(), 512);
        assert_eq!(parse_hex::<256>(&text), Some(bytes));
        for invalid in ["0", "000", "aA", "ff\n", " ff", "é", "ｆ", "0\0"] {
            assert_eq!(parse_hex::<1>(invalid), None, "{invalid:?}");
        }
        assert_eq!(parse_hex::<0>(""), Some([]));
        assert_eq!(parse_hex::<1>("00"), Some([0]));
        assert_eq!(parse_hex::<1>("ff"), Some([255]));
    }
}
