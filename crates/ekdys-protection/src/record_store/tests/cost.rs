//! Explicit local cost measurement through authorization, AEAD and final delivery.
use super::*;
use std::{hint::black_box, time::Instant};

#[test]
#[ignore = "bounded local protected-record cost comparison; run explicitly in release"]
fn protected_record_cost() {
    const SAMPLES: usize = 256;
    let (policy, name) = match std::env::var("EKDYS_RECORD_COMPRESSION").as_deref() {
        Ok("disabled") => (Compression::Disabled, "disabled"),
        Ok("if_smaller") => (Compression::IfSmaller, "if_smaller"),
        _ => panic!("select an explicit EKDYS_RECORD_COMPRESSION comparison policy"),
    };
    let mut random = 0x74a6_95c3_81f2_eb0d_u64;
    let binary: Vec<u8> = (0..MAX_PLAINTEXT_BYTES)
        .map(|_| {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            random as u8
        })
        .collect();
    let item = b"{\"kind\":\"draft\",\"text\":\"synthetic repeating text\",\"pending\":false}\n";
    let repeated: Vec<u8> = item
        .iter()
        .copied()
        .cycle()
        .take(MAX_PLAINTEXT_BYTES)
        .collect();
    for (case, plaintext) in [
        ("small", &binary[..128]),
        ("repeated_64k", repeated.as_slice()),
        ("binary_64k", binary.as_slice()),
    ] {
        let (host, mut owner, mut store) = setup();
        let mut times = Vec::with_capacity(SAMPLES);
        let started = Instant::now();
        for revision in 1..=SAMPLES {
            let sample = Instant::now();
            let pending = store
                .begin_write(&host, &mut owner, black_box(plaintext), policy)
                .unwrap();
            assert_eq!(
                store.commit_write(&host, &owner, pending).unwrap(),
                revision as u64
            );
            let pending = store.begin_read(&host, &owner).unwrap();
            let decoded = store.finish_read(&host, &owner, pending).unwrap();
            assert_eq!(decoded.as_slice(), plaintext);
            black_box(&decoded);
            drop(decoded);
            times.push(sample.elapsed().as_nanos());
        }
        let elapsed = started.elapsed().as_nanos();
        times.sort_unstable();
        let p99 = times[(SAMPLES * 99).div_ceil(100) - 1];
        println!(
            "record_cost {{\"policy\":\"{name}\",\"case\":\"{case}\",\"samples\":{SAMPLES},\"plaintext_bytes\":{},\"ciphertext_bytes\":{},\"ciphertext_capacity\":{},\"elapsed_ns\":{elapsed},\"p50_ns\":{},\"p99_ns\":{p99},\"max_ns\":{}}}",
            plaintext.len(),
            current(&store).ciphertext.len(),
            current(&store).ciphertext.capacity(),
            times[SAMPLES / 2],
            times[SAMPLES - 1]
        );
    }
}
