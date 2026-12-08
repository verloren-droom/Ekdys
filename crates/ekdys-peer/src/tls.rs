//! Authenticate before any application bytes; TLS owns its record buffers.
use super::{ALPN, Control, SHA256, digest, socket::Socket, tcp};
use rustls::{Connection, ProtocolVersion};
use std::io::{self, IoSlice, Read, Write};

pub(super) struct Stream<'a, 'b> {
    connection: Connection,
    socket: Socket<'a, 'b>,
    control: &'a Control<'b>,
}
impl<'a, 'b> Stream<'a, 'b> {
    pub(super) fn peer_ipv4(&self) -> Result<std::net::Ipv4Addr, &'static str> {
        self.socket.peer_ipv4()
    }
    pub(super) fn is_same_host(&self) -> bool {
        self.socket.is_same_host()
    }

    pub(super) fn new(
        mut connection: Connection,
        socket: tcp::Stream,
        control: &'a Control<'b>,
    ) -> Result<Self, &'static str> {
        connection.set_buffer_limit(Some(16384));
        Ok(Self {
            connection,
            socket: Socket::new(socket, control)?,
            control,
        })
    }
    pub(super) fn authenticate(&mut self, expected: &[u8; 32]) -> Result<(), &'static str> {
        self.handshake()?;
        verify(&self.connection, expected)
    }

    #[cfg(unix)]
    pub(super) fn authenticate_server_only(&mut self) -> Result<(), &'static str> {
        self.handshake()?;
        if !valid_transport(&self.connection) || self.connection.peer_certificates().is_some() {
            return Err("peer_identity_rejected");
        }
        Ok(())
    }

    fn handshake(&mut self) -> Result<(), &'static str> {
        self.control.check()?;
        self.connection
            .complete_io(&mut self.socket)
            .map_err(|_| "peer_tls_rejected")?;
        self.control.check()
    }
    pub(super) fn live_directory(&self) -> bool {
        matches!(
            self.connection.alpn_protocol(),
            Some(
                super::password_transport::LIVE_DIRECTORY_ALPN
                    | super::password_transport::LIVE_CONNECTIONS_ALPN
                    | super::password_transport::LIVE_ATTACHMENTS_ALPN
            )
        )
    }
    pub(super) fn live_connections(&self) -> bool {
        matches!(
            self.connection.alpn_protocol(),
            Some(
                super::password_transport::LIVE_CONNECTIONS_ALPN
                    | super::password_transport::LIVE_ATTACHMENTS_ALPN
            )
        )
    }
    pub(super) fn live_attachments(&self) -> bool {
        self.connection.alpn_protocol() == Some(super::password_transport::LIVE_ATTACHMENTS_ALPN)
    }
    pub(super) fn account_binding(&self) -> Result<[u8; 32], &'static str> {
        self.connection
            .export_keying_material([0; 32], b"EXPORTER-Ekdys-account-session-v1", None)
            .map_err(|_| "account_channel_binding_failed")
    }
    #[cfg(unix)]
    pub(super) fn write_file_block(&mut self, bytes: &[u8]) -> io::Result<()> {
        // Batch complete TLS records into a bounded vectored TCP write.
        self.connection.set_buffer_limit(Some(bytes.len() + 1024));
        self.connection.writer().write_all(bytes)?;
        self.flush()
    }
    pub(super) fn finish(&mut self) -> Result<(), &'static str> {
        self.control.check()?;
        self.connection.send_close_notify();
        self.flush().map_err(|_| "peer_transport_failed")?;
        if self
            .read(&mut [0; 1])
            .map_err(|_| "peer_transport_failed")?
            != 0
        {
            return Err("peer_trailing_data");
        }
        self.control.check()
    }
    pub(super) fn close(&self) -> Result<(), &'static str> {
        self.socket.close()
    }
}

pub(super) fn verify(connection: &Connection, expected: &[u8; 32]) -> Result<(), &'static str> {
    let certificate = connection
        .peer_certificates()
        .and_then(|chain| chain.first())
        .ok_or("peer_identity_rejected")?;
    if !valid_transport(connection) || digest(&SHA256, certificate.as_ref()).as_ref() != expected {
        return Err("peer_identity_rejected");
    }
    Ok(())
}
fn valid_transport(connection: &Connection) -> bool {
    !connection.is_handshaking()
        && connection.protocol_version() == Some(ProtocolVersion::TLSv1_3)
        && matches!(
            connection.alpn_protocol(),
            Some(
                ALPN | super::password_transport::LIVE_DIRECTORY_ALPN
                    | super::password_transport::LIVE_CONNECTIONS_ALPN
                    | super::password_transport::LIVE_ATTACHMENTS_ALPN
            )
        )
}
impl Read for Stream<'_, '_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            self.control.check().map_err(io::Error::other)?;
            match self.connection.reader().read(out) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                result => return result,
            }
            if self.connection.wants_write() {
                self.flush()?;
            }
            if self.connection.read_tls(&mut self.socket)? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.connection
                .process_new_packets()
                .map_err(io::Error::other)?;
        }
    }
}
impl Write for Stream<'_, '_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        self.control.check().map_err(io::Error::other)?;
        // Use the existing bounded rustls buffer. Only a full buffer or an
        // explicit protocol flush writes TCP; frames use write_vectored below.
        loop {
            let count = self
                .connection
                .writer()
                .write(&bytes[..bytes.len().min(16384)])?;
            if count != 0 {
                return Ok(count);
            }
            self.flush()?;
        }
    }
    fn write_vectored(&mut self, bytes: &[IoSlice<'_>]) -> io::Result<usize> {
        if bytes.iter().all(|b| b.is_empty()) {
            return Ok(0);
        }
        loop {
            self.control.check().map_err(io::Error::other)?;
            let count = self.connection.writer().write_vectored(bytes)?;
            if count != 0 {
                return Ok(count);
            }
            self.flush()?;
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        self.control.check().map_err(io::Error::other)?;
        while self.connection.wants_write() {
            if self.connection.write_tls(&mut self.socket)? == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
        }
        Ok(())
    }
}
