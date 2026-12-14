//! Read the complete bounded header before allocating any TLS material.
use super::{LocalChannel, Pairing, Reference, input_error};
use ekdys_cli::peers::{
    MAX_CHAIN_BYTES, MAX_KEY_BYTES, MAX_REVOCATION_BYTES, MAX_ROOTS_BYTES, Revocations,
};
use std::io::Read;
use zeroize::Zeroizing;

type Bytes = Zeroizing<Vec<u8>>;

pub(super) struct Material {
    pub roots: Bytes,
    pub crls: Bytes,
    pub chain: Bytes,
    pub private_key: Bytes,
}

fn lengths(channel: &mut LocalChannel<'_>) -> Result<[usize; 4], &'static str> {
    let mut header = [[0; 4]; 4];
    channel
        .read_exact(header.as_flattened_mut())
        .map_err(input_error)?;
    let lengths = header.map(|bytes| u32::from_be_bytes(bytes) as usize);
    for (length, limit) in lengths.into_iter().zip([
        MAX_ROOTS_BYTES,
        MAX_REVOCATION_BYTES,
        MAX_CHAIN_BYTES,
        MAX_KEY_BYTES,
    ]) {
        if !(1..=limit).contains(&length) {
            return Err("peer_material_invalid");
        }
    }
    Ok(lengths)
}

pub(super) fn field(channel: &mut LocalChannel<'_>, length: usize) -> Result<Bytes, &'static str> {
    let mut bytes = Zeroizing::new(vec![0; length]);
    channel.read_exact(&mut bytes).map_err(input_error)?;
    Ok(bytes)
}

impl Material {
    pub(super) fn read(channel: &mut LocalChannel<'_>) -> Result<Self, &'static str> {
        let sizes = lengths(channel)?;
        Self::body(channel, sizes)
    }

    fn body(channel: &mut LocalChannel<'_>, sizes: [usize; 4]) -> Result<Self, &'static str> {
        Ok(Self {
            roots: field(channel, sizes[0])?,
            crls: field(channel, sizes[1])?,
            chain: field(channel, sizes[2])?,
            private_key: field(channel, sizes[3])?,
        })
    }

    pub(super) fn pairing(self, reference: Reference, crl: &str) -> Result<Pairing, &'static str> {
        let revocations = Revocations::new(crl, &self.crls)?;
        Pairing::new(
            reference,
            &self.roots,
            &self.chain,
            self.private_key,
            revocations,
        )
    }
}

pub(super) fn read_request(
    channel: &mut LocalChannel<'_>,
    reference: Reference,
    crl: &str,
    max_payload: usize,
) -> Result<(Pairing, Bytes), &'static str> {
    let sizes = lengths(channel)?;
    let mut header = [0; 4];
    channel.read_exact(&mut header).map_err(input_error)?;
    let length = u32::from_be_bytes(header) as usize;
    if length > max_payload {
        return Err("peer_material_invalid");
    }
    let material = Material::body(channel, sizes)?;
    let payload = field(channel, length)?;
    Ok((material.pairing(reference, crl)?, payload))
}
