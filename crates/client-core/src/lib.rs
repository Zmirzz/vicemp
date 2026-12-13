//! The client's multiplayer session, with no I/O and no clock of its own.
//!
//! [`ClientSession::handle`] takes one datagram from the server; [`ClientSession::poll`] runs
//! one step against the game and returns the datagrams to send. The client plugin calls `poll`
//! from its game-thread tick and moves datagrams through its network thread; simulated clients
//! (`tools/bot`, `tests/integration`) call the same code against `vicemp-game-api-mock`.
//!
//! Remote entities are mirrored through [`GameApi`]: created when they enter this client's
//! interest, moved every poll from the interpolation buffer, destroyed when they leave. When
//! the game adapter does not support a kind, the entity is still tracked as data (its state is
//! available for UI such as name tags) and the gap is reported once in [`ClientSession::take_log`].

use std::collections::BTreeMap;

use vicemp_game_api::{Capability, EntityKind, GameApi, GameError, GameHandle, RemotePlayerSpec, VehicleSpec};
use vicemp_protocol::{Event, Message, NetId, Owner, Packet, PlayerId, RefuseReason, TransformState, WorldId, password_proof};
use vicemp_transport::{ClockSync, Connection, InterpBuffer, SampleKind};

pub const HELLO_RESEND_US: u64 = 500_000;
pub const PING_EVERY_US: u64 = 1_000_000;
pub const SERVER_TIMEOUT_US: u64 = 10_000_000;

#[derive(Clone, Debug)]
pub struct ClientConfig {
    pub name: String,
    pub password: String,
    pub client_version: [u16; 3],
    /// BLAKE3 prefix of the game build (all zero when unknown, e.g. a bot).
    pub game_build: [u8; 8],
    /// Local state uploads per second.
    pub state_rate_hz: u32,
}

impl ClientConfig {
    pub fn new(name: &str) -> Self {
        Self { name: name.into(), password: String::new(), client_version: version(), game_build: [0; 8], state_rate_hz: 20 }
    }
}

/// This crate's version as the protocol's `[major, minor, patch]`.
pub fn version() -> [u16; 3] {
    let p = |s: &str| s.parse().unwrap_or(0);
    [p(env!("CARGO_PKG_VERSION_MAJOR")), p(env!("CARGO_PKG_VERSION_MINOR")), p(env!("CARGO_PKG_VERSION_PATCH"))]
}

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Connecting,
    Joined { player: PlayerId },
    Refused { reason: RefuseReason, text: String },
    Disconnected { why: String },
}

#[derive(Debug)]
pub struct RemoteEntity {
    pub kind: EntityKind,
    pub model: u32,
    pub owner: Owner,
    pub world: WorldId,
    pub interp: InterpBuffer,
    /// The game's representation, once created.
    pub handle: Option<GameHandle>,
    /// Set when the game cannot represent this entity at all (not retried).
    pub unsupported: bool,
    /// The newest state shown (or held, when the game cannot show it).
    pub shown: Option<(TransformState, SampleKind)>,
}

pub struct ClientSession {
    cfg: ClientConfig,
    phase: Phase,
    conn: Connection,
    clock: ClockSync,
    salt: Option<[u8; 16]>,
    started_us: Option<u64>,
    last_hello_us: Option<u64>,
    last_ping_us: Option<u64>,
    last_state_us: Option<u64>,
    last_heard_us: Option<u64>,
    my_entity: Option<NetId>,
    pub players: BTreeMap<PlayerId, String>,
    pub entities: BTreeMap<NetId, RemoteEntity>,
    world_time: Option<(u16, u32)>,
    weather: Option<u32>,
    world_dirty: bool,
    /// Game representations to destroy on the next poll (entities that left).
    pending_destroy: Vec<GameHandle>,
    reported: Vec<Capability>,
    log: Vec<String>,
}

