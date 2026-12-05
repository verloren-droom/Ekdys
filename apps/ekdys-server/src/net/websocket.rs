//! Authenticated WebSocket ownership, bounded queues and disconnect cleanup.

use super::{
    RateLimit, Shared,
    http::{Head, cookie_token, reject},
    tls::{POLL, Tls, WRITE_TIME},
};
#[cfg(not(unix))]
use crate::queue::bounded;
#[cfg(unix)]
use crate::queue::bounded_notified;
use crate::{Command, limits::MAX_OUTBOUND_MESSAGE_BYTES};
use std::{
    io::{self, Cursor, Read, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{TryRecvError, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Message, protocol::WebSocketConfig};
use zeroize::Zeroizing;

static NEXT_CONNECTION: AtomicU64 = AtomicU64::new(1);
const INBOUND_BYTES_PER_SECOND: usize = 256 * 1024;
const INBOUND_BYTES_PER_TURN: usize = 32 * 1024;

/// Bound parser work even when empty fragments never complete a message.
struct InboundByteRate {
    start: Instant,
    used: usize,
    exceeded: bool,
    turn_remaining: Option<usize>,
}
impl InboundByteRate {
    fn new(now: Instant) -> Self {
        Self {
            start: now,
            used: 0,
            exceeded: false,
            turn_remaining: None,
        }
    }

    /// Yield between bounded batches of fragments, even when all bytes are
    /// buffered above TCP. Keep the rate window and parser's partial message.
    fn begin_turn(&mut self) {
        self.turn_remaining = Some(INBOUND_BYTES_PER_TURN);
    }

    fn remaining(&self, now: Instant) -> usize {
        if now.duration_since(self.start) >= Duration::from_secs(1) {
            INBOUND_BYTES_PER_SECOND
        } else {
            INBOUND_BYTES_PER_SECOND - self.used
        }
    }

    fn charge(&mut self, bytes: usize, now: Instant) -> io::Result<()> {
        if bytes == 0 {
            return Ok(());
        }
        if now.duration_since(self.start) >= Duration::from_secs(1) {
            self.start = now;
            self.used = 0;
        }
        if bytes > INBOUND_BYTES_PER_SECOND - self.used {
            self.exceeded = true;
            return Err(io::ErrorKind::Other.into());
        }
        self.used += bytes;
        Ok(())
    }

    fn read(
        &mut self,
        out: &mut [u8],
        header_remaining: usize,
        read: impl FnOnce(&mut [u8]) -> io::Result<usize>,
    ) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.exceeded {
            return Err(io::ErrorKind::Other.into());
        }
        if self.turn_remaining == Some(0) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        // One actual extra byte distinguishes overflow from an idle connection
        // that used its exact allowance. HTTP bytes never consume this budget.
        let length = out
            .len()
            .min(header_remaining + self.remaining(Instant::now()) + 1)
            .min(self.turn_remaining.unwrap_or(usize::MAX));
        let received = read(&mut out[..length])?;
        if let Some(remaining) = &mut self.turn_remaining {
            *remaining -= received;
        }
        let bytes = received.saturating_sub(header_remaining);
        if bytes > 0 {
            // A blocking read may cross the window boundary. Charge its actual
            // returned bytes to the current window, preserving EOF/I/O errors.
            self.charge(bytes, Instant::now())?;
        }
        Ok(received)
    }
}

/// The HTTP pre-parser preserves bytes for tungstenite to perform the WS handshake.
struct Prefixed {
    prefix: Cursor<Zeroizing<Vec<u8>>>,
    header_end: usize,
    tls: Tls,
    inbound: InboundByteRate,
}
impl Read for Prefixed {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let Self {
            prefix,
            header_end,
            tls,
            inbound,
        } = self;
        let from_prefix = prefix.position() < prefix.get_ref().len() as u64;
        let header_remaining = if from_prefix {
            header_end.saturating_sub(prefix.position() as usize)
        } else {
            0
        };
        inbound.read(out, header_remaining, |out| {
            if from_prefix {
                let received = prefix.read(out)?;
                if prefix.position() == prefix.get_ref().len() as u64 {
                    // The handshake/prefetched frame is consumed. Erase and
                    // free its original Cookie-bearing allocation now rather
                    // than retaining it for the entire session.
                    *prefix = Cursor::new(Zeroizing::new(Vec::new()));
                }
                Ok(received)
            } else {
                tls.read(out)
            }
        })
    }
}
impl Write for Prefixed {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.tls.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.tls.flush()
    }
}

