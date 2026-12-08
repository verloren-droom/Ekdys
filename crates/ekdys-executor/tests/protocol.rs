use ekdys_executor::{
    ExecutorError, MAX_REQUEST_FRAME_BYTES, MAX_SOURCE_BYTES, Response, WorkerReport, read_request,
    write_response,
};
use std::io::{self, Cursor, Read, Write};

fn frame(body: &[u8]) -> Vec<u8> {
    let mut framed = (body.len() as u32).to_be_bytes().to_vec();
    framed.extend_from_slice(body);
    framed
}

#[test]
fn interaction_marker_is_required_and_json_budget_excludes_only_the_marker() {
    use ekdys_executor::{read_interaction, write_interaction};
    let text = format!("\"{}\"", "x".repeat(ekdys_core::MAX_JSON_BYTES - 2));
    let mut encoded = Vec::new();
    write_interaction(&mut encoded, &text).unwrap();
    assert_eq!(encoded[4], 2);
    assert_eq!(&*read_interaction(Cursor::new(&encoded)).unwrap(), &text);
    for body in [
        b"null".as_slice(),
        b"\x01null",
        b"\x02",
        b"\x02\xff",
        b"\x02{\"x\":1,\"x\":2}",
    ] {
        assert_eq!(
            read_interaction(Cursor::new(frame(body))).err(),
            Some(ExecutorError::Protocol)
        );
    }
    assert_eq!(
        write_interaction(Vec::new(), &format!("{text} ")),
        Err(ExecutorError::Protocol)
    );
}

fn request_text(source: &str, input: &str) -> String {
    serde_json::json!({"protocolVersion":1,"mode":"call","source":source,"input":input}).to_string()
}

#[test]
fn invocation_mode_controls_eof_without_selecting_another_protocol_version() {
    use ekdys_executor::InvocationMode;
    let call = request_text("synthetic", "null");
    let interactive = call.replace("\"call\"", "\"interactive\"");
    let mut frames = frame(interactive.as_bytes());
    frames.extend(frame(b"\x02null"));
    let mut reader = Cursor::new(frames);
    let request = read_request(&mut reader).unwrap();
    assert_eq!(request.mode, InvocationMode::Interactive);
    assert_eq!(
        &*ekdys_executor::read_interaction(&mut reader).unwrap(),
        "null"
    );

    for invalid in [
        call.replace("\"protocolVersion\":1", "\"protocolVersion\":2"),
        call.replace("\"mode\":\"call\",", ""),
        call.replace("\"call\"", "\"unknown\""),
        call.replace(
            "\"mode\":\"call\"",
            "\"mode\":\"call\",\"mode\":\"interactive\"",
        ),
    ] {
        assert_eq!(
            read_request(Cursor::new(frame(invalid.as_bytes()))).err(),
            Some(ExecutorError::Protocol)
        );
    }
    assert_eq!(
        read_request(Cursor::new(frame(call.as_bytes())))
            .unwrap()
            .mode,
        InvocationMode::Call
    );
}

