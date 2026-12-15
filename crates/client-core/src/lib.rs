//! The client's multiplayer session, with no I/O and no clock of its own.
//!
//! [`ClientSession::handle`] takes one datagram from the server; [`ClientSession::poll`] runs
//! one step against the game and returns the datagrams to send. The client plugin calls `poll`
//! from its game-thread tick and moves datagrams through its network thread; simulated clients
//! (`tools/bot`, `tests/integration`) call the same code against `vicemp-game-api-mock`.
//! All of them run it as a [`SecureSession`], which seals and opens every datagram with the
//! secure channel (`vicemp-secure`) while the session underneath works on plaintext packets.
//!
//! Remote entities are mirrored through [`GameApi`]: created when they enter this client's
//! interest, moved every poll from the interpolation buffer, destroyed when they leave. When
//! the game adapter does not support a kind, the entity is still tracked as data (its state is
//! available for UI such as name tags) and the gap is reported once in [`ClientSession::take_log`].

mod secure;

pub use secure::SecureSession;

use std::collections::BTreeMap;

use vicemp_game_api::{Capability, EntityKind, GameApi, GameError, GameHandle, RemotePlayerSpec, VehicleSpec};
use vicemp_protocol::{
    Event, Message, NetId, Owner, Packet, PlayerId, RefuseReason, TransformState, Vitals, WorldId, password_proof,
};
use vicemp_transport::{ClockSync, Connection, HistoryStats, InterpBuffer, SampleKind, SnapshotHistory};

pub const HELLO_RESEND_US: u64 = 500_000;
pub const PING_EVERY_US: u64 = 1_000_000;
pub const SERVER_TIMEOUT_US: u64 = 10_000_000;
/// The local player's health is reported at most this often (the newest value wins).
pub const VITALS_EVERY_US: u64 = 100_000;
/// A remote character dead in this game while its owner says it lives is recreated after this
/// long. The wait covers a killing blow seen here before the owner's death report arrives.
pub const DEAD_GRACE_US: u64 = 3_000_000;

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
    /// Its health as its owner last reported it (player characters).
    pub vitals: Option<Vitals>,
    /// `vitals` changed and is not written into the game yet.
    vitals_dirty: bool,
    /// The health the game showed for it after our last write or read, in the game's units; a drop
    /// below this is a hit this game saw.
    seen_health: Option<u16>,
    /// Since when the game shows it dead while its owner says it lives.
    dead_here_since: Option<u64>,
}

/// Combat counters, for logs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CombatCounts {
    /// Hits on other players this game saw and reported.
    pub hits_sent: u32,
    /// Damage events the server sent and this game applied.
    pub damage_taken: u32,
    /// Health reports sent for the local player.
    pub vitals_sent: u32,
    /// Remote characters recreated after dying here while alive for their owner.
    pub recreated: u32,
    /// Server teleports this game applied.
    pub teleports: u32,
    /// Server health changes this game applied.
    pub health_set: u32,
    /// Server weapon orders this game started.
    pub weapons_given: u32,
}

/// A chat line from the server, with the sender's name resolved when it was received.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatLine {
    /// `None` for the server itself (scripts, the console).
    pub from: Option<String>,
    pub text: String,
}

/// Chat lines kept until the game side takes them.
pub const CHAT_KEEP: usize = 100;
/// Weapon orders kept while the game cannot take them yet; a newer one past this drops the oldest.
pub const MAX_PENDING_WEAPONS: usize = 16;

/// One row of the scoreboard ([`ClientSession::scoreboard`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScoreRow {
    pub id: PlayerId,
    pub name: String,
    /// Round trip in milliseconds: for this client its own clock-sync measurement (Ping/Pong), for
    /// the others what the server last reported (event 16). `None` until known.
    pub ping_ms: Option<u16>,
    /// This client's own player.
    pub me: bool,
}

