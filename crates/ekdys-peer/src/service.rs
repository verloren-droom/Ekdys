//! Bounded pre-dispatch admission. No remote failure can replay domain work.
use crate::{Connection, Control, Listener, Pairing, PasswordServer, ServerConnection, tls};
use nix::{
    errno::Errno,
    poll::{PollFd, PollFlags, PollTimeout, poll},
};
use std::{
    cell::Cell,
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, TcpStream},
    os::fd::AsFd,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const IO_QUANTUM: usize = 16_384;

/// One independently selected certificate and actual IPv4 source. This admits
/// transport only; the account owner still authenticates every domain action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientAdmission {
    pub source: Ipv4Addr,
    pub sha256: [u8; 32],
}
impl ClientAdmission {
    pub fn new(source: Ipv4Addr, sha256: [u8; 32]) -> Result<Self, &'static str> {
        if source.is_unspecified() || source.is_multicast() || source.is_broadcast() {
            return Err("peer_source_invalid");
        }
        if sha256 == [0; 32] {
            return Err("peer_identity_rejected");
        }
        Ok(Self { source, sha256 })
    }
}

/// Observations only; these counts never grant admission or domain authority.
#[derive(Clone, Copy, Default)]
pub struct AdmissionStats {
    pub accepted: usize,
    pub dispatched: usize,
    pub rejected: usize,
    pub policy_rejected: usize,
    pub pending: usize,
    pub pending_peak: usize,
}

/// One explicitly approved service. The original parent deadline never moves.
pub struct Service<'a> {
    control: Control<'a>,
    listener: Option<Listener>,
    transport: Transport,
    pending: Vec<Pending>,
    stats: AdmissionStats,
    accepted_limit: usize,
    admission_window: Option<ManagementAdmission>,
    conversation_wakeup: Option<Instant>,
    source: Option<std::net::Ipv4Addr>,
    clients: Vec<ClientAdmission>,
}
struct ManagementAdmission {
    started: Instant,
    charged: usize,
    failures: usize,
}

impl ManagementAdmission {
    const WINDOW: Duration = Duration::from_secs(60);
    const MAX_FAILURES: usize = 32;

    fn new(started: Instant) -> Self {
        Self {
            started,
            charged: 0,
            failures: 0,
        }
    }

    fn refresh(&mut self, now: Instant, pending: usize) {
        if now.duration_since(self.started) >= Self::WINDOW {
            *self = Self {
                charged: pending,
                ..Self::new(now)
            };
        }
    }

