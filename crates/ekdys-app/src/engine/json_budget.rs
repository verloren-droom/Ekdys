use serde::Serialize;
use std::io::{self, Write};
#[cfg(all(feature = "sqlcipher", unix))]
use zeroize::Zeroizing;

struct BudgetWriter<W> {
    inner: W,
    remaining: usize,
}

impl<W: Write> Write for BudgetWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.remaining {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let written = self.inner.write(bytes)?;
        self.remaining -= written;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Measure the compact encoding without allocating an output buffer.
pub(super) fn fits_json_budget(value: &impl Serialize, limit: usize) -> bool {
    serde_json::to_writer(
        BudgetWriter {
            inner: io::sink(),
            remaining: limit,
        },
        value,
    )
    .is_ok()
}

#[cfg(all(feature = "sqlcipher", unix))]
pub(super) fn serialize_json_with_budget(
    value: &impl Serialize,
    limit: usize,
) -> serde_json::Result<Zeroizing<String>> {
    let mut buffer = Zeroizing::new(Vec::new());
    serde_json::to_writer(
        BudgetWriter {
            inner: &mut *buffer,
            remaining: limit,
        },
        value,
    )?;
    let text = String::from_utf8(std::mem::take(&mut *buffer)).expect("serde_json produces UTF-8");
    Ok(Zeroizing::new(text))
}

#[cfg(all(test, feature = "sqlcipher", unix))]
mod tests {
    use super::*;

    #[test]
    fn bounded_json_encoding_counts_escaping_and_utf8_bytes() {
        let value = ["\u{0001}", "汉", "\\\""];
        let expected = serde_json::to_string(&value).unwrap();
        let len = expected.len();
        for limit in [len - 1, len, len + 1] {
            let encoded = serialize_json_with_budget(&value, limit);
            assert_eq!(fits_json_budget(&value, limit), limit >= len);
            if limit >= len {
                assert_eq!(&*encoded.unwrap(), &expected);
            } else {
                assert!(encoded.unwrap_err().is_io());
            }
        }
    }
}
