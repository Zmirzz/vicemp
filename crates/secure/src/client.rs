//! The client's side of the secure channel: one handshake with one server, then sealing and
//! opening every packet of the session.

use vicemp_protocol::secure::{
    HandshakeInit, HandshakeReply, K_HANDSHAKE_REPLY, K_SEALED, NOISE_INIT_LEN, SealedHeader, frame_kind,
};
use vicemp_protocol::{PROTOCOL_VERSION, RefuseReason, decode_refuse_any_version};

use crate::{ReplayWindow, key_hex, open, params, prologue, random_u32, seal};

/// The client resends its HandshakeInit this often until the server replies.
pub const INIT_RESEND_US: u64 = 500_000;

/// What [`ClientChannel::receive`] made of a datagram.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientRx {
    /// Nothing for the session: a handshake step, a duplicate, or a datagram that was dropped.
    None,
    /// The handshake just finished and the server's key is the expected one.
    Established,
    /// The handshake failed for good ([`ClientChannel::failure`] says why).
    Failed,
    /// An opened packet for the session.
    Packet(Vec<u8>),
    /// The frozen plaintext Refuse from a server on another protocol version, for the session to
    /// report. Taken only before the channel is up.
    Refuse(Vec<u8>),
}

enum State {
    Handshaking(Box<snow::HandshakeState>),
    Established(Box<Session>),
    Failed(String),
}

struct Session {
    transport: snow::StatelessTransportState,
    index: u32,
    send_nonce: u64,
    replay: ReplayWindow,
}

/// The client's secure channel. See the crate documentation.
pub struct ClientChannel {
    state: State,
    expected: Option<[u8; 32]>,
    server_key: Option<[u8; 32]>,
    token: u32,
    init: Vec<u8>,
    last_init_us: Option<u64>,
    /// Datagrams that did not open, were replayed or were not expected.
    pub dropped: u64,
}

impl ClientChannel {
    /// Starts a handshake. With `expected`, the server must prove it holds that key (a pinned or
    /// remembered key); without, any key is taken and [`Self::server_key`] reports it.
    pub fn new(expected: Option<[u8; 32]>) -> Self {
        match Self::start() {
            Ok((hs, token, init)) => Self {
                state: State::Handshaking(Box::new(hs)),
                expected,
                server_key: None,
                token,
                init,
                last_init_us: None,
                dropped: 0,
            },
            Err(why) => Self {
                state: State::Failed(why),
                expected,
                server_key: None,
                token: 0,
                init: Vec::new(),
                last_init_us: None,
                dropped: 0,
            },
        }
    }

    fn start() -> Result<(snow::HandshakeState, u32, Vec<u8>), String> {
        let token = random_u32().ok_or("no randomness for a handshake")?;
        let prologue = prologue(token);
        let mut hs = snow::Builder::new(params())
            .prologue(&prologue)
            .and_then(|b| b.build_initiator())
            .map_err(|e| format!("handshake setup failed: {e}"))?;
        // snow wants room for a tag even where the first message has none.
        let mut buf = [0u8; 128];
        let n = hs.write_message(&[], &mut buf).map_err(|e| format!("handshake failed: {e}"))?;
        let noise: [u8; NOISE_INIT_LEN] =
            buf[..n].try_into().map_err(|_| format!("handshake message is {n} bytes, not {NOISE_INIT_LEN}"))?;
        Ok((hs, token, HandshakeInit { token, noise }.encode()))
    }

    pub fn is_established(&self) -> bool {
        matches!(self.state, State::Established(_))
    }

    /// Why the channel cannot be used, once it cannot.
    pub fn failure(&self) -> Option<&str> {
        match &self.state {
            State::Failed(why) => Some(why),
            _ => None,
        }
    }

    /// The key the server proved it holds, once the handshake finished.
    pub fn server_key(&self) -> Option<[u8; 32]> {
        self.server_key
    }

    /// The key this channel insists on, if any.
    pub fn expected_key(&self) -> Option<[u8; 32]> {
        self.expected
    }

    /// The HandshakeInit to send now, if one is due (at first, then every [`INIT_RESEND_US`]
    /// until the server replies). The same bytes each time, so the server can recognise a resend.
    pub fn poll(&mut self, now_us: u64) -> Option<Vec<u8>> {
        if !matches!(self.state, State::Handshaking(_)) {
            return None;
        }
        if self.last_init_us.is_some_and(|t| now_us.saturating_sub(t) < INIT_RESEND_US) {
            return None;
        }
        self.last_init_us = Some(now_us);
        Some(self.init.clone())
    }

