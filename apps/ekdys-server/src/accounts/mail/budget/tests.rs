use super::*;

#[test]
fn rolling_windows_canonical_mailboxes_clock_regression_and_exhaustion() {
    let state = State {
        configuration: [7; 32],
        key: Zeroizing::new([9; 32]),
        highest: 1,
        sequence: 1,
        entries: Vec::new(),
        verifications: Vec::new(),
    };
    assert_eq!(
        state.mailbox(&[3; 32], "Local@EXAMPLE.test"),
        state.mailbox(&[3; 32], "Local@example.test")
    );
    assert_ne!(
        state.mailbox(&[3; 32], "Local@example.test"),
        state.mailbox(&[3; 32], "local@example.test")
    );
    let mut state = state;
    for i in 0..8 {
        state = state
            .reserve(
                1000 + i,
                state.mailbox(&[3; 32], &format!("u{i}@example.test")),
                MailLimits::default(),
            )
            .unwrap();
    }
    assert_eq!(
        state
            .reserve(
                60_999,
                state.mailbox(&[3; 32], "next@example.test"),
                MailLimits::default()
            )
            .err(),
        Some("mail_budget_limited")
    );
    state = state
        .reserve(
            61_000,
            state.mailbox(&[3; 32], "next@example.test"),
            MailLimits::default(),
        )
        .unwrap();
    assert_eq!(
        state
            .reserve(
                299_999,
                state.mailbox(&[3; 32], "u0@EXAMPLE.test"),
                MailLimits::default()
            )
            .err(),
        Some("mail_budget_limited")
    );
    state = state
        .reserve(
            301_000,
            state.mailbox(&[3; 32], "u0@EXAMPLE.test"),
            MailLimits::default(),
        )
        .unwrap();
    let plain = state.encode();
    assert!(State::decode(&*plain, &[7; 32]).is_ok());
    assert!(State::decode(&*plain, &[8; 32]).is_err());
    assert_eq!(
        state
            .reserve(1, Zeroizing::new([6; 32]), MailLimits::default())
            .err(),
        Some("mail_budget_clock_regressed")
    );
    state.sequence = u64::MAX;
    assert_eq!(
        state
            .reserve(401_000, Zeroizing::new([6; 32]), MailLimits::default())
            .err(),
        Some("mail_budget_exhausted")
    );
    assert_eq!(bounded_time(5000, 1000, 50, 1000), Ok(1050));
    assert_eq!(
        bounded_time(999, 1000, 50, 1000),
        Err("mail_budget_clock_regressed")
    );
    assert_eq!(
        bounded_time(5000, 1000, 50, 1100),
        Err("mail_budget_clock_regressed")
    );
    assert_eq!(
        bounded_time(5000, u64::MAX, 1, 1),
        Err("mail_budget_clock_invalid")
    );
    for offset in [0, 1, 2, 8, 24, 88, 2648, 4095] {
        let mut corrupt = plain.clone();
        corrupt[offset] ^= 0xff;
        assert!(
            State::decode(&*corrupt, &[7; 32]).is_err(),
            "offset {offset}"
        );
    }
}

fn initial() -> State {
    State {
        configuration: [7; 32],
        key: Zeroizing::new([9; 32]),
        highest: 1,
        sequence: 1,
        entries: Vec::new(),
        verifications: Vec::new(),
    }
}