    fn available(&self, limit: usize) -> bool {
        self.charged < limit && self.failures < Self::MAX_FAILURES
    }
}
enum Transport {
    Mutual(Box<Pairing>),
    ServerOnly(PasswordServer, &'static str),
}
impl Transport {
    fn pin(&self) -> [u8; 32] {
        match self {
            Self::Mutual(pairing) => pairing.reference.sha256,
            Self::ServerOnly(_, _) => [0; 32],
        }
    }
}
struct Pending {
    _permit: Option<crate::admission::Permit>,
    socket: Option<TcpStream>,
    connection: Option<Connection>,
    accepted: Instant,
    deadline: Instant,
    client: ClientAdmission,
}
impl Pending {
    fn close(&mut self) -> Result<(), &'static str> {
        let result = self.socket.take().map_or(Ok(()), |socket| close(&socket));
        self.connection.take();
        result
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

impl<'a> Service<'a> {
    pub const MAX_PENDING: usize = 4;
    pub const MAX_ACCEPTED: usize = 64;
    pub const MAX_DEPLOYMENT_ACCEPTED: usize = 4096;
    pub const MAX_LOCAL_CURRENT_ACCEPTED: usize = 32768;
    pub const CONNECTION_TIMEOUT: Duration = Duration::from_secs(3);
    pub fn new(listener: Listener, pairing: Pairing, control: &Control<'a>) -> Self {
        Self::with_transport(listener, Transport::Mutual(Box::new(pairing)), control)
    }
    fn with_transport(listener: Listener, transport: Transport, control: &Control<'a>) -> Self {
        Self {
            control: control.with_limit(crate::MAX_PAYLOAD_BYTES),
            listener: Some(listener),
            transport,
            pending: Vec::with_capacity(Self::MAX_PENDING),
            stats: AdmissionStats::default(),
            accepted_limit: Self::MAX_ACCEPTED,
            admission_window: None,
            conversation_wakeup: None,
            source: None,
            clients: Vec::new(),
        }
    }
    /// Finite server lifetime, separate from each authenticated request. This
    /// does not extend a caller's Control or renew any existing connection.
    pub fn supervised(
        listener: Listener,
        pairing: Pairing,
        deadline: Instant,
        cancelled: &'a dyn Fn() -> bool,
    ) -> Result<Self, &'static str> {
        let control = Self::parent_control(deadline, cancelled, 900)?;
        Ok(Self::new(listener, pairing, &control))
    }
    fn parent_control(
        deadline: Instant,
        cancelled: &'a dyn Fn() -> bool,
        seconds: u64,
    ) -> Result<Control<'a>, &'static str> {
        let now = Instant::now();
        if deadline <= now || deadline.duration_since(now) > Duration::from_secs(seconds) {
            return Err("peer_service_deadline_invalid");
        }
        let control = Control {
            deadline,
            cancelled,
            receive_limit: crate::MAX_PAYLOAD_BYTES,
            before_release: None,
            traffic: None,
            live: None,
            idle_wakeup: None,
        };
        control.check()?;
        Ok(control)
    }
    pub fn supervised_management_password(
        listener: Listener,
        server: PasswordServer,
        deadline: Instant,
        cancelled: &'a dyn Fn() -> bool,
        accepted: usize,
    ) -> Result<Self, &'static str> {
        if !(1..=Self::MAX_DEPLOYMENT_ACCEPTED).contains(&accepted) {
            return Err("peer_admission_limit_invalid");
        }
        let local = listener.local_addr()?;
        crate::password_transport::validate_private(local)?;
        if !((local.ip().is_loopback() && server.source.is_loopback())
            || *local.ip() == server.source)
        {
            return Err("peer_address_invalid");
        }
        let control = Self::parent_control(deadline, cancelled, 3600)?;
        let source = server.source;
        let mut service = Self::with_transport(
            listener,
            Transport::ServerOnly(server, crate::account::management::PASSWORD_SCOPE),
            &control,
        );
        service.source = Some(source);
        service.admission_window = Some(ManagementAdmission::new(Instant::now()));
        service.accepted_limit = accepted;
        Ok(service)
    }

