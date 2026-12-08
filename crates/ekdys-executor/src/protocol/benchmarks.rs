//! Opt-in Release comparison for bounded request encoding and buffer cleanup.

use super::*;
use std::{hint::black_box, time::Instant};

#[test]
#[ignore = "release frame performance measurement"]
fn request_frame_cost() {
    if cfg!(debug_assertions) {
        panic!("run the frame benchmark with --release");
    }
    const SAMPLES: usize = 100;
    for (name, source) in [
        ("plain", "a".repeat(MAX_SOURCE_BYTES)),
        ("escaped", "\0".repeat(MAX_SOURCE_BYTES)),
    ] {
        let input = format!("\"{}\"", "x".repeat(65_534));
        let request = BorrowedRequest {
            entry: None,
            protocol_version: 1,
            mode: InvocationMode::Call,
            source: &source,
            input: &input,
            resources: &[],
        };
        // Retain the first measured frame as the reference for subsequent
        // byte comparisons. Copy-only uses the already encoded wire bytes.
        let mut reference: Option<Zeroizing<Vec<u8>>> = None;
        let mut samples = [const { Vec::new() }; 4];
        for round in 0..SAMPLES {
            for position in 0..samples.len() {
                let method = (position + round) % samples.len();
                let started = Instant::now();
                let frame = match method {
                    0 => encode_request(source.as_str().into(), &input, InvocationMode::Call)
                        .unwrap(),
                    1 => encode_with_capacity(
                        &request,
                        source.len() + input.len() + 96,
                        MAX_REQUEST_FRAME_BYTES,
                    )
                    .unwrap(),
                    2 => encode_with_capacity(
                        &request,
                        reference.as_ref().unwrap().len(),
                        MAX_REQUEST_FRAME_BYTES,
                    )
                    .unwrap(),
                    _ => reference.as_ref().unwrap().clone(),
                };
                let encoded = started.elapsed();
                if let Some(expected) = &reference {
                    assert!(frame.as_slice() == expected.as_slice());
                } else {
                    reference = Some(frame.clone());
                }
                let cleanup = Instant::now();
                drop(black_box(frame));
                samples[method].push((encoded + cleanup.elapsed()).as_nanos());
            }
        }
        let bytes = reference.unwrap().len();
        for (method, mut times) in ["current", "previous", "known_length", "copy_only"]
            .into_iter()
            .zip(samples)
        {
            let first = times[0];
            times.sort_unstable();
            println!(
                "frame={name} method={method} bytes={bytes} samples={SAMPLES} first_ns={first} p50_ns={} p99_ns={} max_ns={}",
                times[49], times[98], times[99]
            );
        }
    }
}
