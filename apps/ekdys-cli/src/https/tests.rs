use super::*;
use crate::packages::Control as PackageControl;
#[cfg(target_os = "linux")]
use rustls::{ClientConfig, RootCertStore};
#[cfg(target_os = "linux")]
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[test]
#[cfg(target_os = "linux")]
fn pending_connect_uses_original_package_control() {
    let (_listener, _pending, address) = crate::tcp::tests::pending_listener();
    let config = Arc::new(
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(RootCertStore::empty())
            .with_no_client_auth(),
    );
    let started = Instant::now();
    let cancelled = || started.elapsed() >= Duration::from_millis(40);
    let control = PackageControl::until(started + Duration::from_secs(1), &cancelled);
    assert_eq!(
        get(
            Request {
                host: "synthetic.ekdys.test",
                authority: "synthetic.ekdys.test",
                address: *address.ip(),
                port: address.port(),
                path: "/",
                max: 1,
                expected: None
            },
            &config,
            &control
        ),
        Err("package_cancelled")
    );
    assert!(started.elapsed() < Duration::from_millis(500));
    // Keep the existing package precedence when cancellation and expiry agree.
    let expired = PackageControl::until(started, &|| true);
    assert_eq!(
        get(
            Request {
                host: "synthetic.ekdys.test",
                authority: "synthetic.ekdys.test",
                address: *address.ip(),
                port: address.port(),
                path: "/",
                max: 1,
                expected: None
            },
            &config,
            &expired
        ),
        Err("package_cancelled")
    );
}
