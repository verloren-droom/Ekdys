//! Limits inbound IPv4 sockets before TLS. A permit follows the accepted connection.
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    net::Ipv4Addr,
    sync::{Arc, Mutex},
};

pub const DEFAULT_CONNECTION_LIMIT: u32 = 8;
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
    pub max_connections: Option<u32>,
    pub max_per_ip: u32,
}
impl Default for Rules {
    fn default() -> Self {
        Self {
            allow: Vec::new(),
            deny: Vec::new(),
            max_connections: Some(DEFAULT_CONNECTION_LIMIT),
            max_per_ip: DEFAULT_CONNECTION_LIMIT,
        }
    }
}
impl Rules {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.max_per_ip == 0
            || self
                .max_connections
                .is_some_and(|total| total < self.max_per_ip)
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
enum Policy {
    Fixed(Rules),
    Live(Mutex<LivePolicy>),
}
struct LivePolicy {
    source: Box<Source>,
    verified: Option<Arc<Rules>>,
}
#[derive(Default)]
struct Active {
    total: usize,
    by_ip: HashMap<Ipv4Addr, u32>,
}
#[derive(Clone)]
pub struct Admission {
    policy: Arc<Policy>,
    active: Arc<Mutex<Active>>,
}
#[must_use = "the connection owns its permit through socket shutdown"]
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
        Ok(Self {
            policy: Arc::new(Policy::Fixed(rules)),
            active: Arc::default(),
        })
    }
    pub fn new(source: impl FnMut() -> Result<Arc<Rules>, &'static str> + Send + 'static) -> Self {
        Self {
            policy: Arc::new(Policy::Live(Mutex::new(LivePolicy {
                source: Box::new(source),
                verified: None,
            }))),
            active: Arc::default(),
        }
    }
    pub fn acquire(&self, ip: Ipv4Addr) -> Result<Permit, Rejection> {
        // Admissions stay ordered across rule changes. An existing connection
        // can always release its slot independently of a slow policy source.
        let source = match self.policy.as_ref() {
            Policy::Fixed(rules) => return self.reserve(ip, rules),
            Policy::Live(source) => source,
        };
        let mut policy = source.lock().map_err(|_| Rejection::Unavailable)?;
        let rules = (policy.source)().map_err(|_| Rejection::Unavailable)?;
        if policy
            .verified
            .as_ref()
            .is_none_or(|known| !Arc::ptr_eq(known, &rules))
        {
            rules.validate().map_err(|_| Rejection::Unavailable)?;
            policy.verified = Some(rules.clone());
        }
        self.reserve(ip, &rules)
    }

    fn reserve(&self, ip: Ipv4Addr, rules: &Rules) -> Result<Permit, Rejection> {
        if !rules.allows(ip) {
            return Err(Rejection::Address);
        }
        let mut state = self.active.lock().map_err(|_| Rejection::Unavailable)?;
        if rules
            .max_connections
            .is_some_and(|max| state.total >= max as usize)
        {
            return Err(Rejection::Capacity);
        }
        let count = state.by_ip.entry(ip).or_default();
        if *count >= rules.max_per_ip {
            return Err(Rejection::Capacity);
        }
        *count += 1;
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
mod tests;