#[test]
fn request_requires_one_exact_frame_with_strict_types_and_fields() {
    let original = request_text("synthetic-secret-source", "null");
    let request = read_request(Cursor::new(frame(original.as_bytes()))).unwrap();
    assert_eq!(request.mode, ekdys_executor::InvocationMode::Call);
    assert_eq!(request.entry, ekdys_core::PluginEntry::JavaScript);
    assert_eq!(request.source, "synthetic-secret-source");
    assert_eq!(&*request.input, "null");
    assert!(!format!("{request:?}").contains("synthetic-secret"));

    for body in [
        r#"[1,"synthetic-secret-source","null"]"#,
        r#" [1,"synthetic-secret-source","null"] "#,
        "null",
        "true",
        "1",
        r#""request""#,
        "{}",
        r#"{"protocolVersion":1,"mode":"call","source":"","input":"null","extra":true}"#,
        r#"{"protocolVersion":1,"mode":"call","source":"","input":"null","entry":null}"#,
        r#"{"protocolVersion":1,"mode":"call","source":"","input":"null","entry":"../plugin.js"}"#,
        r#"{"protocolVersion":1,"mode":"call","source":"","input":"null","entry":"quickjs"}"#,
        r#"{"protocolVersion":1,"mode":"call","source":"","input":"null","entry":{"plugin.lua":null}}"#,
        r#"{"protocolVersion":1,"mode":"call","source":"","input":"null","entry":"plugin.js","entry":"plugin.lua"}"#,
        r#"{"protocolVersion":1,"mode":"call","source":"","input":"null","input":"true"}"#,
        r#"{"protocolVersion":1,"mode":"call","source":"","input":"null","\u0069nput":"true"}"#,
        r#"{"protocolVersion":"1","source":"","input":"null"}"#,
        r#"{"protocolVersion":1.0,"source":"","input":"null"}"#,
        r#"{"protocolVersion":3,"source":"","input":"null"}"#,
        r#"{"protocolVersion":1,"mode":"call","source":{},"input":"null"}"#,
        r#"{"protocolVersion":1,"mode":"call","source":"","input":null}"#,
        r#"{"protocolVersion":1,"mode":"call","source":"\ud800","input":"null"}"#,
        r#"{"source":"synthetic-secret-source","protocolVersion":1,"mode":"call"}"#,
        r#"{"input":"{\"synthetic-private-input\":true}","protocolVersion":1,"mode":"call"}"#,
        r#"{"source":"synthetic-secret-source","input":{},"protocolVersion":1,"mode":"call"}"#,
        r#"{"source":"synthetic-secret-source","source":"duplicate","input":"null","protocolVersion":1,"mode":"call"}"#,
        r#"{"input":"{\"synthetic-private-input\":true}","extra":true,"source":"","protocolVersion":1,"mode":"call"}"#,
        r#"{"source":"synthetic-secret-source","input":"\ud800","protocolVersion":1,"mode":"call"}"#,
        r#"{"source":"synthetic-secret-source","input":"null","protocolVersion":1,"extra":true}"#,
        r#"{"source":"synthetic-secret-source","input":"truncated"#,
    ] {
        assert!(
            matches!(
                read_request(Cursor::new(frame(body.as_bytes()))),
                Err(ExecutorError::Protocol)
            ),
            "{body}"
        );
        let recovered = read_request(Cursor::new(frame(original.as_bytes()))).unwrap();
        assert_eq!(recovered.source, "synthetic-secret-source");
        assert_eq!(&*recovered.input, "null");
    }
    let reordered = br#"{"input":"{\"synthetic-private-input\":true}","source":"synthetic-secret-source","protocolVersion":1,"mode":"call"}"#;
    let request = read_request(Cursor::new(frame(reordered))).unwrap();
    assert_eq!(request.source, "synthetic-secret-source");
    assert_eq!(&*request.input, r#"{"synthetic-private-input":true}"#);
    let text = request_text("globalThis.handle = x => x;", "[1,null]");
    assert_eq!(
        &*read_request(Cursor::new(frame(text.as_bytes())))
            .unwrap()
            .input,
        "[1,null]"
    );
    let valid = frame(original.as_bytes());
    for cut in [0, 1, 3, 4, valid.len() - 1] {
        assert!(matches!(
            read_request(Cursor::new(&valid[..cut])),
            Err(ExecutorError::Protocol)
        ));
    }
    for suffix in [&b"x"[..], valid.as_slice()] {
        let mut extra = valid.clone();
        extra.extend_from_slice(suffix);
        assert!(matches!(
            read_request(Cursor::new(extra)),
            Err(ExecutorError::Protocol)
        ));
    }
    assert!(matches!(
        read_request(Cursor::new(frame(b"\xff"))),
        Err(ExecutorError::Protocol)
    ));
}

#[test]
fn invalid_frame_length_is_rejected_without_reading_a_body() {
    struct HeaderOnly(Cursor<[u8; 4]>);
    impl Read for HeaderOnly {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            assert!(
                self.0.position() < 4,
                "invalid length attempted to read a body"
            );
            self.0.read(bytes)
        }
    }
    for length in [0, (MAX_REQUEST_FRAME_BYTES + 1) as u32, u32::MAX] {
        assert!(matches!(
            read_request(HeaderOnly(Cursor::new(length.to_be_bytes()))),
            Err(ExecutorError::Protocol)
        ));
    }
    let text = request_text("", "null");
    let body = format!("{}{text}", " ".repeat(MAX_REQUEST_FRAME_BYTES - text.len()));
    assert!(read_request(Cursor::new(frame(body.as_bytes()))).is_ok());
}

