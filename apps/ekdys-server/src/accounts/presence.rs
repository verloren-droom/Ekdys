//! Short-lived, account-private presence and connection confirmation.
use ekdys_peer::account::presence::{
    Connection, ConnectionDirection, ConnectionRequest, ConnectionState, ConnectionStatus, Device,
    Listing, MAX_DEVICES, Platform,
};
use ring::{
    digest::{Context, SHA256},
    rand::{SecureRandom, SystemRandom},
};
use std::{
    sync::Weak,
    time::{Duration, Instant},
};

const MAX_TOTAL: usize = 512;
const LIFETIME: Duration = Duration::from_secs(120);

struct Entry {
    user: String,
    device: Device,
    expires: Instant,
    login: Weak<()>,
}

struct Link {
    user: String,
    inviter: String,
    recipient: String,
    id: String,
    state: ConnectionState,
    expires: Instant,
}

impl Link {
    fn direction(&self, user: &str, device: &str) -> Option<ConnectionDirection> {
        if self.user != user {
            return None;
        }
        if self.inviter == device {
            Some(ConnectionDirection::Outgoing)
        } else if self.recipient == device {
            Some(ConnectionDirection::Incoming)
        } else {
            None
        }
    }

    fn view(&self, device: Device, direction: ConnectionDirection) -> Connection {
        Connection {
            id: self.id.clone(),
            device,
            direction,
            state: self.state,
        }
    }
}

#[derive(Default)]
pub struct Directory {
    entries: Vec<Entry>,
    links: Vec<Link>,
}

impl Directory {
    pub(crate) fn remove_user(&mut self, user: &str) {
        self.entries.retain(|entry| entry.user != user);
        self.links.retain(|link| link.user != user);
    }

    pub fn update(
        &mut self,
        user: &str,
        owner: &[u8],
        platform: Option<Platform>,
        login: Weak<()>,
        now: Instant,
        login_expires: Instant,
    ) -> Listing {
        self.prune(now);
        let id = device_id(owner);
        let expires = (now + LIFETIME).min(login_expires);
        let own = self
            .entries
            .iter()
            .position(|e| e.user == user && e.device.id == id);
        let visible = match (platform, own) {
            (None, existing) => {
                if let Some(index) = existing {
                    self.entries.swap_remove(index);
                    self.links
                        .retain(|link| link.direction(user, &id).is_none());
                }
                false
            }
            (Some(p), Some(index)) => {
                let entry = &mut self.entries[index];
                entry.expires = expires;
                entry.login = login;
                entry.device.platform = p;
                true
            }
            (Some(p), None)
                if self.entries.len() < MAX_TOTAL
                    && self.entries.iter().filter(|e| e.user == user).count() < MAX_DEVICES =>
            {
                self.entries.push(Entry {
                    user: user.into(),
                    device: Device {
                        id: id.clone(),
                        platform: p,
                    },
                    expires,
                    login,
                });
                true
            }
            _ => false,
        };
        let mut devices: Vec<_> = self
            .entries
            .iter()
            .filter(|e| e.user == user && e.device.id != id)
            .map(|e| e.device.clone())
            .collect();
        devices.sort_by(|a, b| a.id.cmp(&b.id));
        Listing {
            visible,
            devices,
            connection_status: None,
        }
    }

    pub fn connection_status(
        &mut self,
        user: &str,
        owner: &[u8],
        now: Instant,
    ) -> Result<ConnectionStatus, &'static str> {
        let connection = self.connection(user, Some(owner), &ConnectionRequest::Status, now)?;
        Ok(ConnectionStatus { connection })
    }

    pub fn connection(
        &mut self,
        user: &str,
        owner: Option<&[u8]>,
        request: &ConnectionRequest,
        now: Instant,
    ) -> Result<Option<Connection>, &'static str> {
        request.validate()?;
        self.prune(now);
        let Some(id) = owner.map(device_id) else {
            return Ok(None);
        };
        if !self
            .entries
            .iter()
            .any(|e| e.user == user && e.device.id == id)
        {
            return Ok(None);
        }
        let current = self.links.iter().enumerate().find_map(|(index, link)| {
            link.direction(user, &id)
                .map(|direction| (index, direction))
        });
        if let ConnectionRequest::Invite { device } = request {
            if current.is_some() || device == &id {
                return Ok(None);
            }
            return self.invite(user, id, device, now);
        }
        let Some((index, direction)) = current else {
            return Ok(None);
        };
        let link = &mut self.links[index];
        match request {
            ConnectionRequest::Status => {}
            ConnectionRequest::Accept { id }
                if direction == ConnectionDirection::Incoming && *id == link.id =>
            {
                link.state = ConnectionState::Confirmed;
            }
            ConnectionRequest::Close { id } if *id == link.id => {
                self.links.swap_remove(index);
                return Ok(None);
            }
            _ => return Ok(None),
        }
        let peer = match direction {
            ConnectionDirection::Incoming => &link.inviter,
            ConnectionDirection::Outgoing => &link.recipient,
        };
        Ok(self.entries.iter().find_map(|entry| {
            (entry.user == user && entry.device.id == *peer)
                .then(|| link.view(entry.device.clone(), direction))
        }))
    }

    fn invite(
        &mut self,
        user: &str,
        inviter: String,
        recipient: &str,
        now: Instant,
    ) -> Result<Option<Connection>, &'static str> {
        let Some(peer) = self
            .entries
            .iter()
            .find(|e| e.user == user && e.device.id == recipient)
        else {
            return Ok(None);
        };
        if self
            .links
            .iter()
            .any(|link| link.direction(user, recipient).is_some())
        {
            return Ok(None);
        }
        let mut id = [0; 16];
        SystemRandom::new()
            .fill(&mut id)
            .map_err(|_| "account_presence_unavailable")?;
        let link = Link {
            user: user.into(),
            inviter,
            recipient: recipient.into(),
            id: ekdys_core::encoding::encode_hex(&id),
            state: ConnectionState::Pending,
            expires: now + LIFETIME,
        };
        let view = link.view(peer.device.clone(), ConnectionDirection::Outgoing);
        self.links.push(link);
        Ok(Some(view))
    }

    fn prune(&mut self, now: Instant) {
        self.links.retain(|link| link.expires > now);
        self.entries.retain(|entry| {
            let alive = entry.expires > now && entry.login.strong_count() > 0;
            if !alive {
                self.links
                    .retain(|link| link.direction(&entry.user, &entry.device.id).is_none());
            }
            alive
        });
    }
}

