//! The server's side of the secure channel: answers handshakes, opens sealed datagrams for the
//! plaintext server core and seals what it sends back.

use std::collections::HashMap;
use std::net::SocketAddr;

use vicemp_protocol::secure::{
    HandshakeInit, HandshakeReply, K_HANDSHAKE_INIT, K_SEALED, NOISE_INIT_LEN, NOISE_REPLY_LEN, SealedHeader, frame_kind,
};
use vicemp_protocol::{
    MAX_DATAGRAM, PROTOCOL_VERSION, RefuseReason, decode_info_any_version, decode_query_any_version, decode_refuse_any_version,
};
use vicemp_transport::TokenBucket;

use crate::{Out, ReplayWindow, ServerKey, open, params, prologue, random_u32, seal};

/// Bounds on the handshake and session state, so spoofed source addresses cannot make the server
/// keep unbounded state or spend unbounded work.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// Handshakes answered per second from everyone together (each costs two X25519 operations).
    pub handshakes_per_second: u32,
    /// Most sessions a client has confirmed (by sending a valid sealed datagram). A handshake from
    /// a new address is not answered while this many exist.
    pub max_sessions: usize,
    /// Most answered handshakes not yet confirmed; the oldest is forgotten past this. A spoofed
    /// source address never receives the reply, so it can never confirm.
    pub max_unconfirmed: usize,
    /// A confirmed session silent this long is forgotten.
    pub idle_timeout_us: u64,
    /// An answered handshake not confirmed within this long is forgotten.
    pub unconfirmed_timeout_us: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            handshakes_per_second: 50,
            max_sessions: 96,
            max_unconfirmed: 256,
            idle_timeout_us: 10_000_000,
            unconfirmed_timeout_us: 5_000_000,
        }
    }
}

/// Counters, logged by the server binary with its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SecureMetrics {
    /// Handshakes answered (fresh replies, not resends of a cached one).
    pub handshakes: u64,
    /// Lost replies sent again from the cache.
    pub handshake_resends: u64,
    /// Handshakes that did not read as Noise messages.
    pub handshakes_failed: u64,
    /// Handshakes left unanswered: over the rate, or the session table is full.
    pub handshakes_limited: u64,
    /// Sessions a client confirmed.
    pub confirmed: u64,
    /// Sealed datagrams for no session, from the wrong address, or that did not authenticate.
    pub rejected: u64,
    /// Sealed datagrams whose counter was seen before or is too old.
    pub replayed: u64,
    /// Datagrams that are not ViceMP frames at all, or not ones a server takes.
    pub malformed: u64,
    /// Plaintext frames handed to the server core: Queries, and joins from other protocol versions.
    pub plain_in: u64,
    /// Datagrams the server core sent where no session can seal them; never sent in the clear.
    pub unsealed_dropped: u64,
    /// Sessions forgotten for silence.
    pub expired: u64,
}

struct Session {
    addr: SocketAddr,
    transport: snow::StatelessTransportState,
    send_nonce: u64,
    replay: ReplayWindow,
    confirmed: bool,
    created_us: u64,
    last_heard_us: u64,
    /// The handshake this session answered, to recognise a resend of it.
    token: u32,
    init: [u8; NOISE_INIT_LEN],
    /// The reply, kept until confirmed so a lost one can be sent again unchanged.
    reply: Vec<u8>,
}

/// Wraps the plaintext server core. See the crate documentation.
pub struct ServerEndpoint {
    key: ServerKey,
    limits: Limits,
    sessions: HashMap<u32, Session>,
    /// Confirmed sessions by address: at most one, the newest.
    confirmed: HashMap<SocketAddr, u32>,
    /// Answered, unconfirmed handshakes by address: at most one, the newest.
    unconfirmed: HashMap<SocketAddr, u32>,
    handshakes: TokenBucket,
    pub metrics: SecureMetrics,
}

impl ServerEndpoint {
    pub fn new(key: ServerKey, limits: Limits) -> Self {
        let rate = f64::from(limits.handshakes_per_second.max(1));
        Self {
            key,
            limits,
            sessions: HashMap::new(),
            confirmed: HashMap::new(),
            unconfirmed: HashMap::new(),
            handshakes: TokenBucket::new(rate, rate),
            metrics: SecureMetrics::default(),
        }
    }

    /// The public key clients see and pin.
    pub fn public_key(&self) -> [u8; 32] {
        self.key.public()
    }

    /// Confirmed and unconfirmed sessions held, to catch leaks in long runs.
    pub fn session_counts(&self) -> (usize, usize) {
        (self.confirmed.len(), self.unconfirmed.len())
    }

