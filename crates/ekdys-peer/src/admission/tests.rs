use super::*;

#[test]
fn configured_limits_use_the_same_wire_range_on_all_targets() {
    fn parse(total: &str, per_ip: &str) -> Result<Rules, &'static str> {
        let raw =
            format!(r#"{{"allow":[],"deny":[],"maxConnections":{total},"maxPerIp":{per_ip}}}"#);
        let rules: Rules = serde_json::from_str(&raw).map_err(|_| "network_policy_invalid")?;
        rules.validate()?;
        Ok(rules)
    }
    for (total, per_ip) in [
        ("0", "1"),
        ("9", "10"),
        ("null", "0"),
        ("-1", "1"),
        ("1.0", "1"),
        ("true", "1"),
        ("4294967296", "1"),
        ("null", "4294967296"),
    ] {
        assert!(parse(total, per_ip).is_err(), "{total} {per_ip}");
    }
    assert!(parse("4294967295", "4294967295").is_ok());
    let gate = Admission::fixed(parse("513", "512").unwrap()).unwrap();
    let ip = Ipv4Addr::LOCALHOST;
    let other = Ipv4Addr::new(192, 0, 2, 3);
    let held = (0..512)
        .map(|_| gate.acquire(ip).unwrap())
        .collect::<Vec<_>>();
    assert!(matches!(gate.acquire(ip), Err(Rejection::Capacity)));
    let last = gate.acquire(other).unwrap();
    assert!(matches!(gate.acquire(other), Err(Rejection::Capacity)));
    drop((held, last));
    let active = gate.active.lock().unwrap();
    assert_eq!(active.total, 0);
    assert!(active.by_ip.is_empty());
}

#[test]
fn cloned_admissions_share_one_capacity_across_concurrent_sources() {
    let gate = Admission::fixed(Rules {
        max_connections: Some(6),
        max_per_ip: 4,
        ..Default::default()
    })
    .unwrap();
    let barrier = std::sync::Barrier::new(25);
    std::thread::scope(|scope| {
        for n in 0..24 {
            let gate = gate.clone();
            let barrier = &barrier;
            scope.spawn(move || {
                let permit = gate.acquire(Ipv4Addr::new(192, 0, 2, 1 + n % 2));
                barrier.wait();
                barrier.wait();
                drop(permit);
            });
        }
        barrier.wait();
        let snapshot = {
            let active = gate.active.lock().unwrap();
            (active.total, active.by_ip.values().copied().max())
        };
        barrier.wait();
        assert_eq!(snapshot.0, 6);
        assert!(snapshot.1.unwrap() <= 4);
    });
    assert_eq!(gate.active.lock().unwrap().total, 0);
    assert!(gate.active.lock().unwrap().by_ip.is_empty());
}

#[test]
fn releasing_a_connection_is_independent_of_policy_io() {
    let gate = Admission::new(|| Ok(Arc::new(Rules::default())));
    let permit = gate.acquire(Ipv4Addr::LOCALHOST).unwrap();
    let Policy::Live(source) = gate.policy.as_ref() else {
        unreachable!()
    };
    let policy = source.lock().unwrap();
    std::thread::scope(|scope| {
        let (released, received) = std::sync::mpsc::channel();
        scope.spawn(move || {
            drop(permit);
            released.send(()).unwrap();
        });
        let observed = received.recv_timeout(std::time::Duration::from_secs(2));
        drop(policy);
        observed.unwrap();
    });
    assert_eq!(gate.active.lock().unwrap().total, 0);
}

#[test]
fn unlimited_total_allows_distinct_sources_and_preserves_the_per_ip_limit() {
    let json = r#"{"allow":[],"deny":[],"maxConnections":null,"maxPerIp":1}"#;
    let rules: Rules = serde_json::from_str(json).unwrap();
    assert!(serde_json::from_str::<Rules>(r#"{"allow":[],"deny":[],"maxPerIp":1}"#).is_err());
    let gate = Admission::fixed(rules).unwrap();
    let held: Vec<_> = (1..=64)
        .map(|n| gate.acquire(Ipv4Addr::new(192, 0, 2, n)).unwrap())
        .collect();
    assert!(matches!(
        gate.acquire(Ipv4Addr::new(192, 0, 2, 4)),
        Err(Rejection::Capacity)
    ));
    drop(held);
    assert!(gate.active.lock().unwrap().by_ip.is_empty());
    assert!(gate.acquire(Ipv4Addr::new(192, 0, 2, 4)).is_ok());
}

#[test]
fn ipv4_boundaries_and_shared_capacity_follow_live_permits() {
    let network = |v: &str| Network::try_from(v.to_owned()).unwrap();
    for v in ["127.0.0.1/8", "::1", "10.0.0.0/33", "0.0.0.0/00", "abc"] {
        assert!(Network::try_from(v.to_owned()).is_err());
    }
    let a = Ipv4Addr::new(192, 0, 2, 1);
    let b = Ipv4Addr::new(192, 0, 2, 2);
    let rules = Rules {
        allow: vec![network("192.0.2.0/24")],
        deny: vec![network("192.0.2.3/32")],
        max_connections: Some(2),
        max_per_ip: 1,
    };
    assert!(network("0.0.0.0/0").contains(a));
    assert!(!rules.allows(Ipv4Addr::LOCALHOST));
    assert!(!rules.allows(Ipv4Addr::new(192, 0, 2, 3)));
    assert!(
        Rules {
            allow: vec![network("0.0.0.0/0"); 33],
            ..rules.clone()
        }
        .validate()
        .is_err()
    );
    let current = Arc::new(Mutex::new(Arc::new(rules)));
    let source = current.clone();
    let gate = Admission::new(move || Ok(source.lock().unwrap().clone()));
    let first = gate.acquire(a).unwrap();
    assert!(matches!(gate.acquire(a), Err(Rejection::Capacity)));
    let second = gate.clone().acquire(b).unwrap();
    *current.lock().unwrap() = Arc::new(Rules {
        max_connections: Some(1),
        max_per_ip: 1,
        ..Default::default()
    });
    drop(first);
    assert!(matches!(gate.acquire(a), Err(Rejection::Capacity)));
    drop(second);
    assert!(gate.acquire(a).is_ok());
}

#[test]
fn policy_read_failures_never_fall_back_to_a_previous_allow() {
    let ip = Ipv4Addr::LOCALHOST;
    let denied = Rules {
        deny: vec!["127.0.0.1".to_string().try_into().unwrap()],
        ..Default::default()
    };
    let invalid = Rules {
        max_per_ip: 0,
        ..Default::default()
    };
    let original = Arc::new(Rules::default());
    let mut updates = [
        Ok(original.clone()),
        Err("unavailable"),
        Ok(Arc::new(invalid)),
        Ok(Arc::new(denied)),
        Ok(original),
    ]
    .into_iter();
    let gate = Admission::new(move || updates.next().unwrap());
    let first = gate.acquire(ip).unwrap();
    assert!(matches!(gate.acquire(ip), Err(Rejection::Unavailable)));
    assert!(matches!(gate.acquire(ip), Err(Rejection::Unavailable)));
    assert!(matches!(gate.acquire(ip), Err(Rejection::Address)));
    assert_eq!(gate.active.lock().unwrap().total, 1);
    drop(first);
    assert!(gate.acquire(ip).is_ok());
    assert!(gate.active.lock().unwrap().by_ip.is_empty());
}
