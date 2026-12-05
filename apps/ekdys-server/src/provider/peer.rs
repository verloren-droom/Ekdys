//! Independently selected OS identity for one connected local stream.
//! Credentials describe connection establishment, not later FD recipients,
//! executable identity or a restriction on forwarding delivered data.

use std::os::fd::AsFd;

/// Public recipient expectations supplied by the trusted launcher before I/O.
/// Neither the connection nor its request establishes these expectations.
pub struct PeerIdentity {
    uid: u32,
    pid: i32,
}

impl PeerIdentity {
    pub fn uid(&self) -> u32 {
        self.uid
    }

    pub fn from_decimal(uid: &str, pid: &str) -> Result<Self, &'static str> {
        if [uid, pid]
            .iter()
            .any(|value| value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()))
        {
            return Err("invalid_provider_peer_identity");
        }
        let uid = uid
            .parse::<u32>()
            .ok()
            .filter(|uid| *uid != u32::MAX)
            .ok_or("invalid_provider_peer_identity")?;
        let pid = pid
            .parse::<i32>()
            .ok()
            .filter(|pid| *pid > 0)
            .ok_or("invalid_provider_peer_identity")?;
        Ok(Self { uid, pid })
    }

    /// Validate the OS snapshot of a connected AF_UNIX SOCK_STREAM peer.
    /// The launcher must establish the real connection and exclusively own
    /// its channel and process lifetime; socketpair creator credentials do
    /// not identify a process that later inherits an endpoint.
    pub fn validate(&self, fd: &impl AsFd) -> Result<(), &'static str> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use nix::sys::socket::{SockType, UnixAddr, getpeername, getsockopt, sockopt};
            use std::os::fd::AsRawFd;

            getpeername::<UnixAddr>(fd.as_fd().as_raw_fd())
                .map_err(|_| "provider_peer_requires_stream")?;
            if getsockopt(fd, sockopt::SockType).map_err(|_| "provider_peer_unavailable")?
                != SockType::Stream
            {
                return Err("provider_peer_requires_stream");
            }

            #[cfg(target_os = "macos")]
            let (uid, pid) = {
                let credentials = getsockopt(fd, sockopt::LocalPeerCred)
                    .map_err(|_| "provider_peer_unavailable")?;
                if credentials.version() != nix::libc::XUCRED_VERSION {
                    return Err("provider_peer_unavailable");
                }
                let pid = getsockopt(fd, sockopt::LocalPeerPid)
                    .map_err(|_| "provider_peer_unavailable")?;
                (credentials.uid(), pid)
            };

            #[cfg(target_os = "linux")]
            let (uid, pid) = {
                let credentials = getsockopt(fd, sockopt::PeerCredentials)
                    .map_err(|_| "provider_peer_unavailable")?;
                (credentials.uid(), credentials.pid())
            };

            if uid != self.uid || pid <= 0 || pid != self.pid {
                return Err("provider_peer_denied");
            }
            Ok(())
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = (fd, self.uid, self.pid);
            Err("provider_peer_unsupported")
        }
    }
}