impl ClientSession {
    pub fn new(cfg: ClientConfig) -> Self {
        Self {
            cfg,
            phase: Phase::Connecting,
            conn: Connection::new(0),
            clock: ClockSync::new(),
            salt: None,
            started_us: None,
            last_hello_us: None,
            last_ping_us: None,
            last_state_us: None,
            last_heard_us: None,
            my_entity: None,
            players: BTreeMap::new(),
            entities: BTreeMap::new(),
            world_time: None,
            weather: None,
            world_dirty: false,
            pending_destroy: Vec::new(),
            reported: Vec::new(),
            log: Vec::new(),
        }
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    pub fn my_entity(&self) -> Option<NetId> {
        self.my_entity
    }

    pub fn rtt_us(&self) -> Option<u64> {
        self.clock.best().map(|s| s.rtt_us)
    }

    pub fn server_time(&self, now_us: u64) -> Option<u64> {
        self.clock.server_time(now_us)
    }

    pub fn world_time(&self) -> Option<(u16, u32)> {
        self.world_time
    }

    pub fn weather(&self) -> Option<u32> {
        self.weather
    }

    /// Log lines produced since the last call (joins, refusals, unsupported capabilities).
    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    fn joined(&self) -> Option<PlayerId> {
        match self.phase {
            Phase::Joined { player } => Some(player),
            _ => None,
        }
    }

    fn report_once(&mut self, c: Capability, what: &str) {
        if !self.reported.contains(&c) {
            self.reported.push(c);
            self.log.push(format!("game adapter lacks {c:?}: {what}"));
        }
    }

    /// Takes one datagram from the server. Malformed packets are dropped.
    pub fn handle(&mut self, bytes: &[u8], now_us: u64) {
        if matches!(self.phase, Phase::Refused { .. } | Phase::Disconnected { .. }) {
            return;
        }
        let p = match Packet::decode(bytes) {
            Ok(p) => p,
            Err(vicemp_protocol::Error::BadProtocol(v)) if self.phase == Phase::Connecting => {
                if let Some((_, _, text)) = vicemp_protocol::decode_refuse_any_version(bytes) {
                    let text = format!("server speaks protocol {v}, we speak {}: {text}", vicemp_protocol::PROTOCOL_VERSION);
                    self.log.push(format!("refused: {text}"));
                    self.phase = Phase::Refused { reason: RefuseReason::ProtocolMismatch, text };
                }
                return;
            }
            Err(_) => return,
        };
        match (&self.phase, &p.msg) {
            (Phase::Connecting, Message::Challenge { salt }) => {
                self.salt = Some(*salt);
                self.last_hello_us = None; // answer at once
                self.last_heard_us = Some(now_us);
                return;
            }
            (Phase::Connecting, Message::Refuse { reason, text }) => {
                self.log.push(format!("refused: {reason:?}: {text}"));
                self.phase = Phase::Refused { reason: *reason, text: text.clone() };
                return;
            }
            (Phase::Connecting, Message::Welcome { player, .. }) => {
                self.conn = Connection::new(p.header.session);
                self.phase = Phase::Joined { player: *player };
                self.log.push(format!("joined as player {}", player.0));
            }
            (Phase::Connecting, _) => return,
            (Phase::Joined { .. }, _) if p.header.session != self.conn.session => {
                // A new Welcome means the server restarted our session.
                if let Message::Welcome { player, .. } = p.msg {
                    self.restart_session(p.header.session, player);
                } else {
                    return;
                }
            }
            _ => {}
        }
        self.last_heard_us = Some(now_us);
        let Some(rx) = self.conn.receive(p) else { return };
        for ev in rx.events {
            match Event::decode(&ev) {
                Ok(ev) => self.apply_event(ev),
                Err(e) => self.log.push(format!("dropped a malformed event: {e}")),
            }
        }
        match rx.msg {
            Message::Pong { t0, t1 } => self.clock.add(t0, t1, now_us),
            Message::Snapshot { server_time_us, entries } => {
                for e in entries {
                    if let Some(r) = self.entities.get_mut(&e.id) {
                        let t = server_time_us.saturating_sub(e.age_ms as u64 * 1000);
                        r.interp.push(t, e.state);
                    }
                }
            }
            Message::Bye { reason } => self.phase = Phase::Disconnected { why: format!("server said bye ({reason})") },
            _ => {}
        }
    }

    fn restart_session(&mut self, session: u32, player: PlayerId) {
        self.conn = Connection::new(session);
        self.phase = Phase::Joined { player };
        self.my_entity = None;
        self.players.clear();
        // The new session respawns what is in our interest; drop the old representations.
        let handles: Vec<GameHandle> = self.entities.values().filter_map(|e| e.handle).collect();
        self.pending_destroy.extend(handles);
        self.entities.clear();
        self.log.push(format!("session restarted as player {}", player.0));
    }

    fn apply_event(&mut self, ev: Event) {
        let me = self.joined();
        match ev {
            Event::PlayerJoined { id, name } => {
                self.players.insert(id, name);
            }
            Event::PlayerLeft { id, .. } => {
                self.players.remove(&id);
            }
            Event::EntitySpawn { id, kind, model, owner, world, state } => {
                if kind == EntityKind::Player && me.is_some() && owner == Owner::Player(me.unwrap()) {
                    self.my_entity = Some(id);
                    return;
                }
                let interp = InterpBuffer::new();
                if let Some(h) = self.entities.remove(&id).and_then(|e| e.handle) {
                    self.pending_destroy.push(h);
                }
                self.entities.insert(
                    id,
                    RemoteEntity {
                        kind,
                        model,
                        owner,
                        world,
                        interp,
                        handle: None,
                        unsupported: false,
                        shown: Some((state, SampleKind::Oldest)),
                    },
                );
            }
            Event::EntityDespawn { id } => {
                if self.my_entity == Some(id) {
                    self.my_entity = None;
                }
                // Destroyed in `poll`, where the game is available.
                if let Some(h) = self.entities.remove(&id).and_then(|e| e.handle) {
                    self.pending_destroy.push(h);
                }
            }
            Event::OwnerChanged { id, owner } => {
                if let Some(e) = self.entities.get_mut(&id) {
                    e.owner = owner;
                }
            }
            Event::WorldTime { minutes, ms_per_minute } => {
                self.world_time = Some((minutes, ms_per_minute));
                self.world_dirty = true;
            }
            Event::Weather { kind } => {
                self.weather = Some(kind);
                self.world_dirty = true;
            }
        }
    }
}

impl ClientSession {
    /// One step: resend Hello while connecting, ping, upload owned state, mirror remote
    /// entities into the game, apply world state. Returns datagrams for the server.
    pub fn poll<G: GameApi>(&mut self, now_us: u64, game: &mut G) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let started = *self.started_us.get_or_insert(now_us);
        for h in std::mem::take(&mut self.pending_destroy) {
            let _ = game.destroy_entity(h);
        }
        match self.phase {
            Phase::Refused { .. } | Phase::Disconnected { .. } => return out,
            Phase::Connecting => {
                if now_us.saturating_sub(started) > SERVER_TIMEOUT_US && self.last_heard_us.is_none() {
                    self.phase = Phase::Disconnected { why: "no answer from the server".into() };
                    return out;
                }
                if self.last_hello_us.is_none_or(|t| now_us.saturating_sub(t) >= HELLO_RESEND_US) {
                    self.last_hello_us = Some(now_us);
                    let proof = self.salt.map(|s| password_proof(&self.cfg.password, &s)).unwrap_or([0; 32]);
                    let hello = Message::Hello {
                        client_version: self.cfg.client_version,
                        name: self.cfg.name.clone(),
                        game_build: self.cfg.game_build,
                        password_proof: proof,
                    };
                    if let Ok(b) = Packet::new(hello).encode() {
                        out.push(b);
                    }
                }
                return out;
            }
            Phase::Joined { .. } => {}
        }
        if self.last_heard_us.is_some_and(|t| now_us.saturating_sub(t) > SERVER_TIMEOUT_US) {
            self.phase = Phase::Disconnected { why: "server timed out".into() };
            self.drop_all(game);
            return out;
        }

