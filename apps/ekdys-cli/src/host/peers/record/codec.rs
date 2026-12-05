//! Fixed padded format. All parsing follows complete envelope authentication.
use super::{RECORD_CHARS, RecordMaterial};
use crate::peers::{
    MAX_CHAIN_BYTES, MAX_KEY_BYTES, MAX_REVOCATION_BYTES, MAX_ROOTS_BYTES, Pairing, Reference,
    Revocations, device::DeviceBinding,
};
use ekdys_core::encoding::{decode_hex, encode_hex, parse_hex};
use ekdys_private::envelope::ConfidentialKey;
use ring::rand::{SecureRandom, SystemRandom};
use zeroize::Zeroizing;
pub(super) const PLAIN_BYTES: usize = 196608;
const DOMAIN: &[u8] = b"Ekdys local peer pairing\0\x01";
const HEADER: usize = 215;
#[derive(Clone)]
pub(super) struct Metadata {
    pub id: [u8; 16],
    pub revision: u64,
    pub revoked: bool,
    pub peer: String,
    pub crl: String,
    pub scope: String,
    pub name: String,
    pub device: Option<DeviceBinding>,
}
fn header(meta: &Metadata, sizes: [usize; 4]) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    if meta.scope.len() > 96 || meta.name.len() > 253 {
        return Err("peer_pairing_invalid");
    }
    let mut plain = Zeroizing::new(vec![0; PLAIN_BYTES]);
    plain[0] = 1;
    plain[1] = if meta.revoked { 2 } else { 1 };
    plain[2..10].copy_from_slice(&meta.revision.to_be_bytes());
    plain[10..26].copy_from_slice(&meta.id);
    plain[26..58].copy_from_slice(&parse_hex::<32>(&meta.peer).ok_or("peer_reference_invalid")?);
    plain[58..90]
        .copy_from_slice(&parse_hex::<32>(&meta.crl).ok_or("peer_revocation_reference_invalid")?);
    plain[90..92].copy_from_slice(&(meta.scope.len() as u16).to_be_bytes());
    plain[92..94].copy_from_slice(&(meta.name.len() as u16).to_be_bytes());
    for (i, n) in sizes.into_iter().enumerate() {
        plain[94 + 4 * i..98 + 4 * i].copy_from_slice(&(n as u32).to_be_bytes());
    }
    if let Some(device) = &meta.device {
        plain[110] = 1;
        plain[111..143].copy_from_slice(&device.key);
        plain[143..151].copy_from_slice(&device.revision.to_be_bytes());
        plain[151..215].copy_from_slice(&device.proof);
    }
    let end = HEADER + meta.scope.len();
    plain[HEADER..end].copy_from_slice(meta.scope.as_bytes());
    plain[end..end + meta.name.len()].copy_from_slice(meta.name.as_bytes());
    Ok(plain)
}
pub(super) fn create(
    material: RecordMaterial<'_>,
) -> Result<(Metadata, Pairing, Zeroizing<Vec<u8>>), &'static str> {
    let mut id = [0; 16];
    SystemRandom::new()
        .fill(&mut id)
        .map_err(|_| "peer_pairing_failed")?;
    if id == [0; 16] {
        return Err("peer_pairing_failed");
    }
    prepare(material, id, 1)
}
pub(super) fn prepare(
    material: RecordMaterial<'_>,
    id: [u8; 16],
    revision: u64,
) -> Result<(Metadata, Pairing, Zeroizing<Vec<u8>>), &'static str> {
    rustls::pki_types::ServerName::try_from(material.server_name)
        .map_err(|_| "peer_name_invalid")?;
    if let Some(device) = &material.device {
        device.matches(material.peer_sha256)?;
    }
    let meta = Metadata {
        id,
        revision,
        revoked: false,
        peer: material.peer_sha256.into(),
        crl: material.crl_sha256.into(),
        scope: material.scope.into(),
        name: material.server_name.into(),
        device: material.device,
    };
    let sizes = [
        material.roots.len(),
        material.crls.len(),
        material.chain.len(),
        material.private_key.len(),
    ];
    for (n, max) in sizes.into_iter().zip([
        MAX_ROOTS_BYTES,
        MAX_REVOCATION_BYTES,
        MAX_CHAIN_BYTES,
        MAX_KEY_BYTES,
    ]) {
        if n == 0 || n > max {
            return Err("peer_material_invalid");
        }
    }
    let mut plain = header(&meta, sizes)?;
    let mut offset = HEADER + meta.scope.len() + meta.name.len();
    for bytes in [
        material.roots,
        material.crls,
        material.chain,
        &material.private_key,
    ] {
        plain[offset..offset + bytes.len()].copy_from_slice(bytes);
        offset += bytes.len();
    }
    let pairing = Pairing::new(
        Reference::new(&meta.peer, &meta.scope)?,
        material.roots,
        material.chain,
        material.private_key,
        Revocations::new(&meta.crl, material.crls)?,
    )?;
    Ok((meta, pairing, plain))
}
pub(super) fn tombstone(meta: &Metadata) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    header(meta, [0; 4])
}
pub(super) fn seal(
    key: &ConfidentialKey,
    profile: &[u8; 32],
    plain: &mut [u8],
) -> Result<String, &'static str> {
    let mut envelope = vec![0; PLAIN_BYTES + 48];
    key.seal_payload(DOMAIN, profile, plain, &mut envelope)
        .map_err(|_| "peer_pairing_protection")?;
    Ok(encode_hex(&envelope))
}
pub(super) fn decode(
    key: &ConfidentialKey,
    profile: &[u8; 32],
    text: &str,
) -> Result<(Metadata, Option<Pairing>), &'static str> {
    if text.len() != RECORD_CHARS {
        return Err("peer_pairing_invalid");
    }
    // Heap decoding avoids a large stack array on constrained client threads.
    let mut envelope = vec![0; PLAIN_BYTES + 48];
    decode_hex(text, &mut envelope).ok_or("peer_pairing_invalid")?;
    let mut plain = Zeroizing::new(vec![0; PLAIN_BYTES + 16]);
    let bytes = key
        .open_payload(DOMAIN, profile, &envelope, &mut plain)
        .map_err(|_| "peer_pairing_integrity")?;
    let revision = u64::from_be_bytes(bytes[2..10].try_into().unwrap());
    let id = bytes[10..26].try_into().unwrap();
    if bytes[0] != 1 || ![1, 2].contains(&bytes[1]) || revision == 0 || id == [0; 16] {
        return Err("peer_pairing_invalid");
    }
    let scope_len = u16::from_be_bytes(bytes[90..92].try_into().unwrap()) as usize;
    let name_len = u16::from_be_bytes(bytes[92..94].try_into().unwrap()) as usize;
    if scope_len > 96 || name_len > 253 {
        return Err("peer_pairing_invalid");
    }
    let scope = std::str::from_utf8(&bytes[HEADER..HEADER + scope_len])
        .map_err(|_| "peer_pairing_invalid")?;
    let name = std::str::from_utf8(&bytes[HEADER + scope_len..HEADER + scope_len + name_len])
        .map_err(|_| "peer_pairing_invalid")?;
    let meta = Metadata {
        id,
        revision,
        revoked: bytes[1] == 2,
        peer: encode_hex(&bytes[26..58]),
        crl: encode_hex(&bytes[58..90]),
        scope: scope.into(),
        name: name.into(),
        device: match bytes[110] {
            0 if bytes[111..215].iter().all(|v| *v == 0) => None,
            1 => Some(DeviceBinding::verify(
                bytes[111..143].try_into().unwrap(),
                u64::from_be_bytes(bytes[143..151].try_into().unwrap()),
                bytes[26..58].try_into().unwrap(),
                bytes[151..215].try_into().unwrap(),
            )?),
            _ => return Err("peer_pairing_invalid"),
        },
    };
    let reference = Reference::new(&meta.peer, &meta.scope)?;
    rustls::pki_types::ServerName::try_from(name).map_err(|_| "peer_name_invalid")?;
    let mut offset = HEADER + scope_len + name_len;
    let mut fields = [&[][..]; 4];
    for (i, max) in [
        MAX_ROOTS_BYTES,
        MAX_REVOCATION_BYTES,
        MAX_CHAIN_BYTES,
        MAX_KEY_BYTES,
    ]
    .into_iter()
    .enumerate()
    {
        let n = u32::from_be_bytes(bytes[94 + 4 * i..98 + 4 * i].try_into().unwrap()) as usize;
        if n > max
            || (meta.revoked && n != 0)
            || (!meta.revoked && n == 0)
            || offset + n > PLAIN_BYTES
        {
            return Err("peer_pairing_invalid");
        }
        fields[i] = &bytes[offset..offset + n];
        offset += n;
    }
    if bytes[offset..].iter().any(|b| *b != 0) {
        return Err("peer_pairing_invalid");
    }
    let pairing = if meta.revoked {
        None
    } else {
        Some(Pairing::new(
            reference,
            fields[0],
            fields[2],
            Zeroizing::new(fields[3].to_vec()),
            Revocations::new(&meta.crl, fields[1])?,
        )?)
    };
    Ok((meta, pairing))
}
