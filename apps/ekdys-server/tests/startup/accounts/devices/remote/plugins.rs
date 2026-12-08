//! Real GUI-account CLI substrate and server keep concurrent plugin leases isolated.
use super::*;

#[path = "../../../../../../../plugins/chat-ts/test/rust/account_leases.rs"]
mod chat;

#[test]
fn server_rejects_plugin_ids_from_other_packages_or_connections() {
    use ekdys_peer::account::{live, password, plugins};
    let pki = pki::Pki::new();
    let directory = Directory::new();
    let identity = fixture(&directory);
    let foreground = [17; 32];
    let background = [18; 32];
    let siblings: [[u8; 32]; plugins::MAX_SESSIONS - 2] =
        std::array::from_fn(|index| [32 + index as u8; 32]);
    let mut policy = vec![plugins::MAX_SESSIONS as u8];
    policy.extend(plugins::open_payload(&foreground, false));
    policy.extend(plugins::open_payload(&background, true));
    for sibling in &siblings {
        policy.extend(plugins::open_payload(sibling, true));
    }

    let mut old: Option<Zeroizing<plugins::SessionId>> = None;
    for policy in [Some(policy.as_slice()), Some(policy.as_slice()), None] {
        let (child, _supervisor, ready) =
            server_with_policy(&directory, &identity, &pki, "--serve-user-session", policy);
        let addr: SocketAddrV4 = ready["address"].as_str().unwrap().parse().unwrap();
        let selected = password::UserSelection::new(
            ready["instance"].as_str().unwrap(),
            &"a".repeat(64),
            identity["id"].as_str().unwrap(),
        )
        .unwrap();
        let lifetime = live::Lifetime::new(Instant::now());
        let control = ekdys_peer::Control::for_live(&lifetime, &|| false);
        pki.pair(0, 1, live::SCOPE)
            .converse(addr, "peer.ekdys.test", &control, |wire| {
                password::login(
                    wire,
                    &selected,
                    Zeroizing::new(identity["password"].as_str().unwrap().to_owned()),
                    |session| {
                        assert_eq!(
                            session.device_presence(None),
                            Err("account_presence_unavailable")
                        );
                        assert!(session.open_plugin(&[19; 32], false)?.lease().is_none());
                        if policy.is_none() {
                            assert!(session.open_plugin(&foreground, false)?.lease().is_none());
                            return session.logout();
                        }
                        let fg = session
                            .open_plugin(&foreground, false)?
                            .lease()
                            .expect("foreground admitted");
                        let bg = session
                            .open_plugin(&background, true)?
                            .lease()
                            .expect("background admitted");
                        let mut leases = Vec::new();
                        for sibling in &siblings {
                            let lease = session.open_plugin(sibling, true)?.lease().unwrap();
                            leases.push((sibling, lease));
                        }
                        for &(package, ref lease) in &leases {
                            assert!(session.check_plugin(package, lease)?);
                        }
                        if let Some(previous) = &old {
                            assert!(!session.check_plugin(&foreground, previous)?);
                        }
                        assert!(!session.close_plugin(&background, &fg)?);
                        assert!(session.check_plugin(&background, &bg)?);
                        session.set_plugin_foreground(false)?;
                        assert!(!session.check_plugin(&foreground, &fg)?);
                        assert!(session.check_plugin(&background, &bg)?);
                        for (package, lease) in leases {
                            assert!(session.close_plugin(package, &lease)?);
                            assert!(!session.check_plugin(package, &lease)?);
                            assert!(session.check_plugin(&background, &bg)?);
                        }
                        session.set_plugin_foreground(true)?;
                        old = session.open_plugin(&foreground, false)?.lease();
                        session.logout()
                    },
                )
            })
            .unwrap();
        end(child, true);
    }
}
