//! One authenticated preview of the selected user's own record namespace.
use super::password::{self, UserSelection};
use crate::Conversation;
use ekdys_core::{JsonObject, encoding::parse_hex};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

pub const SCOPE: &str = "dev.ekdys.account-media";
pub const PLUGIN_SCOPE: &str = "dev.ekdys.account-plugin-media";
pub const CHUNK_BYTES: usize = 4096;
const MAX_FAILURE_BYTES: usize = 2048;
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Rgba,
    Pcm,
}
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    record: String,
    revision: u64,
    profile: Profile,
}
impl Request {
    pub fn new(record: &str, revision: u64, profile: Profile) -> Result<Self, &'static str> {
        if record.is_empty()
            || record.len() > 64
            || !record
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.:-".contains(&b))
            || revision == 0
            || revision > i64::MAX as u64
        {
            return Err("peer_media_selection_invalid");
        }
        Ok(Self {
            record: record.into(),
            revision,
            profile,
        })
    }
    pub fn record(&self) -> &str {
        &self.record
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn profile(&self) -> Profile {
        self.profile
    }
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = vec![
            1,
            if self.profile == Profile::Rgba { 0 } else { 1 },
            self.record.len() as u8,
        ];
        out.extend_from_slice(&self.revision.to_be_bytes());
        out.extend_from_slice(self.record.as_bytes());
        out
    }
    pub fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() < 12
            || bytes.len() > 75
            || bytes[0] != 1
            || usize::from(bytes[2]) != bytes.len() - 11
        {
            return Err("peer_media_protocol");
        }
        let profile = match bytes[1] {
            0 => Profile::Rgba,
            1 => Profile::Pcm,
            _ => return Err("peer_media_protocol"),
        };
        Self::new(
            std::str::from_utf8(&bytes[11..]).map_err(|_| "peer_media_protocol")?,
            u64::from_be_bytes(bytes[3..11].try_into().expect("checked request")),
            profile,
        )
        .map_err(|_| "peer_media_protocol")
    }
    pub fn valid_output(&self, size: usize) -> bool {
        match self.profile {
            Profile::Rgba => size == 16_384,
            Profile::Pcm => size > 0 && size <= 24_000 && size.is_multiple_of(2),
        }
    }
    pub fn header(&self, size: usize) -> Result<Vec<u8>, &'static str> {
        if !self.valid_output(size) {
            return Err("peer_media_output_invalid");
        }
        let mut out = vec![1];
        out.extend(self.bytes());
        out.extend((size as u32).to_be_bytes());
        Ok(out)
    }
}

/// Sanitized authenticated diagnostics; no backend text, media or paths.
#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Failure {
    pub code: String,
    pub stage: String,
    pub errno: Option<i32>,
    pub exit_status: Option<i32>,
    pub diagnostic_sha256: Option<String>,
    pub helper_code: Option<String>,
    #[serde(deserialize_with = "prior")]
    pub prior: Option<Box<Failure>>,
}
fn prior<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Box<Failure>>, D::Error> {
    Option::<JsonObject<Failure>>::deserialize(d).map(|v| v.map(|JsonObject(v)| Box::new(v)))
}
impl Failure {
    fn valid(&self, depth: usize) -> bool {
        fn identifier(s: &str, max: usize) -> bool {
            !s.is_empty()
                && s.len() <= max
                && s.as_bytes()[0].is_ascii_lowercase()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        }
        depth < 4
            && identifier(&self.code, 64)
            && identifier(&self.stage, 32)
            && self
                .diagnostic_sha256
                .as_ref()
                .is_none_or(|s| parse_hex::<32>(s).is_some())
            && self.helper_code.as_ref().is_none_or(|s| identifier(s, 64))
            && self.prior.as_ref().is_none_or(|p| p.valid(depth + 1))
    }
    pub fn bytes(&self) -> Result<Vec<u8>, &'static str> {
        if !self.valid(0) {
            return Err("peer_media_error_invalid");
        }
        let mut out = vec![0];
        out.extend(serde_json::to_vec(self).map_err(|_| "peer_media_error_invalid")?);
        if out.len() > MAX_FAILURE_BYTES {
            return Err("peer_media_error_invalid");
        }
        Ok(out)
    }
    fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() > MAX_FAILURE_BYTES || bytes.first() != Some(&0) {
            return Err("peer_media_protocol");
        }
        let JsonObject(value): JsonObject<Self> =
            serde_json::from_slice(&bytes[1..]).map_err(|_| "peer_media_protocol")?;
        if !value.valid(0) {
            return Err("peer_media_protocol");
        }
        Ok(value)
    }
}
/// Owns complete bounded output; callers release it only after transport/current checks.
pub struct Output {
    selection: Request,
    bytes: Zeroizing<Vec<u8>>,
}
impl Output {
    pub fn selection(&self) -> &Request {
        &self.selection
    }
    pub fn into_bytes(self) -> Zeroizing<Vec<u8>> {
        self.bytes
    }
}
pub fn preview(
    conversation: &mut Conversation<'_, '_>,
    selected: &UserSelection,
    password: Zeroizing<String>,
    request: &Request,
) -> Result<Result<Output, Failure>, &'static str> {
    password::authenticate(conversation, selected, password)?;
    conversation.send(&request.bytes())?;
    let header = conversation.receive()?;
    receive_output(conversation, request, &header)
}