pub struct ClientSession {
    cfg: ClientConfig,
    phase: Phase,
    conn: Connection,
    /// Snapshot states by entity and packet, to resolve the server's deltas.
    history: SnapshotHistory,
    clock: ClockSync,
    salt: Option<[u8; 16]>,
    started_us: Option<u64>,
    last_hello_us: Option<u64>,
    last_ping_us: Option<u64>,
    last_state_us: Option<u64>,
    last_heard_us: Option<u64>,
    /// The `t0` of the server's last Ping, answered with a Pong on the next poll.
    pong_owed: Option<u64>,
    my_entity: Option<NetId>,
    pub players: BTreeMap<PlayerId, String>,
    /// Players' pings as the server last reported them, milliseconds.
    pub pings: BTreeMap<PlayerId, u16>,
    pub entities: BTreeMap<NetId, RemoteEntity>,
    world_time: Option<(u16, u32)>,
    weather: Option<u32>,
    world_dirty: bool,
    /// Game representations to destroy on the next poll (entities that left).
    pending_destroy: Vec<GameHandle>,
    /// Damage the server told us to apply to the local player.
    pending_damage: Vec<(PlayerId, u16)>,
    /// The newest server teleport and health order not yet applied (retried while the game is
    /// not ready).
    pending_teleport: Option<[f64; 3]>,
    pending_health: Option<u16>,
    /// The server's weapon orders not applied yet, oldest first (at most [`MAX_PENDING_WEAPONS`]).
    pending_weapons: Vec<(u32, u16)>,
    chat: std::collections::VecDeque<ChatLine>,
    reported_vitals: Option<Vitals>,
    last_vitals_us: Option<u64>,
    pub combat: CombatCounts,
    reported: Vec<Capability>,
    log: Vec<String>,
}

