//! Immutable issuer CRLs selected independently by the trusted local caller.
//! A signature or nextUpdate does not establish a globally current selection.
use ekdys_core::encoding::parse_hex;
use ring::digest::{SHA256, digest};
use rustls::pki_types::{CertificateRevocationListDer, pem::PemObject};

pub const MAX_REVOCATION_BYTES: usize = 65536;
const MAX_LISTS: usize = 4;

/// Independently selected input bytes, not a grant or signature verification.
/// Pairing transfers the bounded lists to rustls's two standard verifiers.
pub struct Revocations {
    pub(super) lists: Vec<CertificateRevocationListDer<'static>>,
    pub(super) sha256: [u8; 32],
}
impl Revocations {
    /// The expected hash must come from the independent trusted selection,
    /// never from the CRL, a remote response or plugin-supplied input.
    pub fn new(expected: &str, pem: &[u8]) -> Result<Self, &'static str> {
        let expected: [u8; 32] = parse_hex(expected).ok_or("peer_revocation_reference_invalid")?;
        if pem.is_empty() || pem.len() > MAX_REVOCATION_BYTES {
            return Err("peer_revocation_invalid");
        }
        if digest(&SHA256, pem).as_ref() != expected {
            return Err("peer_revocation_reference_mismatch");
        }
        let mut lists = Vec::new();
        for list in CertificateRevocationListDer::pem_slice_iter(pem) {
            if lists.len() == MAX_LISTS {
                return Err("peer_revocation_invalid");
            }
            lists.push(list.map_err(|_| "peer_revocation_invalid")?);
        }
        if lists.is_empty() {
            return Err("peer_revocation_invalid");
        }
        Ok(Self {
            lists,
            sha256: expected,
        })
    }
}
