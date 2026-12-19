//! One caller-owned IPv4 connection; shared by peer exchange, package HTTPS and SMTP.
use std::{
    io::ErrorKind,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};

#[cfg(unix)]
#[path = "tcp/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "tcp/windows.rs"]
mod platform;

pub(crate) use platform::{IoStream, Listener, bind, from_pending, from_socket, prepare_pending};
pub use platform::{Stream, connect};

pub(crate) const CANCEL_REVIEW_INTERVAL: Duration = Duration::from_millis(25);

/// A pending connection can disappear before accept returns a socket.
/// Callers recheck shutdown and the original deadline before trying again.
pub fn retry_accept(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::Interrupted | ErrorKind::ConnectionAborted | ErrorKind::ConnectionReset
    )
}

/// Destination policy for package downloads and SMTP submission. LAN transports have separate rules.
pub fn is_public_ipv4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !address.is_private()
        && !address.is_loopback()
        && !address.is_link_local()
        && !address.is_broadcast()
        && !address.is_documentation()
        && a != 0
        && a < 224
        && !(a == 100 && (64..=127).contains(&b))
        && !(a == 192 && b == 0 && c == 0)
        // RFC 7526 retired the public 6to4 relay anycast prefix.
        && !(a == 192 && b == 88 && c == 99)
        && !(a == 198 && (b == 18 || b == 19))
}

/// Select the concrete address once so the socket uses the validated DNS result.
pub fn first_public_ipv4(endpoints: impl IntoIterator<Item = SocketAddr>) -> Option<Ipv4Addr> {
    endpoints
        .into_iter()
        .find_map(|endpoint| match endpoint.ip() {
            IpAddr::V4(address) if is_public_ipv4(address) => Some(address),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::{ErrorKind, first_public_ipv4, is_public_ipv4, retry_accept};

    #[test]
    fn accept_retries_only_interrupts_and_dropped_connections() {
        assert!(retry_accept(ErrorKind::Interrupted));
        assert!(retry_accept(ErrorKind::ConnectionAborted));
        assert!(retry_accept(ErrorKind::ConnectionReset));
        assert!(!retry_accept(ErrorKind::WouldBlock));
        assert!(!retry_accept(ErrorKind::PermissionDenied));
        assert!(!retry_accept(ErrorKind::OutOfMemory));
        assert!(!retry_accept(ErrorKind::Other));
    }

    #[test]
    fn dns_selection_skips_disallowed_addresses_and_returns_the_validated_ip() {
        let private = "10.1.2.3:443".parse().unwrap();
        let link_local = "169.254.1.2:443".parse().unwrap();
        let public: std::net::SocketAddr = "1.1.1.1:443".parse().unwrap();
        assert_eq!(first_public_ipv4([private, link_local]), None);
        assert_eq!(
            first_public_ipv4([private, public, link_local]).map(std::net::IpAddr::V4),
            Some(public.ip())
        );
    }

    #[test]
    fn public_destinations_exclude_special_ranges_at_their_boundaries() {
        for address in [
            "0.0.0.0",
            "10.0.0.1",
            "127.0.0.1",
            "169.254.1.1",
            "192.0.2.1",
            "100.64.0.0",
            "100.127.255.255",
            "192.0.0.255",
            "192.88.99.0",
            "192.88.99.255",
            "198.18.0.0",
            "198.19.255.255",
            "224.0.0.0",
            "255.255.255.255",
        ] {
            assert!(!is_public_ipv4(address.parse().unwrap()), "{address}");
        }
        for address in [
            "100.63.255.255",
            "100.128.0.0",
            "192.0.1.0",
            "192.88.98.255",
            "192.88.100.0",
            "198.17.255.255",
            "198.20.0.0",
            "223.255.255.255",
        ] {
            assert!(is_public_ipv4(address.parse().unwrap()), "{address}");
        }
    }
}
