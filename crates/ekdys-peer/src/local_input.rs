//! Shared bounded TLS material framing for an already authenticated local controller.
#[cfg(unix)]
use crate::PasswordServer;
use crate::{Pairing, Reference, Revocations, current::Client};
use ekdys_core::encoding::encode_hex;
use std::{
    io::Read,
    net::{Ipv4Addr, SocketAddrV4},
};
use zeroize::Zeroizing;
fn read(input: &mut impl Read, bytes: &mut [u8]) -> Result<(), &'static str> {
    input.read_exact(bytes).map_err(|error| match error.kind() {
        std::io::ErrorKind::TimedOut => "peer_local_deadline",
        std::io::ErrorKind::UnexpectedEof => "peer_local_input_invalid",
        _ => "peer_local_io",
    })
}
fn fields<const N: usize>(
    input: &mut impl Read,
    maximums: [usize; N],
) -> Result<[Zeroizing<Vec<u8>>; N], &'static str> {
    let mut lengths = [[0; 4]; N];
    for length in &mut lengths {
        read(input, length)?;
    }
    let mut fields = std::array::from_fn(|_| Zeroizing::new(Vec::new()));
    for ((field, length), max) in fields.iter_mut().zip(lengths).zip(maximums) {
        let length = u32::from_be_bytes(length) as usize;
        if length == 0 || length > max {
            return Err("peer_material_invalid");
        }
        field.resize(length, 0);
        read(input, field)?;
    }
    Ok(fields)
}
impl Pairing {
    pub fn read_local(
        input: &mut impl Read,
        pin: &[u8],
        scope: &str,
    ) -> Result<Self, &'static str> {
        if pin.len() != 32 {
            return Err("peer_material_invalid");
        }
        let [roots, revocations, chain, key] = fields(
            input,
            [
                crate::MAX_ROOTS_BYTES,
                crate::MAX_REVOCATION_BYTES,
                crate::MAX_CHAIN_BYTES,
                crate::MAX_KEY_BYTES,
            ],
        )?;
        let mut crl = [0; 32];
        read(input, &mut crl)?;
        Self::new(
            Reference::new(&encode_hex(pin), scope)?,
            &roots,
            &chain,
            key,
            Revocations::new(&encode_hex(&crl), &revocations)?,
        )
    }
}
#[cfg(unix)]
impl PasswordServer {
    pub fn read_local(input: &mut impl Read) -> Result<Self, &'static str> {
        let mut source = [0; 4];
        read(input, &mut source)?;
        let [chain, key] = fields(input, [crate::MAX_CHAIN_BYTES, crate::MAX_KEY_BYTES])?;
        Self::new(&chain, key, Ipv4Addr::from(source))
    }
}
impl Client {
    pub fn read_local(input: &mut impl Read) -> Result<Self, &'static str> {
        let mut header = [0; 40];
        read(input, &mut header)?;
        let address = SocketAddrV4::new(
            Ipv4Addr::new(header[0], header[1], header[2], header[3]),
            u16::from_be_bytes([header[4], header[5]]),
        );
        crate::validate_address(address, false)?;
        let length = u16::from_be_bytes([header[38], header[39]]) as usize;
        if !(1..=253).contains(&length) {
            return Err("current_peer_invalid");
        }
        let mut name = [0; 253];
        read(input, &mut name[..length])?;
        let name = std::str::from_utf8(&name[..length]).map_err(|_| "current_peer_invalid")?;
        let pairing = Pairing::read_local(input, &header[6..38], crate::current::SCOPE)?;
        Self::new(&pairing, address, name, &encode_hex(&header[6..38]))
    }
}
