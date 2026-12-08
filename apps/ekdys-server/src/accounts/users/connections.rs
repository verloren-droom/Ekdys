//! Each authenticated socket owns its entry. The administrator sees only live entries.
use super::*;
use std::{collections::BTreeMap, net::Ipv4Addr, sync::Mutex};

type UserSessions = BTreeMap<(Ipv4Addr, Instant), usize>;

#[derive(Default, Clone)]
pub struct Connections(Arc<Mutex<BTreeMap<[u8; 16], UserSessions>>>);

#[must_use = "the registration belongs to the authenticated connection"]
pub(super) struct Connection {
    registry: Connections,
    user: [u8; 16],
    key: (Ipv4Addr, Instant),
}

impl Drop for Connection {
    fn drop(&mut self) {
        let mut users = self
            .registry
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let sessions = users.get_mut(&self.user).expect("registered account");
        let count = sessions.get_mut(&self.key).expect("registered session");
        *count -= 1;
        if *count == 0 {
            sessions.remove(&self.key);
        }
        if sessions.is_empty() {
            users.remove(&self.user);
        }
    }
}

#[derive(serde::Deserialize, serde::Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct ConnectionSnapshot {
    pub count: usize,
    pub addresses: Vec<Ipv4Addr>,
}

impl Connections {
    pub const MAX_REPORTED: usize = 8;
    pub(super) fn open(
        &self,
        user: [u8; 16],
        ip: Ipv4Addr,
        expires: Instant,
    ) -> Result<Connection, &'static str> {
        let key = (ip, expires);
        let mut users = self
            .0
            .lock()
            .map_err(|_| "account_connections_unavailable")?;
        *users.entry(user).or_default().entry(key).or_default() += 1;
        Ok(Connection {
            registry: self.clone(),
            user,
            key,
        })
    }

    pub fn snapshot(&self, user: [u8; 16]) -> Result<ConnectionSnapshot, &'static str> {
        let users = self
            .0
            .lock()
            .map_err(|_| "account_connections_unavailable")?;
        let now = Instant::now();
        let mut snapshot = ConnectionSnapshot {
            count: 0,
            addresses: Vec::new(),
        };
        if let Some(sessions) = users.get(&user) {
            for (&(ip, expires), &count) in sessions {
                if expires > now {
                    snapshot.count += count;
                    let shown = count.min(Self::MAX_REPORTED - snapshot.addresses.len());
                    snapshot.addresses.extend(std::iter::repeat_n(ip, shown));
                }
            }
        }
        Ok(snapshot)
    }
}

impl UserDirectory {
    pub fn connections(&self) -> Result<Connections, &'static str> {
        Ok(self.active()?.connections.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identical_socket_metadata_has_independent_lifetimes_and_bounded_delivery() {
        let registry = Connections::default();
        let until = Instant::now() + std::time::Duration::from_secs(60);
        let ip = Ipv4Addr::LOCALHOST;
        let mut held = (0..32)
            .map(|_| registry.open([3; 16], ip, until).unwrap())
            .collect::<Vec<_>>();
        let live = registry.snapshot([3; 16]).unwrap();
        assert_eq!(live.count, 32);
        assert_eq!(live.addresses, vec![ip; Connections::MAX_REPORTED]);
        held.truncate(1);
        assert_eq!(registry.snapshot([3; 16]).unwrap().count, 1);
        drop(held);
        assert!(registry.0.lock().unwrap().is_empty());
    }

    #[test]
    fn account_addresses_follow_socket_lifetime_scope_and_expiry() {
        let registry = Connections::default();
        let until = Instant::now() + std::time::Duration::from_secs(60);
        let a = Ipv4Addr::LOCALHOST;
        let b = Ipv4Addr::new(192, 0, 2, 8);
        let first = registry.open([1; 16], a, until).unwrap();
        let second = registry.open([1; 16], b, until).unwrap();
        let _other = registry.open([2; 16], b, until).unwrap();
        let _expired = registry.open([1; 16], a, Instant::now()).unwrap();
        assert_eq!(registry.snapshot([1; 16]).unwrap().addresses, vec![a, b]);
        drop(first);
        assert_eq!(registry.snapshot([1; 16]).unwrap().addresses, vec![b]);
        drop(second);
        assert!(registry.snapshot([1; 16]).unwrap().addresses.is_empty());
        assert_eq!(registry.snapshot([2; 16]).unwrap().addresses, vec![b]);
    }
}