    /// Whether `addr` has a confirmed session.
    pub fn has_session(&self, addr: SocketAddr) -> bool {
        self.confirmed.contains_key(&addr)
    }

    /// One datagram from `from`. A handshake is answered here; a sealed datagram is opened and
    /// its packet given to `inner` (the plaintext server core); Queries, and frames of another
    /// protocol version from addresses without a session, are given to `inner` as they are. What
    /// `inner` returns is sealed ([`Self::seal`]). Everything else is dropped and counted.
    pub fn receive(&mut self, from: SocketAddr, bytes: &[u8], now_us: u64, inner: impl FnOnce(&[u8]) -> Out) -> Out {
        if bytes.len() > MAX_DATAGRAM {
            self.metrics.malformed += 1;
            return Out::new();
        }
        if decode_query_any_version(bytes).is_some() {
            self.metrics.plain_in += 1;
            return self.seal(inner(bytes));
        }
        match frame_kind(bytes) {
            Some((proto, _)) if proto != PROTOCOL_VERSION => {
                // The frozen cross-version path: the core answers with a plaintext Refuse.
                // Within a session, a frame of another version can only be damage or forgery.
                if self.confirmed.contains_key(&from) {
                    self.metrics.malformed += 1;
                    return Out::new();
                }
                self.metrics.plain_in += 1;
                self.seal(inner(bytes))
            }
            Some((_, K_HANDSHAKE_INIT)) => self.handshake(from, bytes, now_us),
            Some((_, K_SEALED)) => match self.open(from, bytes, now_us) {
                Some(plain) => self.seal(inner(&plain)),
                None => Out::new(),
            },
            // Plaintext packets of this version (a Hello, a forged StateUpdate) and anything else.
            _ => {
                self.metrics.malformed += 1;
                Out::new()
            }
        }
    }

    /// Seals datagrams from the server core for their destinations' sessions. An Info (the answer
    /// to a Query) goes as it is, and so does a Refuse to an address without a session (the
    /// cross-version refusal); anything else without a session is dropped, never sent in the
    /// clear.
    pub fn seal(&mut self, out: Out) -> Out {
        let mut sealed = Out::with_capacity(out.len());
        for (to, bytes) in out {
            if decode_info_any_version(&bytes).is_some() {
                sealed.push((to, bytes));
                continue;
            }
            let session = self.confirmed.get(&to).and_then(|&i| Some((i, self.sessions.get_mut(&i)?)));
            match session {
                Some((index, s)) => match seal(&s.transport, index, s.send_nonce, &bytes) {
                    Some(b) => {
                        s.send_nonce += 1;
                        sealed.push((to, b));
                    }
                    None => self.metrics.unsealed_dropped += 1,
                },
                None if decode_refuse_any_version(&bytes)
                    .is_some_and(|(_, reason, _)| reason == RefuseReason::ProtocolMismatch as u8) =>
                {
                    sealed.push((to, bytes))
                }
                None => self.metrics.unsealed_dropped += 1,
            }
        }
        sealed
    }

    /// Forgets silent sessions and stale handshakes. Call once per server tick.
    pub fn expire(&mut self, now_us: u64) {
        let limits = self.limits;
        let before = self.sessions.len();
        self.sessions.retain(|_, s| {
            if s.confirmed {
                now_us.saturating_sub(s.last_heard_us) <= limits.idle_timeout_us
            } else {
                now_us.saturating_sub(s.created_us) <= limits.unconfirmed_timeout_us
            }
        });
        self.metrics.expired += (before - self.sessions.len()) as u64;
        let sessions = &self.sessions;
        self.confirmed.retain(|_, i| sessions.contains_key(i));
        self.unconfirmed.retain(|_, i| sessions.contains_key(i));
    }