fn device_id(owner: &[u8]) -> String {
    let mut digest = Context::new(&SHA256);
    digest.update(b"Ekdys account online device\0\x01");
    digest.update(owner);
    ekdys_core::encoding::encode_hex(&digest.finish().as_ref()[..16])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn listing_is_private_bounded_and_expires_without_a_background_job() {
        let mut d = Directory::default();
        let now = Instant::now();
        let active = Arc::new(());
        let publish = Some(Platform::Macos);
        let expires = now + LIFETIME * 2;
        let other_login = Arc::new(());
        let update = |d: &mut Directory, user: &str, owner: &[u8], platform, now| {
            d.update(
                user,
                owner,
                platform,
                Arc::downgrade(&other_login),
                now,
                expires,
            )
        };
        assert!(
            d.update(
                "first",
                &[1; 16],
                publish,
                Arc::downgrade(&active),
                now,
                expires
            )
            .visible
        );
        assert!(
            update(&mut d, "other", &[2; 16], None, now)
                .devices
                .is_empty()
        );
        let phone = update(&mut d, "first", &[2; 16], Some(Platform::Android), now);
        assert_eq!(phone.devices.len(), 1);
        assert_eq!(phone.devices[0].platform, Platform::Macos);
        let reference = ekdys_core::encoding::parse_hex::<16>(&phone.devices[0].id).unwrap();
        assert_eq!(
            update(&mut d, "first", &reference, None, now).devices.len(),
            2
        );
        drop(active);
        assert!(
            update(&mut d, "first", &[2; 16], None, now)
                .devices
                .is_empty()
        );
        for i in 0..MAX_DEVICES {
            assert!(update(&mut d, "first", &[i as u8; 16], publish, now).visible);
        }
        assert!(!update(&mut d, "first", &[22; 16], publish, now).visible);
        assert!(
            update(&mut d, "first", &[22; 16], None, now + LIFETIME)
                .devices
                .is_empty()
        );
    }

    #[test]
    fn confirmations_expire_without_refresh_and_require_two_current_logins() {
        let mut directory = Directory::default();
        let now = Instant::now();
        let login = Arc::new(());
        let other_login = Arc::new(());
        let owner = [1; 16];
        let peer = [2; 16];
        let outsider = [3; 16];
        let publish = |directory: &mut Directory, user: &str, owner: &[u8], login, now| {
            assert!(
                directory
                    .update(
                        user,
                        owner,
                        Some(Platform::Macos),
                        login,
                        now,
                        now + LIFETIME * 2,
                    )
                    .visible
            );
        };
        publish(&mut directory, "first", &owner, Arc::downgrade(&login), now);
        publish(
            &mut directory,
            "first",
            &peer,
            Arc::downgrade(&other_login),
            now,
        );
        publish(
            &mut directory,
            "other",
            &outsider,
            Arc::downgrade(&login),
            now,
        );
        let invite = |device: &[u8]| ConnectionRequest::Invite {
            device: device_id(device),
        };
        assert_eq!(
            directory
                .connection("first", Some(&owner), &invite(&outsider), now)
                .unwrap(),
            None
        );
        assert_eq!(
            directory
                .connection("first", Some(&owner), &invite(&owner), now)
                .unwrap(),
            None
        );
        let first = directory
            .connection("first", Some(&owner), &invite(&peer), now)
            .unwrap()
            .unwrap();
        let accept = ConnectionRequest::Accept { id: first.id };
        let refresh = now + LIFETIME / 2;
        for (device, active) in [(&owner, &login), (&peer, &other_login)] {
            publish(
                &mut directory,
                "first",
                device,
                Arc::downgrade(active),
                refresh,
            );
        }
        assert_eq!(
            directory
                .connection("first", Some(&peer), &accept, refresh)
                .unwrap()
                .unwrap()
                .state,
            ConnectionState::Confirmed
        );
        let expiration = now + LIFETIME;
        assert_eq!(
            directory
                .connection("first", Some(&peer), &accept, expiration)
                .unwrap(),
            None
        );
        let second = directory
            .connection("first", Some(&owner), &invite(&peer), expiration)
            .unwrap()
            .unwrap();
        assert_eq!(
            directory
                .connection("first", Some(&peer), &accept, expiration)
                .unwrap(),
            None
        );
        assert_eq!(
            directory
                .connection(
                    "first",
                    Some(&owner),
                    &ConnectionRequest::Status,
                    expiration
                )
                .unwrap(),
            Some(second)
        );
        drop(other_login);
        publish(
            &mut directory,
            "first",
            &peer,
            Arc::downgrade(&login),
            expiration,
        );
        assert_eq!(
            directory
                .connection(
                    "first",
                    Some(&owner),
                    &ConnectionRequest::Status,
                    expiration
                )
                .unwrap(),
            None
        );
    }
}