#[test]
fn request_data_budgets_apply_after_json_escape_decoding() {
    let source = "\0".repeat(MAX_SOURCE_BYTES);
    let input = format!("\"{}\"", "x".repeat(65_534));
    let text = request_text(&source, &input);
    assert!(text.len() > MAX_SOURCE_BYTES * 2);
    assert!(read_request(Cursor::new(frame(text.as_bytes()))).is_ok());
    let text = request_text(&(source + "x"), "null");
    assert!(matches!(
        read_request(Cursor::new(frame(text.as_bytes()))),
        Err(ExecutorError::SourceTooLarge)
    ));
    for input in ["{", "9007199254740992", "{\"x\":1,\"x\":2}"] {
        let text = request_text("", input);
        assert!(matches!(
            read_request(Cursor::new(frame(text.as_bytes()))),
            Err(ExecutorError::InvalidInput)
        ));
    }
}

#[test]
fn response_constructors_reject_untrusted_error_data_and_invalid_values_before_writing() {
    let response = Response::success("{\"synthetic-private-result\":true}".into()).unwrap();
    assert!(!format!("{response:?}").contains("synthetic-private-result"));
    let mut output = Vec::new();
    write_response(&mut output, &response).unwrap();
    let length = u32::from_be_bytes(output[..4].try_into().unwrap()) as usize;
    assert_eq!(length, output.len() - 4);
    let body: serde_json::Value = serde_json::from_slice(&output[4..]).unwrap();
    assert_eq!(body["protocolVersion"], 1);
    assert_eq!(body["kind"], "ok");
    assert_eq!(body.as_object().unwrap().len(), 4);
    assert!(body["worker"].is_null());
    assert_eq!(body["data"], "{\"synthetic-private-result\":true}");

    let text = "{\"synthetic-private-result\":true}".to_owned();
    let allocation = text.as_ptr();
    let validated = ekdys_core::JsonText::new(text).unwrap();
    assert_eq!(validated.as_ptr(), allocation);
    let returned = validated.into_string();
    assert_eq!(returned.as_ptr(), allocation);
    let response = Response::from_json(ekdys_core::JsonText::new(returned).unwrap());
    let mut reused = Vec::new();
    write_response(&mut reused, &response).unwrap();
    assert_eq!(reused, output);

    for code in [
        "script_execution",
        "deadline_exceeded",
        "runtime_initialization",
    ] {
        let response = Response::failure(code).unwrap();
        write_response(Vec::new(), &response).unwrap();
    }
    assert!(matches!(
        Response::failure("untrusted-secret-exception"),
        Err(ExecutorError::Protocol)
    ));
    for invalid in ["undefined", "{\"x\":null,\"x\":true}", "\"\\ud800\""] {
        assert!(matches!(
            Response::success(invalid.into()),
            Err(ExecutorError::Protocol)
        ));
    }
    let maximum = format!("\"{}\"", "x".repeat(ekdys_core::MAX_JSON_BYTES - 2));
    let response = Response::success(maximum.clone()).unwrap();
    let mut output = Vec::new();
    write_response(&mut output, &response).unwrap();
    let body: serde_json::Value = serde_json::from_slice(&output[4..]).unwrap();
    assert_eq!(body["data"], maximum);
    let oversized = format!("\"{}\"", "x".repeat(ekdys_core::MAX_JSON_BYTES - 1));
    assert!(matches!(
        Response::success(oversized),
        Err(ExecutorError::Protocol)
    ));
}

#[test]
fn response_write_and_flush_failures_are_explicit() {
    struct FailingWriter(bool);
    impl Write for FailingWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.0 {
                Ok(bytes.len())
            } else {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }
    let response = Response::success("null".into()).unwrap();
    for write_succeeds in [false, true] {
        assert_eq!(
            write_response(FailingWriter(write_succeeds), &response),
            Err(ExecutorError::Transport)
        );
    }
}

#[test]
fn worker_report_is_validated_at_construction_before_any_response_bytes_are_written() {
    let report = WorkerReport {
        request_read_us: 1,
        limits_applied_us: 0,
        evaluation_finished_us: u64::MAX,
    };
    let response = Response::success("null".into())
        .unwrap()
        .with_worker_report(report)
        .unwrap();
    let mut bytes = Vec::new();
    write_response(&mut bytes, &response).unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes[4..]).unwrap();
    assert_eq!(body["worker"], serde_json::to_value(report).unwrap());
    let invalid = WorkerReport {
        request_read_us: 1,
        limits_applied_us: 2,
        evaluation_finished_us: 3,
    };
    assert!(matches!(
        Response::success("null".into())
            .unwrap()
            .with_worker_report(invalid),
        Err(ExecutorError::Protocol)
    ));
    let mut recovered = Vec::new();
    write_response(&mut recovered, &response).unwrap();
    assert_eq!(recovered, bytes);
}
