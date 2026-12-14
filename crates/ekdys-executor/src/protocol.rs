use crate::{ExecutorError, WorkerReport};
use ekdys_core::{
    JsonObject as Object, JsonText, PluginEntry, PluginProgram, PluginResource,
    plugin_resource_bytes, validate_json,
};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    io::{self, Read, Write},
};
use zeroize::{Zeroize, Zeroizing};

pub const MAX_FRAME_BYTES: usize = 1024 * 1024;
/// Only the initial invocation carries source, which can expand sixfold in JSON.
pub const MAX_REQUEST_FRAME_BYTES: usize = 8 * 1024 * 1024;
pub use ekdys_core::MAX_PLUGIN_SOURCE_BYTES as MAX_SOURCE_BYTES;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InvocationMode {
    Call,
    Interactive,
}

pub struct Request {
    pub entry: PluginEntry,
    pub mode: InvocationMode,
    pub source: String,
    pub input: JsonText,
    pub resources: Vec<PluginResource>,
    pub resource_bytes: Vec<u8>,
}

#[cfg(any(unix, windows))]
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BorrowedRequest<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    entry: Option<PluginEntry>,
    protocol_version: u8,
    mode: InvocationMode,
    source: &'a str,
    input: &'a str,
    #[serde(skip_serializing_if = "<[PluginResource]>::is_empty")]
    resources: &'a [PluginResource],
}

/// Sizing only: sample large fields before paying for a full escape count.
/// Every byte still goes through serde and the bounded, clearing frame writer.
#[cfg(any(unix, windows))]
fn string_capacity_hint(value: &str) -> usize {
    const fn extra(byte: u8) -> usize {
        match byte {
            b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 8 | 12 => 1,
            0..=31 => 5,
            _ => 0,
        }
    }
    let bytes = value.as_bytes();
    if bytes.len() < 64 * 1024
        || !bytes
            .chunks(4096)
            .any(|page| page.iter().take(16).any(|&b| extra(b) != 0))
    {
        return bytes.len();
    }
    bytes.len() + bytes.iter().map(|&byte| extra(byte)).sum::<usize>()
}

#[cfg(any(unix, windows))]
pub(crate) fn encode_request(
    program: PluginProgram<'_>,
    input: &str,
    mode: InvocationMode,
) -> Result<Zeroizing<Vec<u8>>, ExecutorError> {
    let PluginProgram {
        entry,
        source,
        resources,
        resource_bytes,
    } = program;
    if plugin_resource_bytes(resources) != Some(resource_bytes.len()) {
        return Err(ExecutorError::Protocol);
    }
    let capacity = string_capacity_hint(source) + string_capacity_hint(input) + 96;
    encode_with_capacity(
        &BorrowedRequest {
            entry: (entry != PluginEntry::JavaScript).then_some(entry),
            protocol_version: 1,
            mode,
            source,
            input,
            resources,
        },
        capacity,
        MAX_REQUEST_FRAME_BYTES,
    )
}

// Fields must own their cleanup before the enclosing object is complete. A
// later missing, duplicate or malformed field must not drop earlier plaintext
// through String's ordinary destructor. Serde's internal scratch is separate.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireRequest {
    #[serde(default)]
    entry: PluginEntry,
    protocol_version: u8,
    mode: InvocationMode,
    #[serde(deserialize_with = "protected_string")]
    source: Zeroizing<String>,
    #[serde(deserialize_with = "protected_string")]
    input: Zeroizing<String>,
    #[serde(default, deserialize_with = "ekdys_core::deserialize_objects")]
    resources: Vec<PluginResource>,
}

impl TryFrom<Object<WireRequest>> for Request {
    type Error = ExecutorError;

    fn try_from(Object(mut wire): Object<WireRequest>) -> Result<Self, ExecutorError> {
        if wire.protocol_version != 1 {
            return Err(ExecutorError::Protocol);
        }
        if wire.source.len() > MAX_SOURCE_BYTES {
            return Err(ExecutorError::SourceTooLarge);
        }
        let input = JsonText::new(std::mem::take(&mut *wire.input))
            .map_err(|_| ExecutorError::InvalidInput)?;
        Ok(Self {
            entry: wire.entry,
            mode: wire.mode,
            source: std::mem::take(&mut *wire.source),
            input,
            resources: wire.resources,
            resource_bytes: Vec::new(),
        })
    }
}

