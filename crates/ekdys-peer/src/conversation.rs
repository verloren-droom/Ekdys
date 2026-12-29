//! Bounded frames on one authenticated connection; domain authority stays local.
use super::*;
use account::plugins::{ATTACHMENT, CallReply, MAX_ATTACHMENT_FRAME_BYTES};
use account::session::CommandHeader;

const SHORT_FRAMES: u16 = 6 + account::session::MAX_COMMANDS as u16 * 2;
pub(crate) const FRAME_BYTES: usize = 4096;

fn plugin_frame_limit(header: CommandHeader) -> usize {
    if header.attachment() {
        MAX_ATTACHMENT_FRAME_BYTES
    } else {
        FRAME_BYTES
    }
}

pub struct Conversation<'a, 'b> {
    pub(super) stream: tls::Stream<'a, 'b>,
    pub(super) control: &'a Control<'b>,
    frames: u16,
    pub(super) released: bool,
}
impl Conversation<'_, '_> {
    pub fn peer_ipv4(&self) -> Result<std::net::Ipv4Addr, &'static str> {
        self.stream.peer_ipv4()
    }
    pub fn is_same_host(&self) -> bool {
        self.stream.is_same_host()
    }

    fn frame(&mut self) -> Result<(), &'static str> {
        // Live sessions are bounded by the original login expiry and each
        // command deadline. Counting all frames would charge idle heartbeats
        // and split payloads against unrelated user actions.
        if self.is_live() {
            return Ok(());
        }
        if self.frames >= SHORT_FRAMES {
            return Err("peer_conversation_full");
        }
        self.frames += 1;
        Ok(())
    }
    pub fn send(&mut self, body: &[u8]) -> Result<(), &'static str> {
        self.send_bounded(body, FRAME_BYTES)
    }
    pub(crate) fn send_bounded(&mut self, body: &[u8], maximum: usize) -> Result<(), &'static str> {
        self.frame()?;
        if body.len() > self.control.receive_limit.min(maximum) {
            return Err("peer_payload_too_large");
        }
        self.control.check_release()?;
        self.released = true;
        send(&mut self.stream, body)
    }

    pub(crate) fn exchange_plugin(
        &mut self,
        header: CommandHeader,
        request: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        let limit = plugin_frame_limit(header);
        self.send_bounded(request, limit)?;
        self.receive_bounded(limit)
    }

    pub fn send_plugin_reply(
        &mut self,
        header: CommandHeader,
        reply: CallReply,
    ) -> Result<(), &'static str> {
        if !self.is_live() {
            return Err("peer_scope_mismatch");
        }
        let limit = plugin_frame_limit(header);
        self.send_bounded(&reply.encode(header)?, limit)
    }

    pub fn receive(&mut self) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        self.receive_bounded(FRAME_BYTES)
    }
    pub fn receive_management_request(&mut self) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        self.receive_bounded(MAX_ATTACHMENT_FRAME_BYTES)
    }
    pub fn send_management_response(&mut self, body: &[u8]) -> Result<(), &'static str> {
        self.send_bounded(body, MAX_ATTACHMENT_FRAME_BYTES)
    }
    pub(crate) fn receive_bounded(
        &mut self,
        maximum: usize,
    ) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        self.frame()?;
        self.control.check()?;
        let body = receive(&mut self.stream, self.control.receive_limit.min(maximum))?;
        self.control.check()?;
        Ok(body)
    }
    /// Only an authenticated live endpoint may wait under the session budget.
    /// A peer sending a partial frame gets just one command budget.
    pub fn receive_live(&mut self) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        let live = self.control.live.ok_or("peer_scope_mismatch")?;
        self.control.check()?;
        live.wait();
        let mut header = [0; 4];
        self.stream
            .read_exact(&mut header[..1])
            .map_err(|_| "peer_transport_failed")?;
        live.step();
        self.stream
            .read_exact(&mut header[1..])
            .map_err(|_| "peer_transport_failed")?;
        let body = receive_body(
            &mut self.stream,
            self.control.receive_limit.min(MAX_ATTACHMENT_FRAME_BYTES),
            header,
        )?;
        if body.len() > FRAME_BYTES && body.first() != Some(&ATTACHMENT) {
            return Err("peer_payload_too_large");
        }
        self.control.check()?;
        Ok(body)
    }
    pub fn cap_live(&self, end: Instant) {
        if let Some(live) = self.control.live {
            live.cap(end);
        }
    }
    pub fn deadline(&self) -> Instant {
        self.control.deadline()
    }
    pub fn is_live(&self) -> bool {
        self.control.is_live()
    }
    pub fn account_binding(&self) -> Result<[u8; 32], &'static str> {
        self.control.check_release()?;
        self.stream.account_binding()
    }
    pub fn check_release(&self) -> Result<(), &'static str> {
        self.control.check_release()
    }
}
impl Pairing {
    pub fn converse<T>(
        self,
        address: SocketAddrV4,
        name: &str,
        control: &Control<'_>,
        operation: impl FnOnce(&mut Conversation<'_, '_>) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        if control.is_live() && !self.has_scope(account::live::SCOPE) {
            return Err("peer_scope_mismatch");
        }
        validate_address(address, false)?;
        let name = ServerName::try_from(name.to_owned()).map_err(|_| "peer_name_invalid")?;
        let connection =
            ClientConnection::new(self.client.clone(), name).map_err(|_| "peer_tls_unavailable")?;
        let socket = tcp::connect(
            address,
            control.deadline(),
            &|| control.check(),
            "peer_connect_failed",
        )?;
        self.conversation(socket, Connection::Client(connection), control, operation)
    }
    pub(crate) fn conversation<T>(
        self,
        socket: tcp::Stream,
        connection: Connection,
        control: &Control<'_>,
        operation: impl FnOnce(&mut Conversation<'_, '_>) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        run(
            socket,
            connection,
            control,
            |stream| self.authenticate_stream(stream, control),
            operation,
        )
    }
}
pub(crate) fn run<T>(
    socket: tcp::Stream,
    connection: Connection,
    control: &Control<'_>,
    authenticate: impl FnOnce(&mut tls::Stream<'_, '_>) -> Result<(), &'static str>,
    operation: impl FnOnce(&mut Conversation<'_, '_>) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let mut conversation = Conversation {
        stream: tls::Stream::new(connection, socket, control)?,
        control,
        frames: 0,
        released: false,
    };
    let result = (|| {
        authenticate(&mut conversation.stream)?;
        let result = operation(&mut conversation)?;
        conversation
            .stream
            .finish()
            .map_err(|_| "peer_conversation_unknown")?;
        control.check_release()?;
        Ok(result)
    })();
    if conversation.stream.close().is_err() {
        return Err(if conversation.released {
            "peer_conversation_unknown_cleanup_failed"
        } else {
            "peer_cleanup_failed"
        });
    }
    // Domain errors retain their original cause; the domain owner alone
    // determines effects/unknown. Failed TLS completion is always unknown.
    result
}
impl Listener {
    pub fn converse<T>(
        &self,
        pairing: Pairing,
        control: &Control<'_>,
        operation: impl FnOnce(&mut Conversation<'_, '_>) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        if control.is_live() && !pairing.has_scope(account::live::SCOPE) {
            return Err("peer_scope_mismatch");
        }
        let connection =
            ServerConnection::new(pairing.server.clone()).map_err(|_| "peer_tls_unavailable")?;
        let accepted = self.accept_conversation(control, |_| true)?;
        pairing.conversation(
            accepted.socket,
            Connection::Server(connection),
            control,
            operation,
        )
    }

