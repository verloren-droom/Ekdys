//! GUI control frame rules independent of the operating system pipe adapter.

use serde::de::DeserializeOwned;
use serde_json::Value;
use std::time::{Duration, Instant};

pub(crate) const MAX_REQUEST: usize = 4096;
pub(crate) const MAX_RESPONSE: usize = 16_384;
pub(crate) const MAX_CATALOG_RESPONSE: usize = 32_768;

pub(crate) fn frame_length(prefix: [u8; 4], limit: usize) -> Result<usize, &'static str> {
    let length = u32::from_be_bytes(prefix) as usize;
    (1..=limit)
        .contains(&length)
        .then_some(length)
        .ok_or("gui_frame_too_large")
}

pub(crate) fn receive(
    timeout: Duration,
    large_result: bool,
    read_prefix: impl FnOnce(&mut [u8; 4]) -> Result<usize, &'static str>,
    mut read: impl FnMut(&mut [u8], Instant) -> Result<bool, &'static str>,
) -> Result<Option<(String, Instant)>, &'static str> {
    let mut prefix = [0; 4];
    let received = read_prefix(&mut prefix)?;
    if received == 0 {
        return Ok(None);
    }
    let started = Instant::now();
    let deadline = started + timeout;
    if received < prefix.len() && !read(&mut prefix[received..], deadline)? {
        return Err("gui_frame_truncated");
    }
    let limit = if large_result {
        MAX_RESPONSE
    } else {
        MAX_REQUEST
    };
    let length = frame_length(prefix, limit)?;
    let mut body = vec![0; length];
    if !read(&mut body, deadline)? {
        return Err("gui_frame_truncated");
    }
    let text = String::from_utf8(body).map_err(|_| "gui_frame_invalid")?;
    Ok(Some((text, started)))
}

pub(crate) fn decode_request<T: DeserializeOwned>(
    text: &str,
    session: &str,
    sequence: u64,
) -> Result<(T, bool), &'static str> {
    let Value::Object(mut fields) =
        ekdys_core::parse_json(text).map_err(|_| "gui_request_invalid")?
    else {
        return Err("gui_request_invalid");
    };
    if !fields
        .remove("session")
        .is_some_and(|value| value.as_str() == Some(session))
        || fields.remove("sequence").and_then(|value| value.as_u64()) != Some(sequence)
    {
        return Err("gui_request_stale");
    }
    let progress = match fields.remove("progress") {
        None => false,
        Some(Value::Bool(true)) => true,
        _ => return Err("gui_request_invalid"),
    };
    let operation =
        serde_json::from_value(Value::Object(fields)).map_err(|_| "gui_request_invalid")?;
    Ok((operation, progress))
}

pub(crate) fn encode(value: &Value) -> Result<Vec<u8>, &'static str> {
    let mut frame = Vec::with_capacity(128);
    frame.extend_from_slice(&[0; 4]);
    serde_json::to_writer(&mut frame, value).map_err(|_| "gui_output_invalid")?;
    let length = frame.len() - 4;
    let limit = if value["status"] == "plugin_list" {
        MAX_CATALOG_RESPONSE
    } else {
        MAX_RESPONSE
    };
    if length > limit {
        return Err("gui_output_too_large");
    }
    frame[..4].copy_from_slice(&(length as u32).to_be_bytes());
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_envelope_rejects_replay_and_noncanonical_progress() {
        #[derive(Debug, serde::Deserialize, PartialEq)]
        #[serde(deny_unknown_fields)]
        struct Request {
            operation: String,
        }

        let valid = r#"{"session":"current","sequence":2,"progress":true,"operation":"install"}"#;
        assert_eq!(
            decode_request(valid, "current", 2),
            Ok((
                Request {
                    operation: "install".into()
                },
                true
            ))
        );
        for (session, sequence) in [("other", 2), ("current", 3)] {
            assert_eq!(
                decode_request::<Request>(valid, session, sequence),
                Err("gui_request_stale")
            );
        }
        for invalid in [
            r#"{"session":"current","sequence":2,"progress":false,"operation":"install"}"#,
            r#"{"session":"current","session":"other","sequence":2,"operation":"install"}"#,
            r#"{"session":"current","sequence":2,"operation":"install","extra":0}"#,
        ] {
            assert_eq!(
                decode_request::<Request>(invalid, "current", 2),
                Err("gui_request_invalid")
            );
        }
    }

    #[test]
    fn prefix_and_body_use_one_deadline_after_the_first_byte() {
        let frame = encode(&json!({"status": "ready"})).unwrap();
        let mut bytes = &frame[1..];
        let mut calls = Vec::new();
        let timeout = Duration::from_secs(3);
        let (body, started) = receive(
            timeout,
            false,
            |prefix| {
                prefix[0] = frame[0];
                Ok(1)
            },
            |buffer, deadline| {
                calls.push(deadline);
                let (head, remaining) = bytes.split_at(buffer.len());
                buffer.copy_from_slice(head);
                bytes = remaining;
                Ok(true)
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(body, r#"{"status":"ready"}"#);
        assert!(bytes.is_empty());
        assert_eq!(calls, [started + timeout, started + timeout]);
    }

    #[test]
    fn input_limits_and_truncation_are_checked_before_delivery() {
        let timeout = Duration::from_secs(3);
        assert_eq!(
            receive(timeout, false, |_| Ok(0), |_, _| unreachable!()),
            Ok(None)
        );
        for (limit, large_result) in [(MAX_REQUEST, false), (MAX_RESPONSE, true)] {
            let prefix = ((limit + 1) as u32).to_be_bytes();
            let result = receive(
                timeout,
                large_result,
                |buffer| {
                    *buffer = prefix;
                    Ok(4)
                },
                |_, _| unreachable!(),
            );
            assert_eq!(result, Err("gui_frame_too_large"));
        }
        assert_eq!(
            receive(
                timeout,
                false,
                |prefix| {
                    *prefix = [0, 0, 0, 1];
                    Ok(4)
                },
                |_, _| Ok(false)
            ),
            Err("gui_frame_truncated")
        );
    }

    #[test]
    fn only_a_catalog_response_can_use_the_larger_output_budget() {
        let payload = "x".repeat(MAX_RESPONSE);
        assert_eq!(
            encode(&json!({"status": "view", "payload": payload})),
            Err("gui_output_too_large")
        );
        let frame = encode(&json!({"status": "plugin_list", "payload": payload})).unwrap();
        assert_eq!(&frame[..4], &((frame.len() - 4) as u32).to_be_bytes());
        assert_eq!(
            encode(&json!({"status": "plugin_list", "payload": "x".repeat(MAX_CATALOG_RESPONSE)})),
            Err("gui_output_too_large")
        );
    }
}