fn protected_string<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Zeroizing<String>, D::Error> {
    String::deserialize(deserializer).map(Zeroizing::new)
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("mode", &self.mode)
            .field("source_bytes", &self.source.len())
            .field("input_bytes", &self.input.len())
            .finish()
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        self.source.zeroize();
    }
}

/// An outbound response, created only through its validating constructors.
/// Private fields and the absence of Deserialize preserve that invariant until
/// writing; untrusted process responses use the separate WireResponse below.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Response {
    protocol_version: u8,
    kind: &'static str,
    data: String,
    worker: Option<WorkerReport>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireResponse {
    protocol_version: u8,
    #[serde(deserialize_with = "protected_string")]
    kind: Zeroizing<String>,
    #[serde(deserialize_with = "protected_string")]
    data: Zeroizing<String>,
    #[serde(deserialize_with = "required_worker_report")]
    worker: Option<WorkerReport>,
}

fn required_worker_report<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<WorkerReport>, D::Error> {
    Option::<Object<WorkerReport>>::deserialize(deserializer).map(|report| report.map(|v| v.0))
}

impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Response")
            .field("protocol_version", &self.protocol_version)
            .field("kind", &self.kind)
            .field("data_bytes", &self.data.len())
            .finish()
    }
}

impl Response {
    /// Reserve the usual response body once; the existing bounded writer keeps
    /// the exact frame budget authoritative if escaping or metadata is larger.
    pub(crate) fn frame_capacity_hint(&self) -> usize {
        self.data.len().saturating_add(256)
    }

    pub fn success(output: String) -> Result<Self, ExecutorError> {
        JsonText::new(output)
            .map(Self::from_json)
            .map_err(|_| ExecutorError::Protocol)
    }

    /// Move an in-process validated result; received process bytes are always
    /// checked independently by WireResponse before the parent accepts them.
    pub fn from_json(output: JsonText) -> Self {
        Self {
            protocol_version: 1,
            kind: "ok",
            data: output.into_string(),
            worker: None,
        }
    }

    pub fn failure(code: &str) -> Result<Self, ExecutorError> {
        let code = runtime_code(code).ok_or(ExecutorError::Protocol)?;
        Ok(Self {
            protocol_version: 1,
            kind: "error",
            data: code.into(),
            worker: None,
        })
    }

    pub fn with_worker_report(mut self, worker: WorkerReport) -> Result<Self, ExecutorError> {
        worker.validate()?;
        self.worker = Some(worker);
        Ok(self)
    }
}

impl Drop for Response {
    fn drop(&mut self) {
        self.data.zeroize();
    }
}

impl WireResponse {
    fn into_result(mut self, worker: &mut Option<WorkerReport>) -> Result<String, ExecutorError> {
        if self.protocol_version != 1 {
            return Err(ExecutorError::Protocol);
        }
        if let Some(report) = self.worker {
            report.validate()?;
        }
        let result = match self.kind.as_str() {
            "ok" => {
                validate_json(&self.data).map_err(|_| ExecutorError::Protocol)?;
                Ok(std::mem::take(&mut *self.data))
            }
            "error" => Err(ExecutorError::Runtime(
                runtime_code(&self.data).ok_or(ExecutorError::Protocol)?,
            )),
            _ => return Err(ExecutorError::Protocol),
        };
        *worker = self.worker;
        result
    }
}

fn runtime_code(code: &str) -> Option<&'static str> {
    match code {
        "invalid_limits" => Some("invalid_limits"),
        "source_too_large" => Some("source_too_large"),
        "input_too_large" => Some("input_too_large"),
        "invalid_input" => Some("invalid_input"),
        "runtime_backend_unavailable" => Some("runtime_backend_unavailable"),
        "runtime_initialization" => Some("runtime_initialization"),
        "script_execution" => Some("script_execution"),
        "missing_handler" => Some("missing_handler"),
        "async_unsupported" => Some("async_unsupported"),
        "output_too_large" => Some("output_too_large"),
        "invalid_output" => Some("invalid_output"),
        "deadline_exceeded" => Some("deadline_exceeded"),
        _ => None,
    }
}