struct Lease {
    shared: Arc<Shared>,
    subject: u8,
    connection: u64,
    token: Zeroizing<String>,
    close: Arc<AtomicBool>,
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.close.store(true, Ordering::Release);
        {
            // A poisoned session store cannot authenticate again. Recover its
            // guard only to release this lease; do not clear the poison or
            // panic during another owner's unwind.
            let mut sessions = self
                .shared
                .sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let slot = &mut sessions.slots[usize::from(self.subject - 1)];
            if slot
                .active
                .as_ref()
                .is_some_and(|(id, _)| *id == self.connection)
            {
                slot.active = None;
            }
        }
        let _ = self.shared.bus.try_send(Command::Disconnected {
            subject: self.subject,
            connection: self.connection,
        });
    }
}

pub(super) fn websocket(mut tls: Tls, head: Head, shared: Arc<Shared>) -> Result<(), &'static str> {
    let Some(token) = cookie_token(&head).map(|token| Zeroizing::new(token.to_string())) else {
        return reject(&mut tls, "401 Unauthorized", &shared.metrics);
    };
    let connection = NEXT_CONNECTION
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .map_err(|_| "connection_exhausted")?;
    let close = Arc::new(AtomicBool::new(false));
    let until = Instant::now() + WRITE_TIME;
    let (subject, expires) = loop {
        let mut sessions = shared.sessions.lock().map_err(|_| "session_lock_failed")?;
        let Some(subject_index) = sessions.subject_index(&token, Instant::now()) else {
            drop(sessions);
            return reject(&mut tls, "401 Unauthorized", &shared.metrics);
        };
        let slot = &mut sessions.slots[subject_index];
        if let Some((_, old_close)) = &slot.active {
            if old_close.load(Ordering::Acquire) && Instant::now() < until {
                drop(sessions);
                thread::sleep(Duration::from_millis(5));
                continue;
            }
            drop(sessions);
            return reject(&mut tls, "409 Conflict", &shared.metrics);
        }
        let expires = slot.session.as_ref().ok_or("unauthorized")?.expires;
        slot.active = Some((connection, close.clone()));
        break ((subject_index + 1) as u8, expires);
    };
    let lease = Lease {
        shared: shared.clone(),
        subject,
        connection,
        token,
        close: close.clone(),
    };
    tls.sock.close = Some(close.clone());
    let (header_end, prefix) = head.into_prefix();
    let prefixed = Prefixed {
        header_end,
        prefix: Cursor::new(prefix),
        tls,
        inbound: InboundByteRate::new(Instant::now()),
    };
    // Incoming frames and messages retain their separate 16 KiB budget.
    let config = WebSocketConfig::default()
        .read_buffer_size(16384)
        .write_buffer_size(0)
        .max_write_buffer_size(65536)
        .max_message_size(Some(16384))
        .max_frame_size(Some(16384));
    let mut ws = tungstenite::accept_with_config(prefixed, Some(config)).map_err(|error| {
        if matches!(
            error,
            tungstenite::HandshakeError::Failure(
                tungstenite::Error::Protocol(_)
                    | tungstenite::Error::Capacity(_)
                    | tungstenite::Error::Http(_)
                    | tungstenite::Error::HttpFormat(_)
            )
        ) {
            shared.metrics.update(|m| {
                m.http_rejected = m.http_rejected.saturating_add(1);
            });
        }
        "websocket_handshake_failed"
    })?;
    shared.metrics.update(|m| {
        m.websocket_opened = m.websocket_opened.saturating_add(1);
    });
    ws.get_mut().tls.sock.deadline = expires;
    ws.get_mut().tls.sock.poll = POLL;
    #[cfg(unix)]
    let (outbound, inbox) = {
        let (outbound, inbox, wakeup) = bounded_notified(
            8,
            shared.outbound_metrics.clone(),
            ws.get_ref().tls.sock.deadline,
            || shared.shutdown.load(Ordering::Acquire) || close.load(Ordering::Acquire),
        )
        .map_err(|_| "outbound_notification_failed")?;
        ws.get_mut().tls.sock.wakeup = Some(wakeup);
        (outbound, inbox)
    };
    #[cfg(not(unix))]
    let (outbound, inbox) = bounded(8, shared.outbound_metrics.clone());
    if let Err(error) = shared.bus.try_send(Command::Connect {
        subject,
        connection,
        expires,
        outbound,
        close: close.clone(),
    }) {
        shared.metrics.update(|m| match &error {
            TrySendError::Full(_) => {
                m.connect_queue_full = m.connect_queue_full.saturating_add(1);
            }
            TrySendError::Disconnected(_) => {
                m.connect_queue_disconnected = m.connect_queue_disconnected.saturating_add(1);
            }
        });
        return Err("actor_busy");
    }
    let mut rate_limit = RateLimit::new(32);
    while !shared.shutdown.load(Ordering::Acquire) && !close.load(Ordering::Acquire) {
        let valid = shared
            .sessions
            .lock()
            .map_err(|_| "session_lock_failed")?
            .subject_index(&lease.token, Instant::now())
            == Some(usize::from(subject - 1));
        if !valid {
            break;
        }
        ws.get_mut().tls.sock.write_deadline = Instant::now() + WRITE_TIME;
        for _ in 0..8 {
            match inbox.try_recv() {
                Ok(mut text) => {
                    if text.len() > MAX_OUTBOUND_MESSAGE_BYTES {
                        return Err("outbound_message_limit");
                    }
                    let started = Instant::now();
                    #[cfg(test)]
                    let trace_id = shared.metrics.trace().request_id(&text);
                    #[cfg(test)]
                    if let Some(id) = trace_id {
                        shared.metrics.trace().record(
                            subject,
                            connection,
                            id,
                            super::trace::Stage::OutboundDequeued,
                            started,
                            None,
                        );
                    }
                    // Transfer the same allocation to tungstenite. Its internal
                    // frame/TLS buffers have their own lifecycle; our queue
                    // owner has protected every earlier discard path.
                    shared.check_current(ws.get_ref().tls.sock.write_deadline)?;
                    let result = ws.send(Message::Text(std::mem::take(&mut *text).into()));
                    let elapsed = started.elapsed();
                    #[cfg(test)]
                    if let Some(id) = trace_id {
                        shared.metrics.trace().record(
                            subject,
                            connection,
                            id,
                            super::trace::Stage::WriteFinished,
                            Instant::now(),
                            None,
                        );
                    }
                    shared.metrics.update(|m| {
                        m.data_write.record(elapsed);
                        if result.is_err() {
                            m.data_write_failed = m.data_write_failed.saturating_add(1);
                        }
                    });
                    result.map_err(|_| "websocket_write_failed")?;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }
        // Reserve capacity before consuming another business frame. The same
        // connection keeps flushing results while backpressured; it does not
        // cancel earlier accepted work just because the shared mailbox is busy.
        let permit = match shared.bus.try_reserve() {
            Ok(permit) => permit,
            Err(TrySendError::Full(())) => {
                shared.metrics.update(|m| {
                    m.input_backpressure = m.input_backpressure.saturating_add(1);
                });
                inbox.wait_readable_or_capacity(
                    &shared.bus,
                    POLL.min(expires.saturating_duration_since(Instant::now())),
                );
                continue;
            }
            Err(TrySendError::Disconnected(())) => return Ok(()),
        };
        ws.get_mut().inbound.begin_turn();
        let result = ws.read();
        if ws.get_ref().inbound.exceeded {
            shared.metrics.update(|m| {
                m.inbound_byte_rate_rejected = m.inbound_byte_rate_rejected.saturating_add(1);
            });
            return Err("input_byte_rate_limit");
        }
        match result {
            Ok(Message::Text(text)) => {
                let received = Instant::now();
                #[cfg(test)]
                let trace_id = shared.metrics.trace().request_id(&text);
                #[cfg(test)]
                if let Some(id) = trace_id {
                    shared
                        .metrics
                        .trace()
                        .inbound(subject, connection, id, received);
                }
                shared.metrics.update(|m| {
                    m.input_received = m.input_received.saturating_add(1);
                });
                if !rate_limit.allow(received) {
                    shared.metrics.update(|m| {
                        m.message_rate_rejected = m.message_rate_rejected.saturating_add(1);
                    });
                    return Err("input_rate_limit");
                }
                let command = Command::Input {
                    subject,
                    connection,
                    text: Zeroizing::new(text.to_string()),
                    deadline: received + crate::engine::REQUEST_TIMEOUT,
                };
                #[cfg(test)]
                if let Some(id) = trace_id {
                    shared.metrics.trace().record(
                        subject,
                        connection,
                        id,
                        super::trace::Stage::EnqueueStarted,
                        Instant::now(),
                        None,
                    );
                }
                shared.check_current(ws.get_ref().tls.sock.deadline)?;
                let result = permit.send(command);
                #[cfg(test)]
                if let Some(id) = trace_id {
                    shared.metrics.trace().record(
                        subject,
                        connection,
                        id,
                        super::trace::Stage::EnqueueFinished,
                        Instant::now(),
                        None,
                    );
                }
                shared.metrics.update(|m| match result.as_ref() {
                    Ok(()) => {
                        m.input_enqueued = m.input_enqueued.saturating_add(1);
                    }
                    Err(TrySendError::Full(_)) => {
                        m.input_queue_full = m.input_queue_full.saturating_add(1);
                    }
                    Err(TrySendError::Disconnected(_)) => {
                        m.input_queue_disconnected = m.input_queue_disconnected.saturating_add(1);
                    }
                });
                result.map_err(|_| "actor_busy")?;
            }
            Ok(Message::Close(_)) => {
                // tungstenite queues the close acknowledgement while reading;
                // flush it before releasing the authenticated connection lease.
                ws.get_mut().tls.sock.write_deadline = Instant::now() + WRITE_TIME;
                match ws.flush() {
                    Ok(()) | Err(tungstenite::Error::ConnectionClosed) => {}
                    Err(_) => return Err("websocket_write_failed"),
                }
                // Server-side tungstenite returns ConnectionClosed after
                // writing the acknowledgement, before flushing its transport.
                ws.get_mut().flush().map_err(|_| "websocket_write_failed")?;
                break;
            }
            Ok(Message::Binary(_)) => return Err("binary_not_supported"),
            Ok(_) => {
                if !rate_limit.allow(Instant::now()) {
                    shared.metrics.update(|m| {
                        m.message_rate_rejected = m.message_rate_rejected.saturating_add(1);
                    });
                    return Err("input_rate_limit");
                }
                // A read can span many fragments; give this reply its own write window.
                ws.get_mut().tls.sock.write_deadline = Instant::now() + WRITE_TIME;
                ws.flush().map_err(|_| "websocket_write_failed")?;
            }
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => break,
            Err(_) => return Err("websocket_read_failed"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