#[test]
fn verification_windows_capacity_domains_and_configuration_changes_preserve_history() {
    let defaults = MailLimits::default();
    let mut state = initial();
    let tag = state.verification_mailbox(&[3; 32], "Case@EXAMPLE.test");
    assert_eq!(
        tag,
        state.verification_mailbox(&[3; 32], "Case@example.test")
    );
    assert_ne!(tag, state.mailbox(&[3; 32], "Case@example.test"));
    for time in 1000..1005 {
        state = state.reserve_verification(time, &tag, defaults).unwrap();
    }
    assert_eq!(
        state.reserve_verification(300_999, &tag, defaults).err(),
        Some("mail_verification_limited")
    );
    state = state.reserve_verification(301_004, &tag, defaults).unwrap();
    assert_eq!(state.verifications[0].times, [301_004]);
    let limited = MailLimits {
        verifications_per_window: 1,
        ..defaults
    };
    assert_eq!(
        state.reserve_verification(361_003, &[2; 32], limited).err(),
        Some("mail_verification_limited")
    );
    state = state
        .reserve_verification(361_004, &[2; 32], limited)
        .unwrap();
    let longer = MailLimits {
        verification_window_seconds: 300,
        verifications_per_window: 2,
        ..defaults
    };
    assert_eq!(
        state.reserve_verification(361_005, &[3; 32], longer).err(),
        Some("mail_verification_limited")
    );
    assert!(State::decode(&*state.encode(), &[7; 32]).is_ok());
    assert_eq!(
        state.reserve_verification(1, &tag, defaults).err(),
        Some("mail_budget_clock_regressed")
    );
    state.sequence = u64::MAX;
    assert_eq!(
        state.reserve_verification(700_000, &tag, defaults).err(),
        Some("mail_budget_exhausted")
    );

    let mut full = initial();
    for i in 0..64 {
        full = full.reserve_verification(1000, &[i; 32], defaults).unwrap();
    }
    assert_eq!(
        full.reserve_verification(60_999, &[65; 32], defaults).err(),
        Some("mail_verification_limited")
    );
    // Global window expired, but all 64 mailbox identity slots remain active.
    assert_eq!(
        full.reserve_verification(61_000, &[65; 32], defaults).err(),
        Some("mail_verification_limited")
    );
    full = full
        .reserve_verification(61_000, &[0; 32], defaults)
        .unwrap();
    assert!(State::decode(&*full.encode(), &[7; 32]).is_ok());
    full = full
        .reserve_verification(361_000, &[65; 32], defaults)
        .unwrap();
    assert_eq!(full.verifications.len(), 1);
}

#[test]
fn custom_send_cooldown_and_independent_verification_counters_are_not_reset() {
    let limits = MailLimits {
        mailbox_cooldown_seconds: 60,
        sends_per_window: 1,
        ..MailLimits::default()
    };
    let mut state = initial();
    let tag = state.mailbox(&[3; 32], "one@example.test");
    state = state.reserve(1000, tag.clone(), limits).unwrap();
    for i in 0..5 {
        state = state
            .reserve_verification(1000 + i, &[8; 32], limits)
            .unwrap();
    }
    assert_eq!(
        state.reserve(60_999, tag.clone(), limits).err(),
        Some("mail_budget_limited")
    );
    state = state.reserve(61_000, tag, limits).unwrap();
    assert!(State::decode(&*state.encode(), &[7; 32]).is_ok());
    let longer = MailLimits {
        send_window_seconds: 300,
        ..limits
    };
    assert_eq!(
        state
            .reserve(121_000, Zeroizing::new([8; 32]), longer)
            .err(),
        Some("mail_budget_limited")
    );
    assert_eq!(state.verifications[0].times.len(), 5);
    let plain = state.encode();
    for offset in [
        2,
        3,
        VERIFICATION_OFFSET + 32,
        VERIFICATION_OFFSET + 33,
        VERIFICATION_OFFSET + 40,
        BYTES - 1,
    ] {
        let mut altered = plain.clone();
        altered[offset] = 255;
        assert!(
            State::decode(&*altered, &[7; 32]).is_err(),
            "offset {offset}"
        );
    }
    assert!(State::decode(&plain[..4096], &[7; 32]).is_err());
    for version in [0, 2] {
        let mut invalid = plain.clone();
        invalid[0] = version;
        assert!(State::decode(&*invalid, &[7; 32]).is_err());
    }
}