/// Read one bounded request; a single call also requires immediate EOF.
pub fn read_request(mut reader: impl Read) -> Result<Request, ExecutorError> {
    let mut header = [0_u8; 4];
    reader
        .read_exact(&mut header)
        .map_err(|_| ExecutorError::Protocol)?;
    let length = frame_length(header, MAX_REQUEST_FRAME_BYTES)?;
    let mut body = Zeroizing::new(vec![0; length]);
    reader
        .read_exact(&mut body)
        .map_err(|_| ExecutorError::Protocol)?;
    let request = serde_json::from_slice::<Object<WireRequest>>(&body)
        .map_err(|_| ExecutorError::Protocol)?;
    let mut request = Request::try_from(request)?;
    drop(body);
    let resource_count =
        plugin_resource_bytes(&request.resources).ok_or(ExecutorError::Protocol)?;
    request.resource_bytes = vec![0; resource_count];
    reader
        .read_exact(&mut request.resource_bytes)
        .map_err(|_| ExecutorError::Protocol)?;
    if request.mode == InvocationMode::Call {
        require_eof(&mut reader)?;
    }
    Ok(request)
}

/// Write and flush one bounded response; its transport owner ends the channel.
pub fn write_response(mut writer: impl Write, response: &Response) -> Result<(), ExecutorError> {
    // Response constructors already validated every field. Encoding still
    // checks the complete frame budget before writing any bytes.
    let frame = encode_with_capacity(response, response.frame_capacity_hint(), MAX_FRAME_BYTES)?;
    writer
        .write_all(&frame)
        .map_err(|_| ExecutorError::Transport)?;
    writer.flush().map_err(|_| ExecutorError::Transport)
}

#[cfg(test)]
pub(crate) fn encode(value: &impl Serialize) -> Result<Zeroizing<Vec<u8>>, ExecutorError> {
    encode_with_capacity(value, 128, MAX_FRAME_BYTES)
}

fn encode_with_capacity(
    value: &impl Serialize,
    capacity: usize,
    limit: usize,
) -> Result<Zeroizing<Vec<u8>>, ExecutorError> {
    let mut writer = FrameWriter {
        frame: Zeroizing::new(Vec::with_capacity(capacity.min(limit + 4))),
        limit: limit + 4,
    };
    writer
        .write_all(&[0; 4])
        .map_err(|_| ExecutorError::Protocol)?;
    serde_json::to_writer(&mut writer, value).map_err(|_| ExecutorError::Protocol)?;
    let mut frame = writer.frame;
    let length = frame.len() - 4;
    if length == 0 || length > limit {
        return Err(ExecutorError::Protocol);
    }
    frame[..4].copy_from_slice(&(length as u32).to_be_bytes());
    Ok(frame)
}

struct FrameWriter {
    frame: Zeroizing<Vec<u8>>,
    limit: usize,
}

impl Write for FrameWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.write_all(bytes)?;
        Ok(bytes.len())
    }

    // serde emits a complete fragment (sometimes just one escape) per call.
    // The frame accepts it atomically; no partial-write retry is needed here.
    #[inline]
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() > self.limit - self.frame.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let required = self.frame.len() + bytes.len();
        if required > self.frame.capacity() {
            let capacity = required
                .max(self.frame.capacity().saturating_mul(2))
                .min(self.limit);
            let mut next = Zeroizing::new(Vec::with_capacity(capacity));
            next.extend_from_slice(&self.frame);
            self.frame = next;
        }
        self.frame.extend_from_slice(bytes);
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn frame_length(header: [u8; 4], limit: usize) -> Result<usize, ExecutorError> {
    let length = u32::from_be_bytes(header) as usize;
    if length == 0 || length > limit {
        return Err(ExecutorError::Protocol);
    }
    Ok(length)
}

pub(crate) fn decode_response(
    frame: &[u8],
    worker: &mut Option<WorkerReport>,
) -> Result<String, ExecutorError> {
    let header: [u8; 4] = frame
        .get(..4)
        .ok_or(ExecutorError::Protocol)?
        .try_into()
        .map_err(|_| ExecutorError::Protocol)?;
    let length = frame_length(header, MAX_FRAME_BYTES)?;
    if frame.len() != length + 4 {
        return Err(ExecutorError::Protocol);
    }
    let Object(response): Object<WireResponse> =
        serde_json::from_slice(&frame[4..]).map_err(|_| ExecutorError::Protocol)?;
    response.into_result(worker)
}