    /// One datagram from the server.
    pub fn receive(&mut self, bytes: &[u8]) -> ClientRx {
        let kind = frame_kind(bytes);
        match &mut self.state {
            State::Failed(_) => ClientRx::None,
            State::Handshaking(hs) => {
                match kind {
                    Some((PROTOCOL_VERSION, K_HANDSHAKE_REPLY)) => {}
                    // Only a server on another version answers in the clear, and only with the
                    // frozen Refuse saying so.
                    Some((v, _)) if v != PROTOCOL_VERSION => {
                        if is_cross_version_refuse(bytes) {
                            return ClientRx::Refuse(bytes.to_vec());
                        }
                        self.dropped += 1;
                        return ClientRx::None;
                    }
                    _ => {
                        self.dropped += 1;
                        return ClientRx::None;
                    }
                }
                let Ok(reply) = HandshakeReply::decode(bytes) else {
                    self.dropped += 1;
                    return ClientRx::None;
                };
                if reply.token != self.token {
                    self.dropped += 1;
                    return ClientRx::None;
                }
                let mut payload = [0u8; 64];
                // A reply that does not read leaves the handshake as it was (snow restores its
                // state), so a forged one cannot spoil the real one.
                if hs.read_message(&reply.noise, &mut payload).is_err() || !hs.is_handshake_finished() {
                    self.dropped += 1;
                    return ClientRx::None;
                }
                let Some(key) = hs.get_remote_static().and_then(|k| <[u8; 32]>::try_from(k).ok()) else {
                    self.state = State::Failed("the server sent no key".into());
                    return ClientRx::Failed;
                };
                self.server_key = Some(key);
                if let Some(want) = self.expected.filter(|w| *w != key) {
                    self.state = State::Failed(format!(
                        "the server's key is {}, not the expected {}; refusing to join (someone may be posing as \
                         the server, or the server made a new key)",
                        key_hex(&key),
                        key_hex(&want)
                    ));
                    return ClientRx::Failed;
                }
                let State::Handshaking(hs) = std::mem::replace(&mut self.state, State::Failed(String::new())) else {
                    unreachable!("matched above")
                };
                match hs.into_stateless_transport_mode() {
                    Ok(transport) => {
                        self.state = State::Established(Box::new(Session {
                            transport,
                            index: reply.index,
                            send_nonce: 0,
                            replay: ReplayWindow::new(),
                        }));
                        ClientRx::Established
                    }
                    Err(e) => {
                        self.state = State::Failed(format!("handshake failed: {e}"));
                        ClientRx::Failed
                    }
                }
            }
            State::Established(session) => {
                let Session { transport, index, replay, .. } = &mut **session;
                if kind != Some((PROTOCOL_VERSION, K_SEALED)) {
                    // Late handshake replies, plaintext of any kind: nothing a server sends now.
                    self.dropped += 1;
                    return ClientRx::None;
                }
                let Ok((header, ct)) = SealedHeader::decode(bytes) else {
                    self.dropped += 1;
                    return ClientRx::None;
                };
                if header.index != *index || !replay.check(header.nonce) {
                    self.dropped += 1;
                    return ClientRx::None;
                }
                match open(transport, header.nonce, ct) {
                    Some(plain) => {
                        replay.mark(header.nonce);
                        ClientRx::Packet(plain)
                    }
                    None => {
                        self.dropped += 1;
                        ClientRx::None
                    }
                }
            }
        }
    }

    /// Seals one packet for the server; `None` before the channel is up.
    pub fn seal(&mut self, plain: &[u8]) -> Option<Vec<u8>> {
        let State::Established(s) = &mut self.state else { return None };
        let b = seal(&s.transport, s.index, s.send_nonce, plain)?;
        s.send_nonce += 1;
        Some(b)
    }
}

/// Whether a plaintext datagram is the frozen cross-version Refuse a client should still read.
fn is_cross_version_refuse(bytes: &[u8]) -> bool {
    decode_refuse_any_version(bytes)
        .is_some_and(|(v, reason, _)| v != PROTOCOL_VERSION && reason == RefuseReason::ProtocolMismatch as u8)
}
