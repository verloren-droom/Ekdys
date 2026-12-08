//! Limits inbound IPv4 sockets before TLS. A permit follows the accepted connection.
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    net::Ipv4Addr,
    sync::{Arc, Mutex},
};

pub const MAX_FINITE_LIMIT: u8 = 8;
const MAX_RANGES: usize = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Network {
    address: Ipv4Addr,
    prefix: u8,
}

impl TryFrom<String> for Network {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let invalid = "network_range_invalid";
        let (address, prefix) = match value.split_once('/') {
            Some((ip, prefix)) => {
                let n = prefix.parse::<u8>().map_err(|_| invalid)?;
                if n > 32 || prefix != n.to_string() {
                    return Err(invalid);
                }
                (ip, n)
            }
            None => (value.as_str(), 32),
        };
        let address = address.parse::<Ipv4Addr>().map_err(|_| invalid)?;
        let rule = Self { address, prefix };
        if u32::from(address) & !rule.mask() != 0 {
            return Err(invalid);
        }
        Ok(rule)
    }
}
impl From<Network> for String {
    fn from(n: Network) -> Self {
        if n.prefix == 32 {
            n.address.to_string()
        } else {
            format!("{}/{}", n.address, n.prefix)
        }
    }
}
impl Network {
    fn mask(self) -> u32 {
        u32::MAX
            .checked_shl(32 - u32::from(self.prefix))
            .unwrap_or(0)
    }
    fn contains(self, ip: Ipv4Addr) -> bool {
        u32::from(ip) & self.mask() == u32::from(self.address)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rules {
    pub allow: Vec<Network>,
    pub deny: Vec<Network>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub max_connections: Option<u8>,
    pub max_per_ip: u8,
}
impl Default for Rules {
    fn default() -> Self {
        Self {
            allow: Vec::new(),
            deny: Vec::new(),
            max_connections: Some(MAX_FINITE_LIMIT),
            max_per_ip: MAX_FINITE_LIMIT,
        }
    }
}
impl Rules {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self
            .max_connections
            .is_some_and(|n| !(1..=MAX_FINITE_LIMIT).contains(&n))
            || !(1..=self.max_connections.unwrap_or(MAX_FINITE_LIMIT)).contains(&self.max_per_ip)
            || [&self.allow, &self.deny].iter().any(|rules| {
                rules.len() > MAX_RANGES
                    || rules
                        .iter()
                        .enumerate()
                        .any(|(i, r)| rules[..i].contains(r))
            })
        {
            return Err("network_policy_invalid");
        }
        Ok(())
    }
    fn allows(&self, ip: Ipv4Addr) -> bool {
        !self.deny.iter().any(|r| r.contains(ip))
            && (self.allow.is_empty() || self.allow.iter().any(|r| r.contains(ip)))
    }
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub revision: u32,
    pub rules: Rules,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "lowercase", deny_unknown_fields)]
pub enum Change {
    Read,
    Set {
        scope: String,
        revision: u32,
        rules: Rules,
    },
}

type Source = dyn FnMut() -> Result<Arc<Rules>, &'static str> + Send;
struct Policy {
    source: Box<Source>,
    verified: Option<Arc<Rules>>,
}
#[derive(Default)]
struct Active {
    total: usize,
    by_ip: HashMap<Ipv4Addr, u8>,
}
#[derive(Clone)]
pub struct Admission {
    policy: Arc<Mutex<Policy>>,
    active: Arc<Mutex<Active>>,
}
pub struct Permit {
    active: Arc<Mutex<Active>>,
    ip: Ipv4Addr,
}
#[derive(Debug, Eq, PartialEq)]
pub enum Rejection {
    Address,
    Capacity,
    Unavailable,
}

impl Admission {
    pub fn fixed(rules: Rules) -> Result<Self, &'static str> {
        rules.validate()?;
        let rules = Arc::new(rules);
        Ok(Self::new(move || Ok(rules.clone())))
    }
    pub fn new(source: impl FnMut() -> Result<Arc<Rules>, &'static str> + Send + 'static) -> Self {
        Self {
            policy: Arc::new(Mutex::new(Policy {
                source: Box::new(source),
                verified: None,
            })),
            active: Arc::default(),
        }
    }
    pub fn acquire(&self, ip: Ipv4Addr) -> Result<Permit, Rejection> {
        // Admissions stay ordered across rule changes. An existing connection
        // can always release its slot independently of a slow policy source.
        let mut policy = self.policy.lock().map_err(|_| Rejection::Unavailable)?;
        let rules = (policy.source)().map_err(|_| Rejection::Unavailable)?;
        if policy
            .verified
            .as_ref()
            .is_none_or(|known| !Arc::ptr_eq(known, &rules))
        {
            rules.validate().map_err(|_| Rejection::Unavailable)?;
            policy.verified = Some(rules.clone());
        }
        if !rules.allows(ip) {
            return Err(Rejection::Address);
        }
        let mut state = self.active.lock().map_err(|_| Rejection::Unavailable)?;
        if rules
            .max_connections
            .is_some_and(|max| state.total >= usize::from(max))
            || state.by_ip.get(&ip).copied().unwrap_or(0) >= rules.max_per_ip
        {
            return Err(Rejection::Capacity);
        }
        *state.by_ip.entry(ip).or_default() += 1;
        state.total += 1;
        Ok(Permit {
            active: self.active.clone(),
            ip,
        })
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        let mut state = self
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let count = state
            .by_ip
            .get_mut(&self.ip)
            .expect("live connection permit");
        *count -= 1;
        if *count == 0 {
            state.by_ip.remove(&self.ip);
        }
        state.total -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn releasing_a_connection_is_independent_of_policy_io() {
        let gate = Admission::fixed(Rules::default()).unwrap();
        let permit = gate.acquire(Ipv4Addr::LOCALHOST).unwrap();
        let policy = gate.policy.lock().unwrap();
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
}