/// Explicit interactive frames carry only bounded JSON, not Host authority.
pub(crate) const INTERACTION: u8 = 2;
pub(crate) fn interaction_header(text: &str) -> Result<[u8; 5], ExecutorError> {
    validate_json(text).map_err(|_| ExecutorError::Protocol)?;
    let length = u32::try_from(text.len() + 1).map_err(|_| ExecutorError::Protocol)?;
    let mut header = [INTERACTION; 5];
    header[..4].copy_from_slice(&length.to_be_bytes());
    Ok(header)
}
pub fn write_interaction(mut writer: impl Write, text: &str) -> Result<(), ExecutorError> {
    let header = interaction_header(text)?;
    writer
        .write_all(&header)
        .and_then(|()| writer.write_all(text.as_bytes()))
        .and_then(|()| writer.flush())
        .map_err(|_| ExecutorError::Transport)
}
pub fn read_interaction(mut reader: impl Read) -> Result<JsonText, ExecutorError> {
    let mut header = [0; 4];
    reader
        .read_exact(&mut header)
        .map_err(|_| ExecutorError::Protocol)?;
    let length = frame_length(header, ekdys_core::MAX_JSON_BYTES + 1)?;
    let mut marker = [0];
    reader
        .read_exact(&mut marker)
        .map_err(|_| ExecutorError::Protocol)?;
    if marker != [INTERACTION] {
        return Err(ExecutorError::Protocol);
    }
    let mut bytes = Zeroizing::new(vec![0; length - 1]);
    reader
        .read_exact(&mut bytes)
        .map_err(|_| ExecutorError::Protocol)?;
    let text = String::from_utf8(std::mem::take(&mut *bytes)).map_err(|error| {
        error.into_bytes().zeroize();
        ExecutorError::Protocol
    })?;
    JsonText::new(text).map_err(|_| ExecutorError::Protocol)
}
#[cfg(any(unix, windows))]
pub(crate) fn interaction_text(bytes: &[u8]) -> Result<&str, ExecutorError> {
    if bytes.first() != Some(&INTERACTION) || bytes.len() > ekdys_core::MAX_JSON_BYTES + 1 {
        return Err(ExecutorError::Protocol);
    }
    let text = std::str::from_utf8(&bytes[1..]).map_err(|_| ExecutorError::Protocol)?;
    validate_json(text).map_err(|_| ExecutorError::Protocol)?;
    Ok(text)
}
pub fn require_eof(mut reader: impl Read) -> Result<(), ExecutorError> {
    let mut extra = Zeroizing::new([0; 1]);
    loop {
        match reader.read(&mut *extra) {
            Ok(0) => return Ok(()),
            Ok(_) => return Err(ExecutorError::Protocol),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(ExecutorError::Transport),
        }
    }
}
#[cfg(all(test, unix))]
mod benchmarks;

#[cfg(test)]
mod tests {
    use super::*;
    use serde::ser::SerializeSeq;