    fn handshake(&mut self, from: SocketAddr, bytes: &[u8], now_us: u64) -> Out {
        let Ok(init) = HandshakeInit::decode(bytes) else {
            self.metrics.malformed += 1;
            return Out::new();
        };
        // A resend of the handshake we answered: its reply was lost. Send the same reply again,
        // so the client and the server agree on one set of keys.
        if let Some(s) = self.unconfirmed.get(&from).and_then(|i| self.sessions.get(i)) {
            if s.token == init.token && s.init == init.noise {
                self.metrics.handshake_resends += 1;
                return vec![(from, s.reply.clone())];
            }
        }
        // A late copy of the handshake of the session in use: already done.
        if let Some(s) = self.confirmed.get(&from).and_then(|i| self.sessions.get(i)) {
            if s.token == init.token && s.init == init.noise {
                return Out::new();
            }
        }
        if !self.handshakes.try_take(now_us, 1.0) {
            self.metrics.handshakes_limited += 1;
            return Out::new();
        }
        if self.confirmed.len() >= self.limits.max_sessions && !self.confirmed.contains_key(&from) {
            self.metrics.handshakes_limited += 1;
            return Out::new();
        }
        let Some((transport, noise)) = self.respond(&init) else {
            self.metrics.handshakes_failed += 1;
            return Out::new();
        };
        let Some(index) = self.new_index() else {
            self.metrics.handshakes_failed += 1;
            return Out::new();
        };
        let reply = HandshakeReply { token: init.token, index, noise }.encode();
        debug_assert!(reply.len() <= bytes.len(), "a reply is never larger than its request");
        // One unconfirmed handshake per address (a new one replaces it) and a bounded number in all.
        if let Some(old) = self.unconfirmed.remove(&from) {
            self.sessions.remove(&old);
        }
        while self.unconfirmed.len() >= self.limits.max_unconfirmed.max(1) {
            let oldest = self.unconfirmed.iter().min_by_key(|(_, i)| self.sessions.get(i).map_or(0, |s| s.created_us));
            let Some((&addr, &i)) = oldest else { break };
            self.unconfirmed.remove(&addr);
            self.sessions.remove(&i);
        }
        self.sessions.insert(
            index,
            Session {
                addr: from,
                transport,
                send_nonce: 0,
                replay: ReplayWindow::new(),
                confirmed: false,
                created_us: now_us,
                last_heard_us: now_us,
                token: init.token,
                init: init.noise,
                reply: reply.clone(),
            },
        );
        self.unconfirmed.insert(from, index);
        self.metrics.handshakes += 1;
        vec![(from, reply)]
    }

    /// Runs the responder's half of NX on the client's first message.
    fn respond(&self, init: &HandshakeInit) -> Option<(snow::StatelessTransportState, [u8; NOISE_REPLY_LEN])> {
        let prologue = prologue(init.token);
        let mut hs = snow::Builder::new(params())
            .local_private_key(self.key.private())
            .ok()?
            .prologue(&prologue)
            .ok()?
            .build_responder()
            .ok()?;
        let mut payload = [0u8; 64];
        hs.read_message(&init.noise, &mut payload).ok()?;
        let mut buf = [0u8; 256];
        let n = hs.write_message(&[], &mut buf).ok()?;
        let noise: [u8; NOISE_REPLY_LEN] = buf[..n].try_into().ok()?;
        if !hs.is_handshake_finished() {
            return None;
        }
        Some((hs.into_stateless_transport_mode().ok()?, noise))
    }

    fn new_index(&self) -> Option<u32> {
        (0..16).filter_map(|_| random_u32()).find(|i| !self.sessions.contains_key(i))
    }

    /// Opens a Sealed datagram from `from`. The first one that opens confirms its session if
    /// there is room, or replaces an older session of that address.
    fn open(&mut self, from: SocketAddr, bytes: &[u8], now_us: u64) -> Option<Vec<u8>> {
        let Ok((header, ct)) = SealedHeader::decode(bytes) else {
            self.metrics.malformed += 1;
            return None;
        };
        let Some(s) = self.sessions.get_mut(&header.index) else {
            self.metrics.rejected += 1;
            return None;
        };
        // Sessions are bound to the address that made them: a copy sent from elsewhere is refused.
        if s.addr != from {
            self.metrics.rejected += 1;
            return None;
        }
        if !s.replay.check(header.nonce) {
            self.metrics.replayed += 1;
            return None;
        }
        let Some(plain) = open(&s.transport, header.nonce, ct) else {
            self.metrics.rejected += 1;
            return None;
        };
        s.replay.mark(header.nonce);
        // Capacity may have changed since we answered this handshake. Replacing a
        // confirmed session at this address does not take another slot.
        if !s.confirmed && self.confirmed.len() >= self.limits.max_sessions && !self.confirmed.contains_key(&from) {
            self.metrics.handshakes_limited += 1;
            return None;
        }
        s.last_heard_us = now_us;
        if !s.confirmed {
            s.confirmed = true;
            s.reply = Vec::new();
            self.metrics.confirmed += 1;
            self.unconfirmed.remove(&from);
            if let Some(old) = self.confirmed.insert(from, header.index) {
                self.sessions.remove(&old);
            }
        }
        Some(plain)
    }
}