    pub fn supervised_registration(
        listener: Listener,
        server: PasswordServer,
        deadline: Instant,
        cancelled: &'a dyn Fn() -> bool,
        accepted: usize,
    ) -> Result<Self, &'static str> {
        crate::password_transport::validate_private(listener.local_addr()?)?;
        if !(1..=Self::MAX_DEPLOYMENT_ACCEPTED).contains(&accepted) {
            return Err("peer_admission_limit_invalid");
        }
        let control = Self::parent_control(deadline, cancelled, 1800)?;
        let mut service = Self::with_transport(
            listener,
            Transport::ServerOnly(server, crate::account::email::REGISTRATION_SCOPE),
            &control,
        );
        service.accepted_limit = accepted;
        Ok(service)
    }
    /// Explicit deployment service budget. The original 64-connection command
    /// mode stays unchanged; TLS memory and per-request deadlines are identical.
    pub fn deployment(
        listener: Listener,
        pairing: Pairing,
        deadline: Instant,
        cancelled: &'a dyn Fn() -> bool,
        accepted: usize,
    ) -> Result<Self, &'static str> {
        let local_current =
            pairing.has_scope(crate::current::SCOPE) && listener.local_addr()?.ip().is_loopback();
        let (budget, limit) = if local_current {
            (Self::MAX_LOCAL_CURRENT_ACCEPTED, 3600)
        } else {
            (Self::MAX_DEPLOYMENT_ACCEPTED, 900)
        };
        if !(1..=budget).contains(&accepted) {
            return Err("peer_admission_limit_invalid");
        }
        let control = Self::parent_control(deadline, cancelled, limit)?;
        let mut service = Self::new(listener, pairing, &control);
        service.accepted_limit = accepted;
        Ok(service)
    }
    /// Idle waiting consumes only the service lifetime; the connection keeps
    /// at most 3 seconds for TLS and 15 seconds total from its original accept.
    pub fn respond_next(
        &mut self,
        limit: usize,
        response: impl FnOnce(&[u8], &Control<'_>) -> Result<Zeroizing<Vec<u8>>, &'static str>,
    ) -> Result<(), &'static str> {
        let control = self.control.with_limit(limit);
        self.respond_inner(
            &control,
            crate::EXCHANGE_TIMEOUT,
            None,
            |bytes, network, _| response(bytes, network),
        )
    }
    /// One step of a workflow. Its deadline and initiating client are borrowed
    /// for this call; neither can renew the service or an accepted connection.
    pub fn respond_admitted(
        &mut self,
        limit: usize,
        deadline: Instant,
        client: Option<ClientAdmission>,
        response: impl FnOnce(
            &[u8],
            &Control<'_>,
            ClientAdmission,
        ) -> Result<Zeroizing<Vec<u8>>, &'static str>,
    ) -> Result<(), &'static str> {
        if !self.has_source_restriction() {
            return Err("peer_admission_required");
        }
        let control = self.control.with_limit(limit).with_deadline(deadline);
        self.respond_inner(&control, crate::EXCHANGE_TIMEOUT, client, response)
    }
    /// Wake an idle supervisor without shortening an already admitted request.
    pub fn set_conversation_wakeup(&mut self, when: Option<Instant>) {
        self.conversation_wakeup = when.filter(|time| *time < self.control.deadline);
    }
    /// Admit one bounded authenticated conversation using the same listener pool.
    /// A failure after domain entry is returned without another dispatch.
    pub fn converse_next<T>(
        &mut self,
        limit: usize,
        operation: impl FnOnce(
            &mut crate::Conversation<'_, '_>,
            &Control<'_>,
        ) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        let control = self.control.with_limit(limit);
        let mut operation = Some(operation);
        loop {
            control.check_release()?;
            let admission = control
                .with_limit(limit)
                .with_deadline(self.conversation_wakeup.unwrap_or(control.deadline));
            let mut pending = match self.authenticate(&admission, None) {
                Err("peer_deadline_exceeded")
                    if self
                        .conversation_wakeup
                        .is_some_and(|when| Instant::now() >= when) =>
                {
                    return Err("peer_service_wakeup");
                }
                result => result?,
            };
            let network = control
                .with_limit(limit)
                .with_deadline(pending.accepted + crate::EXCHANGE_TIMEOUT);
            let socket = pending.socket.take().expect("admitted socket");
            let connection = pending.connection.take().expect("admitted TLS");
            let mut entered = false;
            let dispatch = |conversation: &mut crate::Conversation<'_, '_>| {
                entered = true;
                operation.take().ok_or("peer_protocol_rejected")?(conversation, &network)
            };
            let result = match &self.transport {
                Transport::Mutual(pairing) => {
                    let mut pairing = pairing.fresh();
                    pairing.reference.sha256 = pending.client.sha256;
                    pairing.conversation(socket, connection, &network, dispatch)
                }
                Transport::ServerOnly(_, scope) => {
                    let preface = crate::scope_preface(scope)?;
                    crate::conversation::run(
                        socket,
                        connection,
                        &network,
                        |stream| {
                            stream.authenticate_server_only()?;
                            crate::exchange_preface(stream, &network, &preface)
                        },
                        dispatch,
                    )
                }
            };
            if entered {
                self.stats.dispatched += 1;
                return result;
            }
            self.stats.rejected += 1;
            control.check_release()?;
            match result {
                Err(
                    "peer_tls_rejected"
                    | "peer_identity_rejected"
                    | "peer_transport_failed"
                    | "peer_protocol_rejected"
                    | "peer_scope_mismatch"
                    | "peer_payload_too_large"
                    | "peer_deadline_exceeded",
                ) => (),
                Err(error) => return Err(error),
                Ok(_) => return Err("peer_protocol_rejected"),
            }
        }
    }
    pub fn has_scope(&self, scope: &str) -> bool {
        match &self.transport {
            Transport::Mutual(pairing) => pairing.has_scope(scope),
            Transport::ServerOnly(_, selected) => scope == *selected,
        }
    }
    /// Exact socket origin selected by the supervisor, before TLS allocation.
    /// This is an additional gate; it never replaces the pinned mTLS identity.
    pub fn restrict_source(mut self, source: std::net::Ipv4Addr) -> Result<Self, &'static str> {
        ClientAdmission::new(source, self.transport.pin())?;
        if self.stats.accepted != 0 || !self.clients.is_empty() {
            return Err("peer_admission_started");
        }
        self.source = Some(source);
        Ok(self)
    }
    pub fn has_source_restriction(&self) -> bool {
        self.source.is_some() || !self.clients.is_empty() || self.registration_transport().is_some()
    }

    fn registration_transport(&self) -> Option<&PasswordServer> {
        match &self.transport {
            Transport::ServerOnly(server, crate::account::email::REGISTRATION_SCOPE) => {
                Some(server)
            }
            _ => None,
        }
    }
    /// Install the bounded independent allowlist before the first accept.
    pub fn admit_clients(mut self, clients: Vec<ClientAdmission>) -> Result<Self, &'static str> {
        if !matches!(self.transport, Transport::Mutual(_)) {
            return Err("peer_admission_required");
        }
        if clients.is_empty() || clients.len() > 32 {
            return Err("peer_admission_limit_invalid");
        }
        if self.stats.accepted != 0 || self.source.is_some() || !self.clients.is_empty() {
            return Err("peer_admission_started");
        }
        for (index, client) in clients.iter().enumerate() {
            ClientAdmission::new(client.source, client.sha256)?;
            if clients[..index].contains(client) {
                return Err("peer_admission_duplicate");
            }
        }
        self.clients = clients;
        Ok(self)
    }
    pub fn stats(&self) -> AdmissionStats {
        let mut stats = self.stats;
        stats.pending = self.pending.len();
        stats
    }
    /// Reject only failures before callback entry. Once dispatched, all errors
    /// return to the domain owner and no further connection is tried.
    pub fn respond(
        &mut self,
        control: &Control<'_>,
        response: impl FnOnce(&[u8]) -> Result<Zeroizing<Vec<u8>>, &'static str>,
    ) -> Result<(), &'static str> {
        self.respond_inner(control, Self::CONNECTION_TIMEOUT, None, |request, _, _| {
            response(request)
        })
    }
    fn respond_inner(
        &mut self,
        control: &Control<'_>,
        connection_limit: Duration,
        client: Option<ClientAdmission>,
        response: impl FnOnce(
            &[u8],
            &Control<'_>,
            ClientAdmission,
        ) -> Result<Zeroizing<Vec<u8>>, &'static str>,
    ) -> Result<(), &'static str> {
        let base = self.control.with_limit(crate::MAX_PAYLOAD_BYTES);
        // Preserve both original cancellation sources. A transient local guard
        // failure must remain fatal even if a later observation would succeed.
        let cancelled = || (base.cancelled)() || (control.cancelled)();
        let denied = Cell::new(None);
        let release = || {
            if let Some(error) = denied.get() {
                return Err(error);
            }
            let result = base.check_release().and_then(|()| control.check_release());
            if let Err(error) = result {
                denied.set(Some(error));
            }
            result
        };
        let bounded = control
            .with_limit(base.receive_limit)
            .with_deadline(base.deadline);
        let bounded = bounded.with_cancelled(&cancelled);
        let control = &bounded.with_release(&release);
        let mut response = Some(response);
        control.check_release()?;
        loop {
            control.check()?;
            let mut pending = self.authenticate(control, client)?;
            let network = control
                .with_limit(crate::MAX_PAYLOAD_BYTES)
                .with_deadline(pending.accepted + connection_limit);
            let socket = pending.socket.take().expect("admitted socket");
            let connection = pending.connection.take().expect("admitted TLS");
            let mut entered = false;
            let mut once = |request: &[u8]| {
                entered = true;
                response.take().ok_or("peer_protocol_rejected")?(request, &network, pending.client)
            };
            let result = match &self.transport {
                Transport::Mutual(pairing) => {
                    let mut pairing = pairing.fresh();
                    pairing.reference.sha256 = pending.client.sha256;
                    pairing
                        .exchange(socket, connection, false, &[], &network, Some(&mut once))
                        .map(|_| ())
                }
                Transport::ServerOnly(_, scope)
                    if *scope == crate::account::email::REGISTRATION_SCOPE =>
                {
                    let preface = crate::scope_preface(scope)?;
                    crate::conversation::run(
                        socket,
                        connection,
                        &network,
                        |stream| {
                            stream.authenticate_server_only()?;
                            crate::exchange_preface(stream, &network, &preface)
                        },
                        |conversation| {
                            let request = conversation.receive()?;
                            let reply = once(&request).map_err(|_| "peer_exchange_unknown")?;
                            conversation
                                .send(&reply)
                                .map_err(|_| "peer_exchange_unknown")
                        },
                    )
                }
                Transport::ServerOnly(_, _) => return Err("peer_scope_mismatch"),
            };
            if entered {
                self.stats.dispatched += 1;
                return result.map(|_| ());
            }
            self.stats.rejected += 1;
            // Loss of local authority or cleanup failure is never ordinary
            // rejected remote traffic. No callback has run on this connection.
            control.check()?;
            if let Some(error) = denied.get() {
                return Err(error);
            }
            match result {
                Err(
                    "peer_tls_rejected"
                    | "peer_identity_rejected"
                    | "peer_transport_failed"
                    | "peer_protocol_rejected"
                    | "peer_scope_mismatch"
                    | "peer_payload_too_large"
                    | "peer_deadline_exceeded",
                ) => (),
                Err(error) => return Err(error),
                Ok(_) => return Err("peer_protocol_rejected"),
            }
        }
    }
    fn reject(&mut self, index: usize) -> Result<(), &'static str> {
        let mut pending = self.pending.remove(index);
        self.stats.rejected += 1;
        pending.close()
    }
    /// Only the account owner can confirm that this exchange passed its credential checks.
    pub fn finish_management_admission(
        &mut self,
        authenticated: bool,
        failed: bool,
    ) -> Result<(), &'static str> {
        let window = self
            .admission_window
            .as_mut()
            .ok_or("peer_admission_limit_invalid")?;
        if authenticated {
            window.charged = window.charged.saturating_sub(1);
        } else if failed {
            window.failures += 1;
            if window.failures >= ManagementAdmission::MAX_FAILURES {
                while !self.pending.is_empty() {
                    self.reject(self.pending.len() - 1)?;
                }
            }
        }
        Ok(())
    }

    fn admission_available(&self) -> bool {
        self.admission_window.as_ref().map_or_else(
            || {
                self.stats
                    .accepted
                    .saturating_sub(self.stats.policy_rejected)
                    < self.accepted_limit
            },
            |window| window.available(self.accepted_limit),
        )
    }

    fn authenticate(
        &mut self,
        control: &Control<'_>,
        selected: Option<ClientAdmission>,
    ) -> Result<Pending, &'static str> {
        loop {
            control.check()?;
            if let Some(window) = &mut self.admission_window {
                window.refresh(Instant::now(), self.pending.len());
            }
            let listener = self.listener.as_ref().ok_or("peer_service_closed")?;
            // Bound accepts per service and pending TLS memory. A full pool
            // waits on those sockets/expiry, without accepting and busy-dropping.
            for _ in 0..Self::MAX_PENDING {
                if self.pending.len() >= Self::MAX_PENDING || !self.admission_available() {
                    break;
                }
                match listener.0.accept() {
                    Ok((socket, address)) => {
                        self.stats.accepted = self.stats.accepted.saturating_add(1);
                        let Ok(permit) = listener.permit(address.ip()) else {
                            self.stats.policy_rejected =
                                self.stats.policy_rejected.saturating_add(1);
                            self.stats.rejected = self.stats.rejected.saturating_add(1);
                            close(&socket)?;
                            continue;
                        };
                        if let Some(window) = &mut self.admission_window {
                            window.charged += 1;
                        }
                        let std::net::IpAddr::V4(source) = address.ip() else {
                            self.stats.rejected += 1;
                            close(&socket)?;
                            continue;
                        };
                        if self
                            .source
                            .is_some_and(|source| address.ip() != std::net::IpAddr::V4(source))
                            || self
                                .registration_transport()
                                .is_some_and(|server| !server.admits_source(address.ip()))
                            || !self.clients.is_empty()
                                && !self.clients.iter().any(|client| client.source == source)
                            || selected.is_some_and(|client| client.source != source)
                        {
                            self.stats.rejected += 1;
                            close(&socket)?;
                            continue;
                        }
                        if socket
                            .set_nonblocking(true)
                            .and_then(|()| socket.set_nodelay(true))
                            .is_err()
                        {
                            self.stats.rejected += 1;
                            close(&socket)?;
                            return Err("peer_transport_failed");
                        }
                        let configuration = match &self.transport {
                            Transport::Mutual(pairing) => pairing.server.clone(),
                            Transport::ServerOnly(server, _) => server.config.clone(),
                        };
                        let connection = match ServerConnection::new(configuration) {
                            Ok(mut connection) => {
                                connection.set_buffer_limit(Some(IO_QUANTUM));
                                Connection::Server(connection)
                            }
                            Err(_) => {
                                self.stats.rejected += 1;
                                close(&socket)?;
                                return Err("peer_tls_unavailable");
                            }
                        };
                        let accepted = Instant::now();
                        self.pending.push(Pending {
                            _permit: permit,
                            socket: Some(socket),
                            connection: Some(connection),
                            accepted,
                            deadline: (accepted + Self::CONNECTION_TIMEOUT).min(control.deadline),
                            client: ClientAdmission {
                                source,
                                sha256: self.transport.pin(),
                            },
                        });
                        self.stats.pending_peak = self.stats.pending_peak.max(self.pending.len());
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                        control.check()?;
                    }
                    Err(_) => return Err("peer_accept_failed"),
                }
            }
            let mut index = 0;
            while index < self.pending.len() {
                control.check()?;
                let pending = &mut self.pending[index];
                if Instant::now() >= pending.deadline {
                    self.reject(index)?;
                    continue;
                }
                let connection = pending.connection.as_mut().expect("pending TLS");
                let socket = pending.socket.as_mut().expect("pending socket");
                let mut quantum = Quantum {
                    socket,
                    read: IO_QUANTUM,
                    write: IO_QUANTUM,
                };
                // complete_io loops until handshake progress/WouldBlock. Its
                // accumulated progress can hide a depleted synthetic quantum;
                // use one bounded write/read turn so cancellation always wins
                // back control, including large/fragmented handshakes.
                let progressed = (|| {
                    if connection.wants_write() {
                        connection.write_tls(&mut quantum)?;
                    }
                    if connection.wants_read() {
                        if connection.read_tls(&mut quantum)? == 0 {
                            return Err(io::ErrorKind::UnexpectedEof.into());
                        }
                        if let Err(error) = connection.process_new_packets() {
                            let _ = connection.write_tls(&mut quantum);
                            return Err(io::Error::other(error));
                        }
                    }
                    Ok(())
                })();
                if progressed.is_err_and(|e: io::Error| {
                    !matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    )
                }) {
                    self.reject(index)?;
                    continue;
                }
                if !connection.is_handshaking() {
                    let admitted = if self.clients.is_empty() {
                        (matches!(self.transport, Transport::ServerOnly(_, _))
                            || tls::verify(connection, &pending.client.sha256).is_ok())
                        .then_some(pending.client)
                    } else {
                        self.clients.iter().copied().find(|client| {
                            client.source == pending.client.source
                                && tls::verify(connection, &client.sha256).is_ok()
                        })
                    };
                    let Some(client) = admitted
                        .filter(|client| selected.is_none_or(|selected| selected == *client))
                    else {
                        self.reject(index)?;
                        continue;
                    };
                    pending.client = client;
                    return Ok(self.pending.remove(index));
                }
                index += 1;
            }
            if self.admission_window.is_none()
                && self.pending.is_empty()
                && !self.admission_available()
            {
                return Err("peer_admission_exhausted");
            }
            self.wait(control)?;
        }
    }
    fn wait(&self, control: &Control<'_>) -> Result<(), &'static str> {
        control.check()?;
        let mut descriptors = Vec::with_capacity(Self::MAX_PENDING + 1);
        if self.pending.len() < Self::MAX_PENDING && self.admission_available() {
            let listener = self.listener.as_ref().ok_or("peer_service_closed")?;
            descriptors.push(PollFd::new(listener.0.as_fd(), PollFlags::POLLIN));
        }
        let mut deadline = control.deadline;
        for pending in &self.pending {
            deadline = deadline.min(pending.deadline);
            let connection = pending.connection.as_ref().expect("pending TLS");
            let events = PollFlags::POLLIN
                | if connection.wants_write() {
                    PollFlags::POLLOUT
                } else {
                    PollFlags::empty()
                };
            descriptors.push(PollFd::new(
                pending.socket.as_ref().expect("pending socket").as_fd(),
                events,
            ));
        }
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(25));
        let timeout = PollTimeout::try_from(remaining.as_millis().max(1))
            .map_err(|_| "peer_listen_failed")?;
        let result = poll(&mut descriptors, timeout);
        control.check()?;
        if descriptors
            .iter()
            .any(|p| p.revents().is_some_and(|f| f.contains(PollFlags::POLLNVAL)))
        {
            return Err("peer_listen_failed");
        }
        match result {
            Ok(_) | Err(Errno::EINTR) => Ok(()),
            Err(_) => Err("peer_listen_failed"),
        }
    }
    /// Explicitly release every pending socket and listener. Inspect stats after
    /// closing to reconcile all accepts, including unused handshakes.
    pub fn close(&mut self) -> Result<(), &'static str> {
        self.listener.take();
        let mut failed = false;
        for mut pending in self.pending.drain(..) {
            self.stats.rejected += 1;
            failed |= pending.close().is_err();
        }
        if failed {
            Err("peer_cleanup_failed")
        } else {
            Ok(())
        }
    }
}
impl Drop for Service<'_> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
fn close(socket: &TcpStream) -> Result<(), &'static str> {
    match socket.shutdown(Shutdown::Both) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotConnected => Ok(()),
        Err(_) => Err("peer_cleanup_failed"),
    }
}
struct Quantum<'a> {
    socket: &'a mut TcpStream,
    read: usize,
    write: usize,
}
impl Read for Quantum<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        if self.read == 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let limit = bytes.len().min(self.read);
        let count = self.socket.read(&mut bytes[..limit])?;
        self.read -= count;
        Ok(count)
    }
}
impl Write for Quantum<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        if self.write == 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let count = self.socket.write(&bytes[..bytes.len().min(self.write)])?;
        self.write -= count;
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod management_admission_tests {
    use super::*;

    #[test]
    fn exhausted_window_recovers_and_accounts_for_pending_handshakes() {
        let start = Instant::now();
        let mut window = ManagementAdmission::new(start);
        window.charged = 7;
        assert!(!window.available(7));
        window.failures = ManagementAdmission::MAX_FAILURES;
        window.refresh(
            start + ManagementAdmission::WINDOW - Duration::from_nanos(1),
            2,
        );
        assert!(!window.available(8));
        window.refresh(start + ManagementAdmission::WINDOW, 2);
        assert!(!window.available(2));
        assert!(window.available(3));
    }
}
