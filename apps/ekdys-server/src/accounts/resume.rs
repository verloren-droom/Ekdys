use ekdys_peer::account::presence::{
    Connection, ConnectionRequest, Listing, MAX_DEVICES, Platform,
};
use ring::digest::{SHA256, digest};
use std::time::Instant;
use subtle::ConstantTimeEq;

pub(super) struct Ticket {
    hash: [u8; 32],
    pub(super) expires: Instant,
}

impl Ticket {
    pub(super) fn new(key: &[u8; 32], expires: Instant) -> Self {
        Self {
            hash: hash(key),
            expires,
        }
    }

    pub(super) fn matches(&self, key: &[u8; 32]) -> bool {
        Instant::now() < self.expires && bool::from(self.hash.ct_eq(&hash(key)))
    }
}

fn hash(key: &[u8; 32]) -> [u8; 32] {
    digest(&SHA256, key).as_ref().try_into().expect("SHA-256")
}

struct AdministratorTickets {
    management: Ticket,
    participant: Ticket,
    lifetime: std::sync::Arc<()>,
}

#[derive(Default)]
pub(super) struct AdministratorLogins {
    tickets: Vec<AdministratorTickets>,
    presence: super::presence::Directory,
}

impl AdministratorLogins {
    pub fn expire(&mut self) {
        self.tickets
            .retain(|entry| entry.management.expires > Instant::now());
    }

    pub fn remember(&mut self, key: &[u8; 32], expires: Instant) {
        self.revoke(key);
        if self.tickets.len() == MAX_DEVICES {
            self.tickets.remove(0);
        }
        self.tickets.push(AdministratorTickets {
            management: Ticket::new(key, expires),
            participant: Ticket::new(
                &ekdys_peer::account::management::participant_key(key),
                expires,
            ),
            lifetime: std::sync::Arc::new(()),
        });
    }

    pub fn revoke(&mut self, key: &[u8; 32]) {
        self.tickets.retain(|entry| !entry.management.matches(key));
    }

    pub fn authenticate(
        &self,
        key: &[u8; 32],
        allow_participant: bool,
    ) -> Result<(Instant, bool), &'static str> {
        self.tickets
            .iter()
            .find_map(|entry| {
                if entry.management.matches(key) {
                    Some((entry.management.expires, false))
                } else if allow_participant && entry.participant.matches(key) {
                    Some((entry.participant.expires, true))
                } else {
                    None
                }
            })
            .ok_or("account_unauthorized")
    }

    pub fn presence(
        &mut self,
        user: &str,
        key: &[u8; 32],
        platform: Option<Platform>,
        connection_status: bool,
    ) -> Result<Listing, &'static str> {
        let session = Self::participant(&self.tickets, key)?;
        let now = Instant::now();
        let mut listing = self.presence.update(
            user,
            key,
            platform,
            std::sync::Arc::downgrade(&session.lifetime),
            now,
            session.participant.expires,
        );
        if connection_status {
            listing.connection_status = Some(self.presence.connection_status(user, key, now)?);
        }
        Ok(listing)
    }

    pub fn connection(
        &mut self,
        user: &str,
        key: &[u8; 32],
        request: &ConnectionRequest,
    ) -> Result<Option<Connection>, &'static str> {
        Self::participant(&self.tickets, key)?;
        self.presence
            .connection(user, Some(key), request, Instant::now())
    }

    fn participant<'a>(
        tickets: &'a [AdministratorTickets],
        key: &[u8; 32],
    ) -> Result<&'a AdministratorTickets, &'static str> {
        tickets
            .iter()
            .find(|entry| entry.participant.matches(key))
            .ok_or("account_unauthorized")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ekdys_peer::account::management::participant_key;
    #[test]
    fn logging_out_one_device_retires_both_its_roles_and_its_directory_entry() {
        let mut users = AdministratorLogins::default();
        let expires = Instant::now() + std::time::Duration::from_secs(60);
        let (first, other) = ([1; 32], [2; 32]);
        for key in [&first, &other] {
            users.remember(key, expires)
        }
        let peer = participant_key(&first);
        let other_peer = participant_key(&other);
        assert!(users.authenticate(&peer, false).is_err());
        assert_eq!(users.authenticate(&peer, true).unwrap(), (expires, true));
        assert!(
            users
                .presence("owner", &first, Some(Platform::Macos), true)
                .is_err()
        );
        assert!(
            users
                .presence("owner", &peer, Some(Platform::Macos), false)
                .unwrap()
                .visible
        );
        let listing = users
            .presence("owner", &other_peer, Some(Platform::Android), false)
            .unwrap();
        assert_eq!(listing.devices.len(), 1);
        assert!(listing.connection_status.is_none());
        let request = ConnectionRequest::Invite {
            device: listing.devices[0].id.clone(),
        };
        assert_eq!(
            users.connection("owner", &other, &request),
            Err("account_unauthorized")
        );
        let invitation = users
            .connection("owner", &other_peer, &request)
            .unwrap()
            .unwrap();
        let combined = users
            .presence("owner", &other_peer, Some(Platform::Android), true)
            .unwrap();
        assert_eq!(
            combined.connection_status.unwrap().connection.as_ref(),
            Some(&invitation)
        );
        let accept = ConnectionRequest::Accept { id: invitation.id };
        assert!(users.connection("owner", &peer, &accept).unwrap().is_some());
        users.revoke(&first);
        assert!(users.authenticate(&peer, true).is_err());
        assert!(users.authenticate(&first, true).is_err());
        assert_eq!(users.authenticate(&other, false).unwrap(), (expires, false));
        assert_eq!(
            users
                .connection("owner", &other_peer, &ConnectionRequest::Status)
                .unwrap(),
            None
        );
        let combined = users.presence("owner", &other_peer, None, true).unwrap();
        assert!(combined.devices.is_empty());
        assert!(combined.connection_status.unwrap().connection.is_none());
    }
}
