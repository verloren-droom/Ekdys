//! Fixed request fields serialize directly, without an intermediate JSON tree.

use super::*;

#[derive(serde::Serialize)]
#[serde(tag = "kind")]
pub(super) enum Request<'a> {
    #[serde(rename = "data")]
    Data {
        version: u8,
        id: u64,
        revision: &'a Value,
        #[serde(rename = "inputRevision")]
        input_revision: &'a Value,
        action: &'static str,
        value: String,
    },
    #[serde(rename = "event")]
    Publication {
        version: u8,
        operation: &'static str,
        id: u64,
        key: String,
        revision: &'a Value,
        #[serde(rename = "inputRevision")]
        input_revision: &'a Value,
        action: &'static str,
        value: String,
    },
    #[serde(rename = "event")]
    Lookup {
        version: u8,
        operation: &'static str,
        id: u64,
        key: String,
    },
    #[serde(rename = "upload")]
    Begin {
        version: u8,
        operation: &'static str,
        id: u64,
        revision: &'a Value,
        #[serde(rename = "inputRevision")]
        input_revision: &'a Value,
        action: &'static str,
        value: String,
    },
    #[serde(rename = "upload")]
    Append {
        version: u8,
        operation: &'static str,
        id: u64,
        #[serde(rename = "uploadId")]
        upload_id: u64,
        offset: usize,
        value: String,
    },
}

impl Request<'_> {
    pub(super) fn text(&self) -> String {
        serde_json::to_string(self).unwrap()
    }
}

#[test]
fn direct_request_encoding_preserves_exact_fields_bytes_and_snapshot_values() {
    let revision = json!(9_007_199_254_740_991u64);
    let input_revision = json!(7);
    let value = "\"\\\n\0非ASCII";
    let requests = [
        (
            Request::Data {
                version: 1,
                id: 91,
                revision: &revision,
                input_revision: &input_revision,
                action: "record",
                value: value.into(),
            },
            json!({"version":1,"kind":"data","id":91,"revision":revision,"inputRevision":input_revision,"action":"record","value":value}),
        ),
        (
            Request::Publication {
                version: 1,
                operation: "publish",
                id: 92,
                key: event_key(2),
                revision: &revision,
                input_revision: &input_revision,
                action: "record",
                value: value.into(),
            },
            json!({"version":1,"kind":"event","operation":"publish","id":92,"key":"00000000000000000000000000000002","revision":revision,"inputRevision":input_revision,"action":"record","value":value}),
        ),
        (
            Request::Lookup {
                version: 1,
                operation: "lookup",
                id: 93,
                key: event_key(1),
            },
            json!({"version":1,"kind":"event","operation":"lookup","id":93,"key":"00000000000000000000000000000001"}),
        ),
        (
            Request::Begin {
                version: 1,
                operation: "begin",
                id: 94,
                revision: &revision,
                input_revision: &input_revision,
                action: "record",
                value: value.into(),
            },
            json!({"version":1,"kind":"upload","operation":"begin","id":94,"revision":revision,"inputRevision":input_revision,"action":"record","value":value}),
        ),
        (
            Request::Append {
                version: 1,
                operation: "append",
                id: 95,
                upload_id: 94,
                offset: 4096,
                value: data_encoding::BASE64.encode(&[0, 1, 255]),
            },
            json!({"version":1,"kind":"upload","operation":"append","id":95,"uploadId":94,"offset":4096,"value":"AAH/"}),
        ),
    ];
    for (request, expected) in requests {
        let text = request.text();
        assert_eq!(parse_json(&text).unwrap(), expected);
        assert_eq!(text.len(), expected.to_string().len());
    }
}

#[test]
#[ignore = "explicit component measurement; never a latency qualification"]
fn upload_request_encoding_cost() {
    let bytes = vec![0x8d; CHUNK];
    let mut rows = Vec::new();
    for direct in [false, true, true, false] {
        let started = Point::now(true).unwrap();
        let wall = Instant::now();
        let mut encoded_bytes = 0usize;
        for id in 1..=2048 {
            let value = data_encoding::BASE64.encode(std::hint::black_box(&bytes));
            let text = if direct {
                Request::Append {
                    version: 1,
                    operation: "append",
                    id,
                    upload_id: 1,
                    offset: 4096,
                    value,
                }
                .text()
            } else {
                json!({"version":1,"kind":"upload","operation":"append","id":id,
                    "uploadId":1,"offset":4096,"value":value})
                .to_string()
            };
            encoded_bytes += std::hint::black_box(text).len();
        }
        rows.push(
            json!({"direct":direct,"iterations":2048,"encoded_bytes":encoded_bytes,
            "wall_us":micros(wall.elapsed()),"thread":started.elapsed(Point::now(true).unwrap())}),
        );
    }
    println!("client_encoding_cost {}", json!(rows));
}
