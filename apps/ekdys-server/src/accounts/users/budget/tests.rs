use super::*;

fn initial() -> State {
    State {
        directory: [3; 32],
        highest: 100_000,
        sequence: 1,
        times: Vec::new(),
        limits: UserLimits::default(),
    }
}

#[test]
fn exact_window_expiry_regression_and_sequence_never_refund_or_wrap() {
    let mut state = initial();
    for _ in 0..UserLimits::default().login_attempts {
        state = state.reserve(100_000).unwrap();
    }
    assert_eq!(
        state.reserve(159_999).err(),
        Some("user_login_rate_limited")
    );
    let next = state.reserve(160_000).unwrap();
    assert_eq!(next.times.len(), 9);
    assert_eq!(next.sequence, 10);
    assert_eq!(
        next.reserve(159_999).err(),
        Some("user_login_clock_regressed")
    );
    let mut exhausted = initial();
    exhausted.sequence = u64::MAX;
    assert_eq!(
        exhausted.reserve(100_001).err(),
        Some("user_login_budget_exhausted")
    );
}

#[test]
fn authenticated_plaintext_requires_exact_binding_order_padding_and_length() {
    let mut state = initial()
        .reserve(100_001)
        .unwrap()
        .reserve(100_002)
        .unwrap();
    let plain = state.encode();
    assert_eq!(
        State::decode(&plain[..], &[3; 32]).unwrap().times,
        state.times
    );
    assert!(State::decode(&plain[..], &[4; 32]).is_err());
    assert!(State::decode(&plain[..127], &[3; 32]).is_err());
    for index in [0, 1, 2, 24, 56, 72, 120, 127] {
        let mut altered = plain.clone();
        altered[index] = 255;
        assert!(
            State::decode(&altered[..], &[3; 32]).is_err(),
            "byte {index}"
        );
    }
    state.times.swap(0, 1);
    assert!(State::decode(&state.encode()[..], &[3; 32]).is_err());
}

#[test]
fn forward_wall_jump_cannot_release_window_and_regression_fails_closed() {
    assert_eq!(
        bounded_time(9_000_000, 100_000, 1_000, 100_000),
        Ok(101_000)
    );
    assert_eq!(bounded_time(100_500, 100_000, 1_000, 100_000), Ok(100_500));
    assert_eq!(
        bounded_time(99_999, 100_000, 1_000, 100_000),
        Err("user_login_clock_regressed")
    );
    assert_eq!(
        bounded_time(u64::MAX, u64::MAX, 1, 100_000),
        Err("user_login_clock_invalid")
    );
}
