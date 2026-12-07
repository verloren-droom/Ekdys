//! GUI control frame rules independent of the operating system pipe adapter.

use serde_json::Value;
use std::time::{Duration, Instant};

const MAX_REQUEST: usize = 4096;
pub(crate) const MAX_RESPONSE: usize = 16_384;
const MAX_CATALOG_RESPONSE: usize = 32_768;

pub(crate) fn receive(
    timeout: Duration,
    large_result: bool,
    mut read: impl FnMut(&mut [u8], Option<Instant>) -> Result<bool, &'static str>,
) -> Result<Option<(String, Instant)>, &'static str> {
    let mut prefix = [0; 4];
    if !read(&mut prefix[..1], None)? {
        return Ok(None);
    }
    let started = Instant::now();
    let deadline = started + timeout;
    if !read(&mut prefix[1..], Some(deadline))? {
        return Err("gui_frame_truncated");
    }
    let length = u32::from_be_bytes(prefix) as usize;
    let limit = if large_result {
        MAX_RESPONSE
    } else {
        MAX_REQUEST
    };
    if length == 0 || length > limit {
        return Err("gui_frame_too_large");
    }
    let mut body = vec![0; length];
    if !read(&mut body, Some(deadline))? {
        return Err("gui_frame_truncated");
    }
    let text = String::from_utf8(body).map_err(|_| "gui_frame_invalid")?;
    Ok(Some((text, started)))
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
    fn prefix_and_body_use_one_deadline_after_the_first_byte() {
        let frame = encode(&json!({"status": "ready"})).unwrap();
        let mut bytes = frame.as_slice();
        let mut calls = Vec::new();
        let timeout = Duration::from_secs(3);
        let (body, started) = receive(timeout, false, |buffer, deadline| {
            calls.push(deadline);
            let (head, remaining) = bytes.split_at(buffer.len());
            buffer.copy_from_slice(head);
            bytes = remaining;
            Ok(true)
        })
        .unwrap()
        .unwrap();
        assert_eq!(body, r#"{"status":"ready"}"#);
        assert!(bytes.is_empty());
        assert_eq!(
            calls,
            [None, Some(started + timeout), Some(started + timeout)]
        );
    }

    #[test]
    fn input_limits_and_truncation_are_checked_before_delivery() {
        let timeout = Duration::from_secs(3);
        assert_eq!(receive(timeout, false, |_, _| Ok(false)), Ok(None));
        for (limit, large_result) in [(MAX_REQUEST, false), (MAX_RESPONSE, true)] {
            let prefix = ((limit + 1) as u32).to_be_bytes();
            let mut used = 0;
            let result = receive(timeout, large_result, |buffer, _| {
                buffer.copy_from_slice(&prefix[used..used + buffer.len()]);
                used += buffer.len();
                Ok(true)
            });
            assert_eq!(used, 4);
            assert_eq!(result, Err("gui_frame_too_large"));
        }
        assert_eq!(
            receive(timeout, false, |buffer, deadline| {
                if buffer.len() == 3 {
                    buffer.copy_from_slice(&[0, 0, 1]);
                    return Ok(true);
                }
                Ok(deadline.is_none())
            }),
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