impl ClientSession {
    pub fn new(cfg: ClientConfig) -> Self {
        Self {
            cfg,
            phase: Phase::Connecting,
            conn: Connection::new(0),
            history: SnapshotHistory::new(),
            clock: ClockSync::new(),
            salt: None,
            started_us: None,
            last_hello_us: None,
            last_ping_us: None,
            last_state_us: None,
            last_heard_us: None,
            pong_owed: None,
            my_entity: None,
            players: BTreeMap::new(),
            pings: BTreeMap::new(),
            entities: BTreeMap::new(),
            world_time: None,
            weather: None,
            world_dirty: false,
            pending_destroy: Vec::new(),
            pending_damage: Vec::new(),
            pending_teleport: None,
            pending_health: None,
            pending_weapons: Vec::new(),
            chat: std::collections::VecDeque::new(),
            reported_vitals: None,
            last_vitals_us: None,
            combat: CombatCounts::default(),
            reported: Vec::new(),
            log: Vec::new(),
        }
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// Snapshot entries resolved this session: full states, deltas, and deltas dropped because
    /// their baseline was unknown (zero unless the server breaks the protocol).
    pub fn snapshot_stats(&self) -> HistoryStats {
        self.history.stats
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

    /// Ends a session that has not joined, with `why` (the secure channel failed under it).
    pub fn abort(&mut self, why: String) {
        if self.phase == Phase::Connecting {
            self.log.push(format!("disconnected: {why}"));
            self.phase = Phase::Disconnected { why };
        }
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
                self.history = SnapshotHistory::new();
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
        let seq = p.header.seq;
        let Some(rx) = self.conn.receive(p) else { return };
        for ev in rx.events {
            match Event::decode(&ev) {
                Ok(ev) => self.apply_event(ev),
                Err(e) => self.log.push(format!("dropped a malformed event: {e}")),
            }
        }
        match rx.msg {
            Message::Pong { t0, t1 } => self.clock.add(t0, t1, now_us),
            // The server measures our round trip: answer on the next poll.
            Message::Ping { t0 } => self.pong_owed = Some(t0),
            Message::Snapshot { server_time_us, entries } => {
                // Every accepted snapshot goes through the history, also for entities not
                // spawned here: the server may use any of them as a baseline later.
                for (id, age_ms, state) in self.history.resolve(seq, &entries) {
                    if let Some(r) = self.entities.get_mut(&id) {
                        let t = server_time_us.saturating_sub(age_ms as u64 * 1000);
                        r.interp.push(t, state);
                    }
                }
            }
            Message::Bye { reason } => self.phase = Phase::Disconnected { why: format!("server said bye ({reason})") },
            _ => {}
        }
    }

    fn restart_session(&mut self, session: u32, player: PlayerId) {
        self.conn = Connection::new(session);
        self.history = SnapshotHistory::new();
        self.phase = Phase::Joined { player };
        self.my_entity = None;
        self.players.clear();
        self.pings.clear();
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
                self.pings.remove(&id);
            }
            Event::PlayerPings { entries } => {
                for (id, ms) in entries {
                    if self.players.contains_key(&id) {
                        self.pings.insert(id, ms);
                    }
                }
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
                        vitals: None,
                        vitals_dirty: false,
                        seen_health: None,
                        dead_here_since: None,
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
            Event::Vitals { id, vitals } => {
                if let Some(e) = self.entities.get_mut(&id) {
                    e.vitals = Some(vitals);
                    e.vitals_dirty = true;
                }
            }
            Event::Damage { by, amount } => self.pending_damage.push((by, amount)),
            Event::Teleport { pos } => self.pending_teleport = Some(pos),
            Event::SetHealth { health } => self.pending_health = Some(health),
            Event::GiveWeapon { weapon, amount } => {
                if self.pending_weapons.len() == MAX_PENDING_WEAPONS {
                    self.pending_weapons.remove(0);
                    self.log.push("too many weapon orders waiting for the game: dropped the oldest".into());
                }
                self.pending_weapons.push((weapon, amount));
            }
            Event::Chat { from, text } => {
                let from = from.map(|id| self.players.get(&id).cloned().unwrap_or_else(|| format!("player {}", id.0)));
                if self.chat.len() == CHAT_KEEP {
                    self.chat.pop_front();
                }
                self.chat.push_back(ChatLine { from, text });
            }
            // Client-to-server events: never from the server.
            Event::ReportVitals { .. } | Event::Hit { .. } | Event::Say { .. } => {}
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
        if let Some(t0) = self.pong_owed.take() {
            self.push(&mut out, Message::Pong { t0, t1: now_us });
            sent_something = true;
        }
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
        let hits = self.mirror_entities(now_us, game);
        for (target, amount) in hits {
            self.combat.hits_sent += 1;
            self.send_event(&Event::Hit { target, amount });
        }
        self.apply_damage(game);
        self.apply_orders(game);
        self.report_vitals(now_us, game);
        if !sent_something && self.conn.has_pending_events() {
            self.push(&mut out, Message::Events);
        }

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

    /// Every player on the server, by id, with names and pings: what a scoreboard shows. Empty
    /// before joining.
    pub fn scoreboard(&self) -> Vec<ScoreRow> {
        let Some(me) = self.joined() else { return Vec::new() };
        let own = self.rtt_us().map(|us| ((us + 500) / 1000).min(u16::MAX as u64) as u16);
        self.players
            .iter()
            .map(|(id, name)| ScoreRow {
                id: *id,
                name: name.clone(),
                ping_ms: if *id == me { own.or(self.pings.get(id).copied()) } else { self.pings.get(id).copied() },
                me: *id == me,
            })
            .collect()
    }

    /// Chat lines received since the last call, oldest first.
    pub fn take_chat(&mut self) -> Vec<ChatLine> {
        self.chat.drain(..).collect()
    }

    /// Sends a line the player typed. Blank lines and lines before joining are dropped; a line is
    /// cut to [`vicemp_protocol::MAX_SAY`] bytes. Returns whether it was queued.
    pub fn say(&mut self, text: &str) -> bool {
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        let text = text.trim();
        if text.is_empty() || self.joined().is_none() {
            return false;
        }
        self.send_event(&Event::Say { text: text.to_string() });
        true
    }

    /// A parting Bye for when the client shuts down.
    pub fn bye(&self) -> Option<Vec<u8>> {
        self.joined()?;
        self.conn.build_detached(Message::Bye { reason: 1 }, 1).encode().ok()
    }

    fn send_event(&mut self, ev: &Event) {
        match ev.encode() {
            Ok(b) => {
                if self.conn.send_event(b).is_err() {
                    self.log.push("the reliable queue to the server is full; an event was dropped".into());
                }
            }
            Err(e) => self.log.push(format!("an event did not encode: {e}")),
        }
    }

    /// Applies the damage the server forwarded to the local player.
    fn apply_damage<G: GameApi>(&mut self, game: &mut G) {
        for (by, amount) in std::mem::take(&mut self.pending_damage) {
            match game.damage_local_player(amount) {
                Ok(()) => {
                    self.combat.damage_taken += 1;
                    let who = self.players.get(&by).cloned().unwrap_or_else(|| format!("player {}", by.0));
                    self.log.push(format!("hit by {who} for {amount}"));
                }
                Err(GameError::Unsupported(c)) => self.report_once(c, "damage from other players is not applied"),
                Err(e) => self.log.push(format!("damage from player {} not applied: {e}", by.0)),
            }
        }
    }

    /// Applies the server's teleport and health orders. One that the game cannot take yet stays
    /// pending; any other failure drops it with a log line.
    fn apply_orders<G: GameApi>(&mut self, game: &mut G) {
        if let Some(pos) = self.pending_teleport {
            match game.teleport_local_player(pos) {
                Ok(()) => {
                    self.combat.teleports += 1;
                    self.log.push(format!("the server moved us to {:.1} {:.1} {:.1}", pos[0], pos[1], pos[2]));
                    self.pending_teleport = None;
                }
                Err(GameError::NotReady) => {}
                Err(GameError::Unsupported(c)) => {
                    self.report_once(c, "the server cannot move this player");
                    self.pending_teleport = None;
                }
                Err(e) => {
                    self.log.push(format!("a server teleport was not applied: {e}"));
                    self.pending_teleport = None;
                }
            }
        }
        if let Some(health) = self.pending_health {
            match game.set_local_player_health(health) {
                Ok(()) => {
                    self.combat.health_set += 1;
                    self.log.push(format!("the server set our health to {health}"));
                    self.pending_health = None;
                }
                Err(GameError::NotReady) => {}
                Err(GameError::Unsupported(c)) => {
                    self.report_once(c, "the server cannot set this player's health");
                    self.pending_health = None;
                }
                Err(e) => {
                    self.log.push(format!("a server health change was not applied: {e}"));
                    self.pending_health = None;
                }
            }
        }
        // Weapons in the order the server gave them; one the game cannot take yet holds the rest.
        while let Some(&(weapon, amount)) = self.pending_weapons.first() {
            match game.give_weapon(weapon, amount) {
                Ok(()) => {
                    self.combat.weapons_given += 1;
                    self.log.push(format!("the server gave us weapon 0x{weapon:08X} (amount {amount})"));
                }
                Err(GameError::NotReady) => break,
                Err(GameError::Unsupported(c)) => {
                    self.report_once(c, "the server cannot give this player weapons");
                    self.pending_weapons.clear();
                    break;
                }
                Err(e) => self.log.push(format!("weapon 0x{weapon:08X} was not given: {e}")),
            }
            self.pending_weapons.remove(0);
        }
    }

    /// Sends the local player's health when it changed, at most every [`VITALS_EVERY_US`].
    fn report_vitals<G: GameApi>(&mut self, now_us: u64, game: &mut G) {
        if self.my_entity.is_none() || self.last_vitals_us.is_some_and(|t| now_us.saturating_sub(t) < VITALS_EVERY_US) {
            return;
        }
        let Ok(Some(v)) = game.local_player().map(|p| p.vitals) else { return };
        if v.max == 0 || v.health > v.max || v.max > vicemp_protocol::MAX_HEALTH || self.reported_vitals == Some(v) {
            return;
        }
        if v.dead() && self.reported_vitals.is_some_and(|r| !r.dead()) {
            self.log.push("the local player died".into());
        }
        self.reported_vitals = Some(v);
        self.last_vitals_us = Some(now_us);
        self.combat.vitals_sent += 1;
        self.send_event(&Event::ReportVitals { vitals: v });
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

    /// Creates, moves and heals or hurts the game's representations; returns the hits this game
    /// saw on other players' characters.
    fn mirror_entities<G: GameApi>(&mut self, now_us: u64, game: &mut G) -> Vec<(NetId, u16)> {
        let me = self.joined();
        let mut hits = Vec::new();
        let server_now = self.clock.server_time(now_us);
        let mut missing: Vec<(Capability, &'static str)> = Vec::new();
        for (id, e) in self.entities.iter_mut() {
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
                    Ok(h) => {
                        e.handle = Some(h);
                        e.seen_health = None;
                        e.dead_here_since = None;
                        e.vitals_dirty = e.vitals.is_some();
                    }
                    Err(GameError::Unsupported(c)) => {
                        e.unsupported = true;
                        missing.push((c, "remote entities are tracked but not shown in the game"));
                    }
                    Err(_) => {} // not ready: retried on a later poll
                }
            } else if let (Some(h), false) = (e.handle, owned) {
                match game.write_transform(h, &state) {
                    Err(GameError::Unsupported(c)) => missing.push((c, "remote entities do not move in the game")),
                    // The game lost it (cleaned up, deleted by something else): make it again.
                    Err(GameError::InvalidHandle) => {
                        e.handle = None;
                        continue;
                    }
                    _ => {}
                }
                if e.kind == EntityKind::Player {
                    match sync_health(*id, e, h, now_us, game) {
                        Ok(Some(hit)) => hits.push(hit),
                        Ok(None) => {}
                        Err(GameError::Unsupported(c)) => missing.push((c, "player health is not shown or hits not seen")),
                        Err(_) => {}
                    }
                    if e.dead_here_since.is_some_and(|t| now_us.saturating_sub(t) >= DEAD_GRACE_US) {
                        self.pending_destroy.push(h);
                        e.handle = None;
                        e.dead_here_since = None;
                        self.combat.recreated += 1;
                    }
                }
            }
        }
        for (c, what) in missing {
            self.report_once(c, what);
        }
        hits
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

/// Brings a remote player character's health in this game in line with its owner's report, and
/// returns a hit when the game shows it lower than we left it.
///
/// The game's health scale for the character may differ from the owner's (a ped's maximum is not
/// a player's), so values are scaled between the two maxima both ways.
fn sync_health<G: GameApi>(
    id: NetId,
    e: &mut RemoteEntity,
    h: GameHandle,
    now_us: u64,
    game: &mut G,
) -> vicemp_game_api::GameResult<Option<(NetId, u16)>> {
    let Some(owner) = e.vitals else { return Ok(None) };
    let here = game.entity_vitals(h)?;
    if e.vitals_dirty {
        let want = scale(owner.health, owner.max, here.max);
        let after = if want != here.health { game.set_entity_health(h, want)? } else { here };
        e.vitals_dirty = false;
        e.seen_health = Some(after.health);
        // Dead here, alive for its owner (respawned, or survived a blow that killed it here): a
        // dead ped is not brought back by health, so it is made again at once.
        e.dead_here_since = (after.health == 0 && !owner.dead()).then_some(now_us.saturating_sub(DEAD_GRACE_US));
        return Ok(None);
    }
    let mut hit = None;
    if let Some(seen) = e.seen_health {
        if here.health < seen && !owner.dead() {
            let amount = scale(seen - here.health, here.max, owner.max).max(1);
            hit = Some((id, amount));
        }
    }
    e.seen_health = Some(here.health);
    if here.health == 0 && !owner.dead() {
        e.dead_here_since.get_or_insert(now_us);
    } else {
        e.dead_here_since = None;
    }
    Ok(hit)
}

/// `v` of `from_max` on a scale of `to_max`, rounded.
fn scale(v: u16, from_max: u16, to_max: u16) -> u16 {
    if from_max == 0 || from_max == to_max {
        return v.min(to_max);
    }
    ((v as u32 * to_max as u32 + from_max as u32 / 2) / from_max as u32).min(to_max as u32) as u16
}

#[cfg(test)]
mod tests {
    use super::scale;

    #[test]
    fn scales_between_maxima() {
        assert_eq!(scale(150, 200, 200), 150);
        assert_eq!(scale(100, 200, 150), 75);
        assert_eq!(scale(75, 150, 200), 100);
        assert_eq!(scale(1, 200, 100), 1, "rounds half up");
        assert_eq!(scale(0, 200, 150), 0);
        assert_eq!(scale(300, 200, 200), 200, "never above the maximum");
    }
}