        let mut sent_something = false;
        if self.last_ping_us.is_none_or(|t| now_us.saturating_sub(t) >= PING_EVERY_US) {
            self.last_ping_us = Some(now_us);
            self.push(&mut out, Message::Ping { t0: now_us });
            sent_something = true;
        }

        let period = 1_000_000 / u64::from(self.cfg.state_rate_hz.max(1));
        if self.last_state_us.is_none_or(|t| now_us.saturating_sub(t) >= period) {
            let entries = self.owned_states(game);
            if !entries.is_empty() {
                self.last_state_us = Some(now_us);
                self.push(&mut out, Message::StateUpdate { client_time_us: now_us, entries });
                sent_something = true;
            }
        }
        if !sent_something && self.conn.has_pending_events() {
            self.push(&mut out, Message::Events);
        }

        self.mirror_entities(now_us, game);
        if std::mem::take(&mut self.world_dirty) {
            if let Some((minutes, _)) = self.world_time {
                if let Err(GameError::Unsupported(c)) = game.set_world_time(minutes) {
                    self.report_once(c, "the server's time of day is not applied");
                }
            }
            if let Some(kind) = self.weather.filter(|k| *k != 0) {
                if let Err(GameError::Unsupported(c)) = game.set_weather(kind) {
                    self.report_once(c, "the server's weather is not applied");
                }
            }
        }
        out
    }