    #[test]
    #[cfg(unix)]
    fn frame_reservations_preserve_wire_bytes_and_reduce_clearing_relocations() {
        struct Measured {
            writer: FrameWriter,
            growths: usize,
            copied: usize,
        }
        impl Write for Measured {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                let capacity = self.writer.frame.capacity();
                let previous = self.writer.frame.len();
                let count = self.writer.write(bytes)?;
                if capacity != self.writer.frame.capacity() {
                    self.growths += 1;
                    self.copied += previous;
                }
                Ok(count)
            }
            fn flush(&mut self) -> io::Result<()> {
                self.writer.flush()
            }
        }
        fn measure(value: &impl Serialize, capacity: usize) -> (usize, usize) {
            let mut measured = Measured {
                writer: FrameWriter {
                    frame: Zeroizing::new(Vec::with_capacity(capacity)),
                    limit: MAX_REQUEST_FRAME_BYTES + 4,
                },
                growths: 0,
                copied: 0,
            };
            measured.write_all(&[0; 4]).unwrap();
            serde_json::to_writer(&mut measured, value).unwrap();
            (measured.growths, measured.copied)
        }
        let controls: String = (0_u8..=127).map(char::from).collect();
        let large = format!("{controls}界").repeat(600);
        assert_eq!(
            string_capacity_hint(&large) + 2,
            serde_json::to_vec(&large).unwrap().len()
        );
        for (source, input) in [
            (
                format!(
                    "globalThis.handle = input => input; /*{}*/",
                    "x".repeat(3400)
                ),
                r#"{"request":{"source":"subject:1","value":"synthetic"}}"#.into(),
            ),
            (
                "\\\"\n".repeat(1000),
                serde_json::to_string(&"界\\\"\n".repeat(300)).unwrap(),
            ),
        ] {
            let request = BorrowedRequest {
                entry: None,
                protocol_version: 1,
                mode: InvocationMode::Call,
                source: &source,
                input: &input,
                resources: &[],
            };
            let encoded = encode_request((&source).into(), &input, InvocationMode::Call).unwrap();
            assert_eq!(*encoded, *encode(&request).unwrap());
            let old = measure(&request, 128);
            let new = measure(&request, source.len() + input.len() + 96);
            assert!(new.0 < old.0 && new.1 < old.1);
            eprintln!(
                "request_frame_cost bytes={} old={old:?} new={new:?}",
                encoded.len()
            );
        }
        let source = "\0".repeat(MAX_SOURCE_BYTES);
        let request = BorrowedRequest {
            entry: None,
            protocol_version: 1,
            mode: InvocationMode::Call,
            source: &source,
            input: "null",
            resources: &[],
        };
        let old = measure(&request, source.len() + 4 + 96);
        let new = measure(&request, string_capacity_hint(&source) + 4 + 96);
        assert_eq!(new, (0, 0), "a single allocation suffices for this frame");
        assert!(old.0 > 0 && old.1 > source.len());
        eprintln!("large_escaped_frame old_growths_and_copied_bytes={old:?} new={new:?}");
        let response = Response::success(serde_json::to_string(&"x".repeat(2048)).unwrap())
            .unwrap()
            .with_worker_report(WorkerReport {
                limits_applied_us: u64::MAX,
                request_read_us: u64::MAX,
                evaluation_finished_us: u64::MAX,
            })
            .unwrap();
        let old = measure(&response, 128);
        let new = measure(&response, response.frame_capacity_hint());
        assert_eq!(new, (0, 0));
        assert!(old.0 > 0 && old.1 > 0);
        let mut actual = Vec::new();
        write_response(&mut actual, &response).unwrap();
        assert_eq!(actual, *encode(&response).unwrap());
        assert_eq!(decode_response(&actual, &mut None).unwrap(), response.data);
        eprintln!(
            "response_frame_cost bytes={} old={old:?} new={new:?}",
            actual.len()
        );
    }

    #[test]
    fn inbound_responses_validate_untrusted_fields_before_accepting_results_or_reports() {
        let report = WorkerReport {
            request_read_us: 5,
            limits_applied_us: 3,
            evaluation_finished_us: 11,
        };
        let valid = encode(
            &Response::success("null".into())
                .unwrap()
                .with_worker_report(report)
                .unwrap(),
        )
        .unwrap();
        for body in [
            r#"{"protocolVersion":1,"kind":"ok","data":"null","worker":[5,3,11]}"#,
            r#"[1,"ok","null",null]"#,
            r#" [1,"ok","null",{"request_read_us":5,"limits_applied_us":3,"evaluation_finished_us":11}] "#,
            "null",
            "true",
            "1",
            r#""response""#,
            r#"{"protocolVersion":2,"kind":"ok","data":"null","worker":null}"#,
            r#"{"protocolVersion":1,"kind":"other","data":"null","worker":null}"#,
            r#"{"protocolVersion":1,"kind":"error","data":"untrusted-secret","worker":null}"#,
            r#"{"protocolVersion":1,"kind":"ok","data":"undefined","worker":null}"#,
            r#"{"protocolVersion":1,"kind":"ok","data":"{\"x\":null,\"x\":true}","worker":null}"#,
            r#"{"protocolVersion":1,"kind":"ok","data":"null","worker":{"request_read_us":1,"limits_applied_us":2,"evaluation_finished_us":3}}"#,
            r#"{"protocolVersion":1,"kind":"ok","data":"null","worker":{"request_read_us":5,"limits_applied_us":3,"evaluation_finished_us":11,"extra":0}}"#,
            r#"{"protocolVersion":1,"kind":"ok","data":"null","worker":{"request_read_us":5,"request_read_us":5,"limits_applied_us":3,"evaluation_finished_us":11}}"#,
            r#"{"protocolVersion":1,"kind":"ok","data":"null","worker":{"request_read_us":5,"evaluation_finished_us":11}}"#,
            r#"{"protocolVersion":1,"kind":"ok","data":"null"}"#,
            r#"{"data":"{\"synthetic-private-result\":true}","kind":"ok","worker":null}"#,
            r#"{"data":"{\"synthetic-private-result\":true}","kind":"ok","protocolVersion":"1","worker":null}"#,
            r#"{"data":"{\"synthetic-private-result\":true}","data":"null","kind":"ok","protocolVersion":1,"worker":null}"#,
            r#"{"data":"{\"synthetic-private-result\":true}","kind":{},"protocolVersion":1,"worker":null}"#,
            r#"{"data":"{\"synthetic-private-result\":true}","kind":"ok","protocolVersion":1,"worker":null,"extra":true}"#,
            r#"{"kind":"synthetic-private-kind","data":"\ud800","protocolVersion":1,"worker":null}"#,
            r#"{"data":"{\"synthetic-private-result\":true}","kind":"truncated"#,
        ] {
            let mut invalid = (body.len() as u32).to_be_bytes().to_vec();
            invalid.extend_from_slice(body.as_bytes());
            let mut observed = None;
            assert_eq!(
                decode_response(&invalid, &mut observed),
                Err(ExecutorError::Protocol),
                "{body}"
            );
            assert_eq!(observed, None);
            assert_eq!(decode_response(&valid, &mut observed).unwrap(), "null");
            assert_eq!(observed, Some(report));
        }
        let body = br#"{"data":"{\"synthetic-private-result\":true}","worker":null,"kind":"ok","protocolVersion":1}"#;
        let mut reordered = (body.len() as u32).to_be_bytes().to_vec();
        reordered.extend_from_slice(body);
        let mut observed = None;
        assert_eq!(
            decode_response(&reordered, &mut observed).unwrap(),
            r#"{"synthetic-private-result":true}"#
        );
        assert_eq!(observed, None);
        let valid_array_data = encode(&Response::success("[1,null]".into()).unwrap()).unwrap();
        assert_eq!(
            decode_response(&valid_array_data, &mut observed).unwrap(),
            "[1,null]"
        );
    }

    #[test]
    fn encoding_preserves_exact_frames_and_discards_failed_or_oversized_frames() {
        let value = "x".repeat(MAX_FRAME_BYTES - 2);
        let encoded = encode(&value).unwrap();
        assert_eq!(&encoded[..4], &(MAX_FRAME_BYTES as u32).to_be_bytes());
        assert_eq!(&encoded[4..], format!("\"{value}\"").as_bytes());
        assert!(matches!(
            encode(&(value + "x")),
            Err(ExecutorError::Protocol)
        ));

        struct Interrupted;
        impl Serialize for Interrupted {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let mut sequence = serializer.serialize_seq(Some(2))?;
                sequence.serialize_element("synthetic partial body")?;
                Err(serde::ser::Error::custom("synthetic encoding failure"))
            }
        }
        assert!(matches!(encode(&Interrupted), Err(ExecutorError::Protocol)));

        struct OverBudget(std::cell::Cell<usize>);
        impl Serialize for OverBudget {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let mut sequence = serializer.serialize_seq(Some(1024))?;
                for _ in 0..1024 {
                    self.0.set(self.0.get() + 1);
                    sequence.serialize_element(&"x".repeat(8192))?;
                }
                sequence.end()
            }
        }
        let oversized = OverBudget(std::cell::Cell::new(0));
        assert!(matches!(encode(&oversized), Err(ExecutorError::Protocol)));
        assert!(
            oversized.0.get() < 1024,
            "encoder consumed data after its frame budget"
        );
        let recovered = encode(&"fresh").unwrap();
        assert_eq!(&recovered[4..], br#""fresh""#);
    }
}