/// The application data envelope remains owned and validated by the Engine.
/// This transport boundary only bounds immutable JSON and binds its exact bytes.
pub struct PluginRequest(ekdys_core::JsonText);
impl PluginRequest {
    pub fn new(raw: String) -> Result<Self, &'static str> {
        if raw.len() > CHUNK_BYTES {
            return Err("peer_media_selection_invalid");
        }
        ekdys_core::JsonText::new(raw)
            .map(Self)
            .map_err(|_| "peer_media_selection_invalid")
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    fn hash(&self) -> [u8; 32] {
        ring::digest::digest(&ring::digest::SHA256, self.0.as_bytes())
            .as_ref()
            .try_into()
            .expect("SHA256")
    }
    pub fn header(&self, selection: &Request, size: usize) -> Result<Vec<u8>, &'static str> {
        let encoded = selection.header(size)?;
        let mut header = Vec::with_capacity(encoded.len() + 32);
        header.push(1);
        header.extend(self.hash());
        header.extend(&encoded[1..]);
        Ok(header)
    }
}

pub fn preview_plugin(
    conversation: &mut Conversation<'_, '_>,
    selected: &UserSelection,
    password: Zeroizing<String>,
    request: &PluginRequest,
) -> Result<Result<Output, Failure>, &'static str> {
    password::authenticate(conversation, selected, password)?;
    conversation.send(request.as_str().as_bytes())?;
    let header = conversation.receive()?;
    if header.first() == Some(&0) {
        return Ok(Err(Failure::parse(&header)?));
    }
    let (selection, header) = plugin_header(request, &header)?;
    receive_output(conversation, &selection, &header)
}

fn plugin_header(
    request: &PluginRequest,
    header: &[u8],
) -> Result<(Request, Vec<u8>), &'static str> {
    if !(49..=112).contains(&header.len()) || header[0] != 1 || header[1..33] != request.hash() {
        return Err("peer_media_protocol");
    }
    let selection = Request::parse(&header[33..header.len() - 4])?;
    let mut original = vec![1];
    original.extend(&header[33..]);
    Ok((selection, original))
}

fn receive_output(
    conversation: &mut Conversation<'_, '_>,
    request: &Request,
    header: &[u8],
) -> Result<Result<Output, Failure>, &'static str> {
    if header.first() == Some(&0) {
        return Ok(Err(Failure::parse(header)?));
    }
    let encoded = request.bytes();
    if header.len() != encoded.len() + 5
        || header[0] != 1
        || header[1..1 + encoded.len()] != encoded
    {
        return Err("peer_media_protocol");
    }
    let size = u32::from_be_bytes(
        header[header.len() - 4..]
            .try_into()
            .expect("checked header"),
    ) as usize;
    if !request.valid_output(size) {
        return Err("peer_media_output_invalid");
    }
    let mut bytes = Zeroizing::new(Vec::with_capacity(size));
    while bytes.len() < size {
        let part = conversation.receive()?;
        if part.len() != (size - bytes.len()).min(CHUNK_BYTES) {
            return Err("peer_media_protocol");
        }
        bytes.extend_from_slice(&part);
    }
    if conversation.receive()?.as_slice() != [2] {
        return Err("peer_media_protocol");
    }
    conversation.check_release()?;
    Ok(Ok(Output {
        selection: request.clone(),
        bytes,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plugin_receipt_binds_exact_request_and_reuses_strict_record_selection() {
        let input = PluginRequest::new(r#"{"version":1,"kind":"data","id":1}"#.into()).unwrap();
        let other = PluginRequest::new(r#"{"version":1,"kind":"data","id":2}"#.into()).unwrap();
        let selected = Request::new("image:one", 1, Profile::Rgba).unwrap();
        let bytes = input.header(&selected, 16384).unwrap();
        let (received, header) = plugin_header(&input, &bytes).unwrap();
        assert!(received == selected);
        assert_eq!(header, selected.header(16384).unwrap());
        assert!(plugin_header(&other, &bytes).is_err());
        for index in [0, 1, 33, 34, 35] {
            let mut invalid = bytes.clone();
            invalid[index] ^= 0xff;
            assert!(plugin_header(&input, &invalid).is_err());
        }
        for length in 0..bytes.len() {
            assert!(plugin_header(&input, &bytes[..length]).is_err());
        }
        for invalid in [
            " ".repeat(4097),
            "{\"id\":1,\"id\":2}".into(),
            "{broken".into(),
        ] {
            assert!(PluginRequest::new(invalid).is_err());
        }
    }
    #[test]
    fn selection_and_diagnostics_reject_ambiguous_or_unbounded_inputs() {
        for (id, r) in [("../private", 1), ("record", 0), ("record", u64::MAX)] {
            assert!(Request::new(id, r, Profile::Rgba).is_err());
        }
        let request = Request::new("image:one", i64::MAX as u64, Profile::Rgba).unwrap();
        assert!(Request::parse(&request.bytes()).unwrap() == request);
        let mut bad = request.bytes();
        bad.push(0);
        assert!(Request::parse(&bad).is_err());
        let mut failure = Failure {
            code: "media_backend_failed".into(),
            stage: "decode".into(),
            errno: None,
            exit_status: Some(9),
            diagnostic_sha256: None,
            helper_code: None,
            prior: None,
        };
        assert_eq!(
            Failure::parse(&failure.bytes().unwrap()).unwrap().code,
            "media_backend_failed"
        );
        failure.code = "private media body".into();
        assert_eq!(failure.bytes().err(), Some("peer_media_error_invalid"));
        let raw=b"\0{\"code\":\"x\",\"code\":\"y\",\"stage\":\"decode\",\"errno\":null,\"exit_status\":null,\"diagnostic_sha256\":null,\"helper_code\":null,\"prior\":null}";
        assert!(Failure::parse(raw).is_err());
        assert!(Failure::parse(b"\0[]").is_err());
    }
}