    pub(crate) fn accept_conversation(
        &self,
        control: &Control<'_>,
        admits_source: impl Fn(std::net::IpAddr) -> bool,
    ) -> Result<listener::Accepted, &'static str> {
        if let Some(live) = control.live {
            control.check()?;
            live.wait();
        }
        let accepted = self.accept_filtered(control, admits_source)?;
        if let Some(live) = control.live {
            live.accepted(accepted.started);
        }
        Ok(accepted)
    }
    pub(super) fn accept_filtered(
        &self,
        control: &Control<'_>,
        admits_source: impl Fn(std::net::IpAddr) -> bool,
    ) -> Result<listener::Accepted, &'static str> {
        loop {
            control.check()?;
            match self.accept(control) {
                Ok((socket, remote)) => {
                    let started = Instant::now();
                    if admits_source(remote.ip())
                        && let Ok(permit) = self.permit(remote.ip())
                    {
                        let stream =
                            tcp::from_socket(socket).map_err(|_| "peer_transport_failed")?;
                        return Ok(listener::Accepted {
                            socket: stream,
                            _permit: permit,
                            started,
                        });
                    }
                }
                Err(error) if tcp::retry_accept(error.kind()) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    self.wait(control)?
                }
                Err(_) => return Err(control.check().err().unwrap_or("peer_accept_failed")),
            }
        }
    }
}