    /// A parting Bye for when the client shuts down.
    pub fn bye(&self) -> Option<Vec<u8>> {
        self.joined()?;
        self.conn.build_detached(Message::Bye { reason: 1 }, 1).encode().ok()
    }

    fn push(&mut self, out: &mut Vec<Vec<u8>>, msg: Message) {
        if let Ok(b) = self.conn.build(msg).encode() {
            out.push(b);
        }
    }

    fn owned_states<G: GameApi>(&mut self, game: &mut G) -> Vec<(NetId, TransformState)> {
        let mut entries = Vec::new();
        let Some(me) = self.joined() else { return entries };
        if let Some(id) = self.my_entity {
            match game.local_player() {
                Ok(p) => entries.push((id, p.transform)),
                Err(GameError::Unsupported(c)) => self.report_once(c, "the local player is not sent"),
                Err(_) => {}
            }
        }
        for (id, e) in &self.entities {
            if e.owner != Owner::Player(me) || entries.len() >= vicemp_protocol::MAX_STATE_ENTRIES {
                continue;
            }
            if let Some(h) = e.handle {
                if let Ok(t) = game.read_transform(h) {
                    entries.push((*id, t));
                }
            }
        }
        entries
    }

    fn mirror_entities<G: GameApi>(&mut self, now_us: u64, game: &mut G) {
        let me = self.joined();
        let server_now = self.clock.server_time(now_us);
        let mut missing: Vec<(Capability, &'static str)> = Vec::new();
        for e in self.entities.values_mut() {
            if let Some(t) = server_now {
                if let Some(s) = e.interp.sample(t) {
                    e.shown = Some(s);
                }
            }
            let Some((state, _)) = e.shown else { continue };
            // An entity we own is simulated by our game: we read it, we do not write it.
            let owned = me.is_some_and(|p| e.owner == Owner::Player(p));
            if e.handle.is_none() && !e.unsupported {
                let made = match e.kind {
                    EntityKind::Player => {
                        game.create_remote_player(&RemotePlayerSpec { model: e.model, transform: state, name: String::new() })
                    }
                    EntityKind::Vehicle => game.create_vehicle(&VehicleSpec { model: e.model, transform: state }),
                    EntityKind::Object => game.create_object(e.model, &state),
                };
                match made {
                    Ok(h) => e.handle = Some(h),
                    Err(GameError::Unsupported(c)) => {
                        e.unsupported = true;
                        missing.push((c, "remote entities are tracked but not shown in the game"));
                    }
                    Err(_) => {} // not ready: retried on a later poll
                }
            } else if let (Some(h), false) = (e.handle, owned) {
                if let Err(GameError::Unsupported(c)) = game.write_transform(h, &state) {
                    missing.push((c, "remote entities do not move in the game"));
                }
            }
        }
        for (c, what) in missing {
            self.report_once(c, what);
        }
    }

    fn drop_all<G: GameApi>(&mut self, game: &mut G) {
        for e in std::mem::take(&mut self.entities).into_values() {
            if let Some(h) = e.handle {
                let _ = game.destroy_entity(h);
            }
        }
        self.my_entity = None;
    }
}
