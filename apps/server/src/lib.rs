//! The ViceMP dedicated server core. [`Server`] does no I/O and reads no clock: [`Server::handle`]
//! takes one datagram, [`Server::tick`] runs one server tick, and both return the datagrams to
//! send. `main.rs` wires it to a UDP socket; tests drive it directly with simulated clients.
//!
//! Authority (ARCHITECTURE.md §5): the server owns sessions, player ids, the entity registry,
//! ownership and interest, the world clock and weather. Clients simulate the entities they own
//! and send their state; the server accepts state only from an entity's owner, validates every
//! field, and never simulates physics.

pub mod config;

use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::BuildHasher;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

use vicemp_entities::{Change, InterestGrid, Registry};
use vicemp_protocol::{
    EntityKind, Event, MAX_CHAT, MAX_COORD, MAX_HEALTH, MAX_PACKET, MAX_PING_ENTRIES, MAX_SNAPSHOT_ENTRIES, MAX_WEAPON_AMOUNT,
    Message, NetId, Owner, PROTOCOL_VERSION, Packet, PlayerId, RefuseReason, ServerInfo, TransformState, Vitals, WorldId,
    decode_query_any_version, leave_reason, password_proof, peek_protocol,
};
use vicemp_scripting::{Action, PlayerView, ScriptHost};
use vicemp_transport::{Baselines, Connection, RttEstimator, TokenBucket};

pub use config::{Config, MoveAction};

/// Clients must match the server's major and minor version.
pub const VERSION: [u16; 3] = [0, 3, 0];
/// World time is re-sent this often so clocks do not drift.
pub const WORLD_TIME_EVERY_US: u64 = 30_000_000;
/// Each player is sent a Ping this often; its Pong measures the round trip.
pub const PING_EVERY_US: u64 = 1_000_000;
/// Orphaned entities are offered to nearby players this often.
pub const MIGRATE_EVERY_US: u64 = 1_000_000;
/// A character may land this close to where the server teleported it, metres, however far away.
const TELEPORT_LANDING_M: f64 = 10.0;
/// After coming back to life a character may appear anywhere for this long (a respawn moves it).
const RESPAWN_GRACE_US: u64 = 5_000_000;
/// Movement warnings are logged at most this often per player; all are counted.
const MOVE_LOG_EVERY_US: u64 = 5_000_000;
/// A report matching a server health order can be exempt from observations for this long.
const HEALTH_ORDER_GRACE_US: u64 = 5_000_000;
/// Snapshot priority: an entity this far away gains half as much priority per tick as one at
/// the player's feet (metres). See `send_snapshots`.
const PRIORITY_HALF_AT_M: f64 = 50.0;
/// Most addresses holding a Challenge at once; the oldest is forgotten past this.
const MAX_PENDING: usize = 256;

pub type Out = Vec<(SocketAddr, Vec<u8>)>;

struct Player {
    id: PlayerId,
    name: String,
    addr: SocketAddr,
    conn: Connection,
    last_heard_us: u64,
    packets: TokenBucket,
    send_budget: TokenBucket,
    entity: NetId,
    world: WorldId,
    /// Entities this player has been sent an EntitySpawn for (besides its own).
    visible: BTreeSet<NetId>,
    /// Snapshot priority of each visible entity: grows every tick, faster when near, and drops to
    /// 0 when the entity is sent, so far entities wait longer but never forever.
    priority: HashMap<NetId, f64>,
    /// Entity states this player acknowledged, so snapshots can carry deltas from them.
    baselines: Baselines,
    /// Dropped at the end of the current call (reliable queue overflow).
    kick: bool,
    /// Its character's health as it last reported it.
    vitals: Option<Vitals>,
    /// Hits it may still claim (`combat.max_hits_per_second`).
    hits: TokenBucket,
    /// Who last dealt it accepted damage and when the server received the hit.
    last_hit: Option<(PlayerId, u64)>,
    /// Health points this character can gain before the server flags it.
    health_gains: TokenBucket,
    /// The last server health order, with the time its exemption expires.
    health_order: Option<(u16, u64)>,
    /// Metres its character may still move (`movement.max_speed`, a second's worth at most).
    moves: TokenBucket,
    /// Where the server last teleported it, until it lands there.
    teleport_to: Option<[f64; 3]>,
    /// Until then its character may jump anywhere (it just came back to life).
    respawn_until_us: u64,
    last_move_log_us: Option<u64>,
    /// Chat lines it may still send (`[chat]`).
    chat: TokenBucket,
    /// The server time in the last Ping sent to it, until its Pong comes back.
    ping_t0: Option<u64>,
    last_ping_us: u64,
    /// Its round trip, from its Pongs to the server's Pings.
    rtt: RttEstimator,
}

impl Player {
    /// Its smoothed round trip, milliseconds, saturating at `u16::MAX`.
    fn ping_ms(&self) -> Option<u16> {
        self.rtt.srtt_us().map(|us| ((us + 500) / 1000).min(u16::MAX as u64) as u16)
    }
}

/// One entry of the ban list: a name, an address, or both, refused at join.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Ban {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<IpAddr>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

impl Ban {
    fn matches(&self, name: &str, addr: IpAddr) -> bool {
        (!self.name.is_empty() && self.name.eq_ignore_ascii_case(name)) || self.address == Some(addr)
    }
}

struct Pending {
    salt: [u8; 16],
    since_us: u64,
}

/// Counters, logged periodically by `main.rs`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Metrics {
    pub packets_in: u64,
    pub packets_out: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub malformed: u64,
    pub rate_limited: u64,
    pub rejected_updates: u64,
    pub refused: u64,
    pub joins: u64,
    pub leaves: u64,
    pub hits_forwarded: u64,
    pub hits_rejected: u64,
    pub hits_rate_limited: u64,
    /// Health reports above the configured gain allowance; still accepted.
    pub rapid_health_gains: u64,
    pub deaths: u64,
    pub chat_lines: u64,
    pub queries: u64,
    /// Moves of a character faster than `movement.max_speed`.
    pub too_fast: u64,
}

/// Traffic per second over one metrics window ([`Server::end_metrics_window`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rates {
    /// The window's length.
    pub seconds: f64,
    pub packets_in: f64,
    pub packets_out: f64,
    pub bytes_in: f64,
    pub bytes_out: f64,
}

/// How long server ticks took over one metrics window. The server reads no clock, so the caller
/// (`main.rs`) measures each call to [`Server::tick`] and passes the result in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TickStats {
    pub ticks: u64,
    pub mean_us: u64,
    pub max_us: u64,
}

/// The console's built-in commands, printed by `help` and for an unknown command.
pub const CONSOLE_HELP: &str = "commands: help, status, players, say <text>, kick <id> [reason], ban <id> [reason], \
unban <name|address>, bans, allow <name>, disallow <name>, allowlist, tp <id> <x> <y> <z>|<to-id>, health <id> <value>, \
weapon <id> <0xhash> [amount], world <id> <n>, resources, start|stop|restart <resource>, quit; and those resources add";

/// Table sizes from [`Server::sizes`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sizes {
    pub players: usize,
    pub addresses: usize,
    /// Addresses holding a password Challenge.
    pub pending: usize,
    pub entities: usize,
    /// Entity spawns sent, summed over players.
    pub visible: usize,
    /// Snapshot priorities kept, summed over players.
    pub priorities: usize,
    /// Acknowledged snapshot baselines kept, summed over players.
    pub baselines: usize,
}

/// Why the server turned down a reported hit (logged at debug level, counted in metrics).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitRefused {
    PvpOff,
    NotAPlayer,
    OwnCharacter,
    NotInView,
    OtherWorld,
    OutOfRange,
    TargetDead,
    AttackerDead,
    TooMuchDamage,
    RateLimited,
    /// A script's `playerHit` handler returned false.
    Script,
}

fn leave_text(reason: u8) -> &'static str {
    match reason {
        leave_reason::QUIT => "quit",
        leave_reason::TIMEOUT => "timeout",
        leave_reason::KICKED => "kicked",
        leave_reason::REPLACED => "replaced",
        _ => "unknown",
    }
}

pub struct Server {
    cfg: Config,
    players: BTreeMap<PlayerId, Player>,
    by_addr: HashMap<SocketAddr, PlayerId>,
    pending: HashMap<SocketAddr, Pending>,
    hellos: TokenBucket,
    queries: TokenBucket,
    registry: Registry,
    hasher: RandomState,
    nonce: u64,
    required_build: Option<[u8; 8]>,
    /// World clock: minutes since midnight at `clock_base_us`.
    clock_minutes: u16,
    clock_base_us: Option<u64>,
    last_world_time_us: u64,
    last_migrate_us: u64,
    last_pings_us: u64,
    /// The weather sent to players (config, then scripts).
    weather: u32,
    scripts: Option<ScriptHost>,
    resource_dir: Option<PathBuf>,
    bans: Vec<Ban>,
    bans_changed: bool,
    /// Names that may join when `server.allowlist` is set (compared ignoring ASCII case).
    allowlist: Vec<String>,
    allowlist_changed: bool,
    /// The first time the server was called with.
    started_us: Option<u64>,
    /// Where the current metrics window started, and the counters then.
    window_start: Option<(u64, Metrics)>,
    /// The last finished metrics window.
    last_window: Option<(Rates, TickStats)>,
    /// The next `[spawn]` point to use.
    next_spawn: usize,
    pub metrics: Metrics,
}

impl Server {
    pub fn new(cfg: Config) -> Result<Self, String> {
        cfg.validate()?;
        let cfg_weather = cfg.weather()?;
        let hellos = TokenBucket::new(cfg.network.max_hellos_per_second as f64, cfg.network.max_hellos_per_second as f64);
        let queries = TokenBucket::new(cfg.query.per_second as f64, cfg.query.per_second as f64);
        Ok(Self {
            queries,
            required_build: cfg.required_build(),
            clock_minutes: cfg.start_minutes()?,
            registry: Registry::new(cfg.world.max_entities),
            cfg,
            players: BTreeMap::new(),
            by_addr: HashMap::new(),
            pending: HashMap::new(),
            hellos,
            hasher: RandomState::new(),
            nonce: 0,
            clock_base_us: None,
            last_world_time_us: 0,
            last_migrate_us: 0,
            last_pings_us: 0,
            weather: cfg_weather,
            scripts: None,
            resource_dir: None,
            bans: Vec::new(),
            bans_changed: false,
            allowlist: Vec::new(),
            allowlist_changed: false,
            started_us: None,
            window_start: None,
            last_window: None,
            next_spawn: 0,
            metrics: Metrics::default(),
        })
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    pub fn player_count(&self) -> usize {
        self.players.len()
    }

    pub fn players(&self) -> impl Iterator<Item = (PlayerId, &str)> {
        self.players.values().map(|p| (p.id, p.name.as_str()))
    }

    /// A player's round trip in milliseconds: the server's Pings to its client and the Pongs back,
    /// smoothed (`None` before the first Pong, or for no such player).
    pub fn ping(&self, id: PlayerId) -> Option<u16> {
        self.players.get(&id)?.ping_ms()
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// How many items each of the server's tables holds, to catch leaks in long runs.
    pub fn sizes(&self) -> Sizes {
        Sizes {
            players: self.players.len(),
            addresses: self.by_addr.len(),
            pending: self.pending.len(),
            entities: self.registry.len(),
            visible: self.players.values().map(|p| p.visible.len()).sum(),
            priorities: self.players.values().map(|p| p.priority.len()).sum(),
            baselines: self.players.values().map(|p| p.baselines.len()).sum(),
        }
    }

    fn random_u64(&mut self) -> u64 {
        self.nonce = self.nonce.wrapping_add(1);
        self.hasher.hash_one(self.nonce)
    }

    fn salt(&mut self) -> [u8; 16] {
        let (a, b) = (self.random_u64(), self.random_u64());
        let mut s = [0u8; 16];
        s[..8].copy_from_slice(&a.to_le_bytes());
        s[8..].copy_from_slice(&b.to_le_bytes());
        s
    }

    fn session_id(&mut self) -> u32 {
        loop {
            let v = self.random_u64() as u32;
            if v != 0 {
                return v;
            }
        }
    }

    /// World clock minutes now.
    pub fn world_minutes(&self, now_us: u64) -> u16 {
        let ms = self.cfg.world.ms_per_minute as u64;
        match (self.clock_base_us, ms) {
            (Some(base), ms) if ms > 0 => {
                let passed = now_us.saturating_sub(base) / 1000 / ms;
                ((self.clock_minutes as u64 + passed) % (24 * 60)) as u16
            }
            _ => self.clock_minutes,
        }
    }

    /// Creates a server-held entity (the server-side API scripting will build on). It is
    /// offered to the nearest player within the interest radius, whose game then simulates it.
    pub fn spawn_entity(
        &mut self,
        kind: EntityKind,
        model: u32,
        world: WorldId,
        state: TransformState,
        now_us: u64,
    ) -> Option<NetId> {
        if kind == EntityKind::Player {
            return None; // characters belong to connections
        }
        self.registry.create(kind, model, Owner::Server, world, state, now_us)
    }

    /// One datagram from `from`.
    pub fn handle(&mut self, from: SocketAddr, bytes: &[u8], now_us: u64) -> Out {
        self.clock_base_us.get_or_insert(now_us);
        self.started_us.get_or_insert(now_us);
        self.metrics.packets_in += 1;
        self.metrics.bytes_in += bytes.len() as u64;
        let mut out = Out::new();
        if bytes.len() > MAX_PACKET {
            self.metrics.malformed += 1;
            return out;
        }
        if let Some(token) = decode_query_any_version(bytes) {
            self.query(from, token, now_us, &mut out);
            self.count_out(&out);
            return out;
        }
        if let Some(&id) = self.by_addr.get(&from) {
            let p = self.players.get_mut(&id).expect("indexed");
            if !p.packets.try_take(now_us, 1.0) {
                self.metrics.rate_limited += 1;
                return out;
            }
            match Packet::decode(bytes) {
                Ok(packet) => self.on_player_packet(id, packet, now_us, &mut out),
                Err(_) => self.metrics.malformed += 1,
            }
        } else {
            if !self.hellos.try_take(now_us, 1.0) {
                self.metrics.rate_limited += 1;
                return out;
            }
            match peek_protocol(bytes) {
                None => self.metrics.malformed += 1,
                Some(v) if v != PROTOCOL_VERSION => {
                    let text = format!("this server speaks ViceMP protocol {PROTOCOL_VERSION}; you have {v}");
                    self.refuse(from, RefuseReason::ProtocolMismatch, &text, &mut out);
                }
                Some(_) => match Packet::decode(bytes) {
                    Ok(Packet { msg: hello @ Message::Hello { .. }, .. }) => self.hello(from, hello, now_us, &mut out),
                    Ok(_) => {} // not joined: only Hello is answered
                    Err(_) => self.metrics.malformed += 1,
                },
            }
        }
        self.apply_script_actions(now_us, &mut out);
        self.flush_kicks(now_us, &mut out);
        self.count_out(&out);
        out
    }

    /// Answers a server-browser Query with [`ServerInfo`], cut to fit [`vicemp_protocol::QUERY_LEN`]
    /// so the answer is never bigger than the question.
    fn query(&mut self, from: SocketAddr, token: u32, now_us: u64, out: &mut Out) {
        if !self.cfg.query.enabled {
            return;
        }
        if !self.queries.try_take(now_us, 1.0) {
            self.metrics.rate_limited += 1;
            return;
        }
        self.metrics.queries += 1;
        let info = ServerInfo {
            token,
            version: VERSION,
            password: !self.cfg.server.password.is_empty(),
            players: self.players.len() as u16,
            max_players: self.cfg.server.max_players,
            required_build: self.required_build.unwrap_or_default(),
            name: self.cfg.server.name.clone(),
            names: if self.cfg.query.player_names { self.players.values().map(|p| p.name.clone()).collect() } else { vec![] },
        }
        .fit();
        if let Ok(b) = Packet::new(Message::Info(info)).encode() {
            debug_assert!(b.len() <= vicemp_protocol::QUERY_LEN);
            out.push((from, b));
        }
    }

    fn count_out(&mut self, out: &Out) {
        self.metrics.packets_out += out.len() as u64;
        self.metrics.bytes_out += out.iter().map(|(_, b)| b.len() as u64).sum::<u64>();
    }

    fn refuse(&mut self, to: SocketAddr, reason: RefuseReason, text: &str, out: &mut Out) {
        self.metrics.refused += 1;
        tracing::info!(%to, ?reason, text, "refused");
        if let Ok(b) = Packet::new(Message::Refuse { reason, text: text.into() }).encode() {
            out.push((to, b));
        }
    }

    fn hello(&mut self, from: SocketAddr, hello: Message, now_us: u64, out: &mut Out) {
        let Message::Hello { client_version, name, game_build, password_proof: proof } = hello else { return };
        if client_version[..2] != VERSION[..2] {
            let text = format!(
                "server is ViceMP {}.{}; your client is {}.{}",
                VERSION[0], VERSION[1], client_version[0], client_version[1]
            );
            return self.refuse(from, RefuseReason::ClientVersion, &text, out);
        }
        if let Some(required) = self.required_build {
            if game_build != required {
                let text = format!(
                    "this server requires game build {}; yours is {}",
                    vicemp_protocol::format_build_id(&required),
                    vicemp_protocol::format_build_id(&game_build)
                );
                return self.refuse(from, RefuseReason::GameBuildMismatch, &text, out);
            }
        }
        if !self.cfg.server.password.is_empty() {
            if proof == [0; 32] || !self.pending.contains_key(&from) {
                let salt = match self.pending.get(&from) {
                    Some(p) => p.salt,
                    None => {
                        if self.pending.len() >= MAX_PENDING {
                            if let Some(oldest) = self.pending.iter().min_by_key(|(_, p)| p.since_us).map(|(a, _)| *a) {
                                self.pending.remove(&oldest);
                            }
                        }
                        let salt = self.salt();
                        self.pending.insert(from, Pending { salt, since_us: now_us });
                        salt
                    }
                };
                if let Ok(b) = Packet::new(Message::Challenge { salt }).encode() {
                    out.push((from, b));
                }
                return;
            }
            let pending = self.pending.remove(&from).expect("checked");
            if password_proof(&self.cfg.server.password, &pending.salt) != proof {
                return self.refuse(from, RefuseReason::BadPassword, "wrong password", out);
            }
        }
        let name = name.trim().to_owned();
        if !valid_name(&name) {
            return self.refuse(from, RefuseReason::BadName, "names are 1-32 letters, digits, spaces or _-.[]", out);
        }
        if let Some(b) = self.bans.iter().find(|b| b.matches(&name, from.ip())) {
            let text = if b.reason.is_empty() {
                "you are banned from this server".to_string()
            } else {
                format!("you are banned: {}", b.reason)
            };
            return self.refuse(from, RefuseReason::Banned, &text, out);
        }
        if self.allowlist_enabled() && !self.allowlist.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
            return self.refuse(from, RefuseReason::NotAllowed, "this server only lets in players on its allowlist", out);
        }
        if self.players.values().any(|p| p.name.eq_ignore_ascii_case(&name)) {
            return self.refuse(from, RefuseReason::NameTaken, "that name is in use", out);
        }
        let per_address = self.cfg.network.max_players_per_address as usize;
        if per_address > 0 && self.players.values().filter(|p| p.addr.ip() == from.ip()).count() >= per_address {
            let text = format!("this server allows {per_address} player(s) from one address");
            return self.refuse(from, RefuseReason::TooManyFromAddress, &text, out);
        }
        let Some(id) = (1..=self.cfg.server.max_players).map(PlayerId).find(|id| !self.players.contains_key(id)) else {
            return self.refuse(from, RefuseReason::ServerFull, "the server is full", out);
        };
        self.sync_script_view();
        if let Some(scripts) = self.scripts.as_mut() {
            let verdict = scripts.allow_connect(&name, &from.ip().to_string());
            self.apply_script_actions(now_us, out);
            if let Err(why) = verdict {
                return self.refuse(from, RefuseReason::Refused, &why, out);
            }
        }
        let Some(entity) =
            self.registry.create(EntityKind::Player, 0, Owner::Player(id), WorldId(0), TransformState::default(), now_us)
        else {
            return self.refuse(from, RefuseReason::ServerFull, "the server has no room for more entities", out);
        };
        self.join(id, name, from, entity, now_us, out);
    }

    fn join(&mut self, id: PlayerId, name: String, addr: SocketAddr, entity: NetId, now_us: u64, out: &mut Out) {
        let combat = &self.cfg.combat;
        let hit_rate = combat.max_hits_per_second;
        let hit_burst = if combat.hit_burst == 0 { hit_rate } else { combat.hit_burst };
        let health_gain_rate = f64::from(combat.max_health_gain_per_second);
        let session = self.session_id();
        let net = &self.cfg.network;
        let mut p = Player {
            id,
            name: name.clone(),
            addr,
            conn: Connection::new(session),
            last_heard_us: now_us,
            packets: TokenBucket::new(net.max_packets_per_second as f64, net.max_packets_per_second as f64),
            send_budget: TokenBucket::new(net.max_send_bytes_per_second as f64, net.max_send_bytes_per_second as f64),
            entity,
            world: WorldId(0),
            visible: BTreeSet::new(),
            priority: HashMap::new(),
            baselines: Baselines::new(),
            kick: false,
            vitals: None,
            hits: TokenBucket::new(f64::from(hit_rate), f64::from(hit_burst)),
            last_hit: None,
            health_gains: TokenBucket::new(health_gain_rate, health_gain_rate),
            health_order: None,
            chat: TokenBucket::new(self.cfg.chat.lines_per_second, self.cfg.chat.burst as f64),
            moves: move_bucket(self.cfg.movement.max_speed),
            teleport_to: None,
            respawn_until_us: 0,
            last_move_log_us: None,
            ping_t0: None,
            last_ping_us: now_us,
            rtt: RttEstimator::new(),
        };
        let me = self.registry.get(entity).expect("just created");
        let mut events = vec![Event::EntitySpawn {
            id: entity,
            kind: EntityKind::Player,
            model: me.model,
            owner: me.owner,
            world: me.world,
            state: me.state,
        }];
        events.extend(self.players.values().map(|o| Event::PlayerJoined { id: o.id, name: o.name.clone() }));
        events.push(Event::PlayerJoined { id, name: name.clone() });
        events.push(Event::WorldTime { minutes: self.world_minutes(now_us), ms_per_minute: self.cfg.world.ms_per_minute });
        if self.weather != 0 {
            events.push(Event::Weather { kind: self.weather });
        }
        if !self.cfg.spawn.points.is_empty() {
            let pos = self.cfg.spawn.points[self.next_spawn % self.cfg.spawn.points.len()];
            self.next_spawn = self.next_spawn.wrapping_add(1);
            events.push(Event::Teleport { pos });
            p.teleport_to = Some(pos);
        }
        // Validated at load: each line fits a Chat event.
        events.extend(self.cfg.motd_lines().map(|line| Event::Chat { from: None, text: line.to_string() }));
        for ev in events {
            queue(&mut p, &ev);
        }
        let welcome = Message::Welcome {
            player: id,
            tick_rate: self.cfg.server.tick_rate,
            server_time_us: now_us,
            max_players: self.cfg.server.max_players,
        };
        send(&mut p, welcome, out);
        for other in self.players.values_mut() {
            queue(other, &Event::PlayerJoined { id, name: name.clone() });
        }
        tracing::info!(player = id.0, %addr, name, "joined");
        self.metrics.joins += 1;
        self.by_addr.insert(addr, id);
        self.players.insert(id, p);
        if self.scripts.is_some() {
            self.sync_script_view();
            self.scripts.as_mut().expect("checked").player_joined(id.0, &name);
            self.apply_script_actions(now_us, out);
        }
    }

    fn on_player_packet(&mut self, id: PlayerId, packet: Packet, now_us: u64, out: &mut Out) {
        let p = self.players.get_mut(&id).expect("indexed");
        if let Message::Hello { .. } = packet.msg {
            if !p.conn.heard_from_peer() {
                // Our Welcome was lost: resend it on the same session.
                let welcome = Message::Welcome {
                    player: id,
                    tick_rate: self.cfg.server.tick_rate,
                    server_time_us: now_us,
                    max_players: self.cfg.server.max_players,
                };
                send(p, welcome, out);
            } else {
                // The client restarted: drop the old session, then treat it as a new join.
                let addr = p.addr;
                self.leave(id, leave_reason::REPLACED, now_us);
                self.hello(addr, packet.msg, now_us, out);
            }
            return;
        }
        if packet.header.session != p.conn.session {
            return;
        }
        p.last_heard_us = now_us;
        let rx = p.conn.receive(packet);
        for seq in p.conn.take_acked() {
            p.baselines.acked(seq);
        }
        let Some(rx) = rx else { return };
        for bytes in &rx.events {
            match Event::decode(bytes) {
                Ok(ev) => self.on_client_event(id, ev, now_us, out),
                Err(_) => self.metrics.malformed += 1,
            }
        }
        let Some(p) = self.players.get_mut(&id) else { return };
        match rx.msg {
            Message::Ping { t0 } => send(p, Message::Pong { t0, t1: now_us }, out),
            // The answer to our own Ping: only the one outstanding, so a client cannot make up a
            // round trip from a time it guessed.
            Message::Pong { t0, .. } if p.ping_t0 == Some(t0) && now_us >= t0 => {
                p.ping_t0 = None;
                p.rtt.sample(now_us - t0);
            }
            Message::StateUpdate { entries, .. } if rx.newest => {
                let own = p.entity;
                for (eid, state) in entries {
                    if eid == own {
                        match self.check_move(id, own, state.pos, now_us) {
                            Move::Keep => {}
                            Move::Ignore => {
                                self.metrics.rejected_updates += 1;
                                continue;
                            }
                            Move::Kick => {
                                self.kick(id, "moving too fast", now_us, out);
                                return;
                            }
                        }
                    }
                    if self.registry.apply_update(id, eid, state, now_us).is_err() {
                        self.metrics.rejected_updates += 1;
                    }
                }
            }
            Message::Bye { .. } => self.leave(id, leave_reason::QUIT, now_us),
            _ => {}
        }
    }

    /// A reliable event from a joined client. Events meant for the other direction are dropped.
    fn on_client_event(&mut self, from: PlayerId, ev: Event, now_us: u64, out: &mut Out) {
        // A script may have kicked or banned the sender over an earlier event of the same packet.
        if !self.players.contains_key(&from) {
            return;
        }
        match ev {
            Event::ReportVitals { vitals } => self.report_vitals(from, vitals, now_us),
            Event::Say { text } => {
                self.say(from, text, now_us);
                // What scripts did about this line comes before the answer to the next one.
                self.apply_script_actions(now_us, out);
            }
            Event::Hit { target, amount } => match self.check_hit(from, target, amount, now_us) {
                Ok(victim) => {
                    self.metrics.hits_forwarded += 1;
                    let v = self.players.get_mut(&victim).expect("checked");
                    v.last_hit = Some((from, now_us));
                    queue(v, &Event::Damage { by: from, amount });
                }
                Err(why) => {
                    self.metrics.hits_rejected += 1;
                    if why == HitRefused::RateLimited {
                        self.metrics.hits_rate_limited += 1;
                    }
                    tracing::debug!(player = from.0, target = target.0, amount, ?why, "hit refused");
                }
            },
            _ => {}
        }
    }

    /// A chat line from a player: a `/command` for resources, or a line for everyone.
    fn say(&mut self, from: PlayerId, text: String, now_us: u64) {
        let Some(p) = self.players.get_mut(&from) else { return };
        if !p.chat.try_take(now_us, 1.0) {
            self.metrics.rate_limited += 1;
            queue(p, &Event::Chat { from: None, text: "you are sending messages too fast".into() });
            return;
        }
        let name = p.name.clone();
        if let Some(command) = text.strip_prefix('/') {
            let words: Vec<String> = command.split_whitespace().map(str::to_string).collect();
            let Some((cmd, args)) = words.split_first() else { return };
            tracing::info!(target: "chat", player = from.0, "{name}: /{command}");
            self.sync_script_view();
            let handled = self.scripts.as_mut().is_some_and(|s| s.player_command(from.0, cmd, args));
            if !handled {
                let p = self.players.get_mut(&from).expect("present");
                queue(p, &Event::Chat { from: None, text: format!("unknown command /{cmd}") });
            }
            return;
        }
        if !self.cfg.chat.enabled {
            let p = self.players.get_mut(&from).expect("present");
            queue(p, &Event::Chat { from: None, text: "chat is off on this server".into() });
            return;
        }
        if self.scripts.is_some() {
            self.sync_script_view();
            if !self.scripts.as_mut().expect("checked").allow_chat(from.0, &text) {
                return;
            }
        }
        tracing::info!(target: "chat", player = from.0, "{name}: {text}");
        self.metrics.chat_lines += 1;
        for o in self.players.values_mut() {
            queue(o, &Event::Chat { from: Some(from), text: text.clone() });
        }
    }

    /// A chat line from the server to one player or everyone.
    pub fn send_message(&mut self, to: Option<PlayerId>, text: &str) -> Result<(), String> {
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        let text = text.trim();
        if text.is_empty() {
            return Err("empty message".into());
        }
        if text.len() > MAX_CHAT {
            return Err(format!("messages are at most {MAX_CHAT} bytes"));
        }
        let ev = Event::Chat { from: None, text: text.to_string() };
        match to {
            Some(id) => queue(self.players.get_mut(&id).ok_or_else(|| format!("no player {}", id.0))?, &ev),
            None => self.players.values_mut().for_each(|p| queue(p, &ev)),
        }
        tracing::info!(target: "chat", to = to.map(|p| p.0), "server: {text}");
        Ok(())
    }

    /// Moves a player to another world; it then sees only entities in that world.
    pub fn set_player_world(&mut self, id: PlayerId, world: u16) -> Result<(), String> {
        let p = self.players.get(&id).ok_or_else(|| format!("no player {}", id.0))?;
        self.registry.set_world(p.entity, WorldId(world));
        Ok(())
    }

    /// Bans a player's name and address and kicks them.
    pub fn ban(&mut self, id: PlayerId, reason: &str, now_us: u64, out: &mut Out) -> Result<(), String> {
        let p = self.players.get(&id).ok_or_else(|| format!("no player {}", id.0))?;
        let ban = Ban { name: p.name.clone(), address: Some(p.addr.ip()), reason: reason.to_string() };
        tracing::info!(player = id.0, name = ban.name, address = %p.addr.ip(), reason, "banned");
        self.bans.push(ban);
        self.bans_changed = true;
        self.kick(id, if reason.is_empty() { "banned" } else { reason }, now_us, out);
        Ok(())
    }

    /// Removes every ban on `who` (a name or an address). How many were removed.
    pub fn unban(&mut self, who: &str) -> usize {
        let addr: Option<IpAddr> = who.parse().ok();
        let before = self.bans.len();
        self.bans.retain(|b| !(b.name.eq_ignore_ascii_case(who) || (addr.is_some() && b.address == addr)));
        let removed = before - self.bans.len();
        self.bans_changed |= removed > 0;
        removed
    }

    /// The ban list, as loaded and changed since.
    pub fn bans(&self) -> &[Ban] {
        &self.bans
    }

    /// Replaces the ban list (read from the ban file at start).
    pub fn set_bans(&mut self, bans: Vec<Ban>) {
        self.bans = bans;
    }

    /// Whether the ban list changed since the last call (so `main.rs` writes the file).
    pub fn take_bans_changed(&mut self) -> bool {
        std::mem::take(&mut self.bans_changed)
    }

    /// Whether only names on the allowlist may join (`server.allowlist` is set).
    pub fn allowlist_enabled(&self) -> bool {
        !self.cfg.server.allowlist.is_empty()
    }

    /// The allowlist, as loaded and changed since.
    pub fn allowlist(&self) -> &[String] {
        &self.allowlist
    }

    /// Replaces the allowlist (read from the allowlist file at start). Every entry must be a valid
    /// player name; duplicates (ignoring ASCII case) are dropped.
    pub fn set_allowlist(&mut self, names: Vec<String>) -> Result<(), String> {
        let mut list: Vec<String> = Vec::with_capacity(names.len());
        for name in names {
            if !valid_name(&name) {
                return Err(format!("{name:?} is not a valid player name"));
            }
            if !list.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                list.push(name);
            }
        }
        self.allowlist = list;
        Ok(())
    }

    /// Adds a name to the allowlist. `Ok(false)` when it was already there.
    pub fn allow(&mut self, name: &str) -> Result<bool, String> {
        if !self.allowlist_enabled() {
            return Err("the allowlist is off; set server.allowlist in server.toml to use it".into());
        }
        if !valid_name(name) {
            return Err(format!("{name:?} is not a valid player name"));
        }
        if self.allowlist.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            return Ok(false);
        }
        self.allowlist.push(name.to_string());
        self.allowlist_changed = true;
        tracing::info!(name, "allowed");
        Ok(true)
    }

    /// Removes a name from the allowlist. `Ok(false)` when it was not there. A player of that name
    /// who is joined stays joined.
    pub fn disallow(&mut self, name: &str) -> Result<bool, String> {
        if !self.allowlist_enabled() {
            return Err("the allowlist is off; set server.allowlist in server.toml to use it".into());
        }
        let before = self.allowlist.len();
        self.allowlist.retain(|n| !n.eq_ignore_ascii_case(name));
        let removed = self.allowlist.len() < before;
        self.allowlist_changed |= removed;
        if removed {
            tracing::info!(name, "disallowed");
        }
        Ok(removed)
    }

    /// Whether the allowlist changed since the last call (so `main.rs` writes the file).
    pub fn take_allowlist_changed(&mut self) -> bool {
        std::mem::take(&mut self.allowlist_changed)
    }

    /// Ends the current metrics window: traffic per second since the last call (or the first
    /// call to the server) and the tick times the caller measured over it. `status` shows the
    /// last finished window.
    pub fn end_metrics_window(&mut self, now_us: u64, ticks: TickStats) -> Rates {
        let start = *self.started_us.get_or_insert(now_us);
        let (since_us, before) = self.window_start.unwrap_or((start, Metrics::default()));
        let m = self.metrics;
        let seconds = now_us.saturating_sub(since_us) as f64 / 1e6;
        let per_s = |now: u64, then: u64| if seconds > 0.0 { now.saturating_sub(then) as f64 / seconds } else { 0.0 };
        let rates = Rates {
            seconds,
            packets_in: per_s(m.packets_in, before.packets_in),
            packets_out: per_s(m.packets_out, before.packets_out),
            bytes_in: per_s(m.bytes_in, before.bytes_in),
            bytes_out: per_s(m.bytes_out, before.bytes_out),
        };
        self.window_start = Some((now_us, m));
        self.last_window = Some((rates, ticks));
        rates
    }

    /// What `status` prints.
    pub fn status(&self, now_us: u64) -> Vec<String> {
        let up_s = now_us.saturating_sub(self.started_us.unwrap_or(now_us)) / 1_000_000;
        let worlds: BTreeSet<u16> = self.registry.iter().map(|e| e.world.0).collect();
        let shown: Vec<String> = worlds.iter().take(10).map(u16::to_string).collect();
        let listed = match (shown.is_empty(), worlds.len() > shown.len()) {
            (true, _) => String::new(),
            (false, false) => format!(" ({})", shown.join(", ")),
            (false, true) => format!(" ({}, ...)", shown.join(", ")),
        };
        let mut lines = vec![
            format!("uptime {}h {:02}m {:02}s", up_s / 3600, up_s / 60 % 60, up_s % 60),
            format!(
                "players {}/{}, entities {}, worlds in use {}{listed}",
                self.players.len(),
                self.cfg.server.max_players,
                self.registry.len(),
                worlds.len()
            ),
        ];
        match self.last_window {
            Some((r, t)) => {
                lines.push(format!(
                    "last {:.0} s: in {:.1} packets/s {:.1} KiB/s, out {:.1} packets/s {:.1} KiB/s",
                    r.seconds,
                    r.packets_in,
                    r.bytes_in / 1024.0,
                    r.packets_out,
                    r.bytes_out / 1024.0
                ));
                lines.push(format!(
                    "ticks in that window: {}, mean {:.2} ms, max {:.2} ms (budget {:.2} ms)",
                    t.ticks,
                    t.mean_us as f64 / 1000.0,
                    t.max_us as f64 / 1000.0,
                    1000.0 / self.cfg.server.tick_rate as f64
                ));
            }
            None => lines.push("no metrics window has finished yet".into()),
        }
        match &self.scripts {
            Some(s) => lines.push(format!("resources running: {}", s.resources().count())),
            None => lines.push("scripting is off".into()),
        }
        if self.allowlist_enabled() {
            lines.push(format!("allowlist on: {} name(s)", self.allowlist.len()));
        }
        lines
    }

    fn report_vitals(&mut self, from: PlayerId, vitals: Vitals, now_us: u64) {
        let Some(p) = self.players.get_mut(&from) else { return };
        let was_alive = p.vitals.is_none_or(|v| !v.dead());
        let mut ordered = false;
        if let Some((health, expires)) = p.health_order {
            ordered = now_us < expires && vitals.health == health.min(vitals.max);
            if ordered || now_us >= expires {
                p.health_order = None;
            }
        }
        if let Some(previous) = p.vitals.filter(|v| !ordered && p.health_gains.rate > 0.0 && !v.dead() && v.max == vitals.max) {
            let gain = vitals.health.saturating_sub(previous.health);
            if gain > 0 && !p.health_gains.take_up_to(now_us, f64::from(gain)) {
                self.metrics.rapid_health_gains += 1;
                tracing::debug!(player = from.0, previous = previous.health, health = vitals.health, "rapid health gain");
            }
        }
        if p.vitals.is_some_and(|v| v.dead()) && !vitals.dead() {
            p.respawn_until_us = now_us + RESPAWN_GRACE_US;
        }
        p.vitals = Some(vitals);
        let entity = p.entity;
        if vitals.dead() && was_alive {
            self.metrics.deaths += 1;
            let credit_us = u64::from(self.cfg.combat.hit_credit_ms) * 1000;
            let killer_id = p
                .last_hit
                .take()
                .filter(|&(_, hit_us)| !ordered && now_us.saturating_sub(hit_us) < credit_us)
                .map(|(attacker, _)| attacker);
            let killer = killer_id.and_then(|k| self.players.get(&k)).map(|k| k.name.clone());
            let name = self.players[&from].name.clone();
            match killer {
                Some(k) => tracing::info!(player = from.0, "{name} was killed by {k}"),
                None => tracing::info!(player = from.0, "{name} died"),
            }
            if self.scripts.is_some() {
                self.sync_script_view();
                self.scripts.as_mut().expect("checked").player_died(from.0, killer_id.map(|k| k.0));
            }
        }
        for o in self.players.values_mut() {
            if o.visible.contains(&entity) {
                queue(o, &Event::Vitals { id: entity, vitals });
            }
        }
    }

    /// Checks a hit `from` reports on `target`; the victim's id when it stands.
    pub fn check_hit(&mut self, from: PlayerId, target: NetId, amount: u16, now_us: u64) -> Result<PlayerId, HitRefused> {
        let c = &self.cfg.combat;
        if !c.pvp {
            return Err(HitRefused::PvpOff);
        }
        let a = self.players.get(&from).ok_or(HitRefused::NotAPlayer)?;
        let t = self.registry.get(target).ok_or(HitRefused::NotInView)?;
        let Owner::Player(victim) = t.owner else { return Err(HitRefused::NotAPlayer) };
        if t.kind != EntityKind::Player {
            return Err(HitRefused::NotAPlayer);
        }
        if target == a.entity || victim == from {
            return Err(HitRefused::OwnCharacter);
        }
        if !a.visible.contains(&target) {
            return Err(HitRefused::NotInView);
        }
        let me = self.registry.get(a.entity).ok_or(HitRefused::NotInView)?;
        if me.world != t.world {
            return Err(HitRefused::OtherWorld);
        }
        if dist2(&me.state.pos, &t.state.pos) > c.max_range * c.max_range {
            return Err(HitRefused::OutOfRange);
        }
        if a.vitals.is_some_and(|v| v.dead()) {
            return Err(HitRefused::AttackerDead);
        }
        let v = self.players.get(&victim).ok_or(HitRefused::NotAPlayer)?;
        if v.vitals.is_none_or(|v| v.dead()) {
            return Err(HitRefused::TargetDead);
        }
        if amount > c.max_damage_per_hit {
            return Err(HitRefused::TooMuchDamage);
        }
        if !self.players.get_mut(&from).expect("joined").hits.try_take(now_us, 1.0) {
            return Err(HitRefused::RateLimited);
        }
        if self.scripts.is_some() {
            self.sync_script_view();
            if !self.scripts.as_mut().expect("checked").allow_hit(from.0, victim.0, amount) {
                return Err(HitRefused::Script);
            }
        }
        Ok(victim)
    }

    /// A player's character's health as last reported.
    pub fn vitals(&self, id: PlayerId) -> Option<Vitals> {
        self.players.get(&id)?.vitals
    }

    /// Removes a player: its character is destroyed, entities it owned become server-held.
    fn leave(&mut self, id: PlayerId, reason: u8, now_us: u64) {
        let Some(p) = self.players.remove(&id) else { return };
        self.by_addr.remove(&p.addr);
        self.metrics.leaves += 1;
        tracing::info!(player = id.0, name = p.name, reason, "left");
        let changes = self.registry.player_left(id);
        self.apply_changes(&changes);
        for other in self.players.values_mut() {
            if other.last_hit.is_some_and(|(attacker, _)| attacker == id) {
                other.last_hit = None;
            }
            queue(other, &Event::PlayerLeft { id, reason });
        }
        let _ = now_us;
        if self.scripts.is_some() {
            self.sync_script_view();
            self.scripts.as_mut().expect("checked").player_left(id.0, leave_text(reason));
        }
    }

    /// Tells every player that can see an entity about an ownership change or destruction.
    fn apply_changes(&mut self, changes: &[Change]) {
        for ch in changes {
            for p in self.players.values_mut() {
                match *ch {
                    Change::Destroyed(e) => {
                        if p.visible.remove(&e) {
                            queue(p, &Event::EntityDespawn { id: e });
                        }
                    }
                    Change::OwnerChanged(e, owner) => {
                        if p.visible.contains(&e) {
                            queue(p, &Event::OwnerChanged { id: e, owner });
                        }
                    }
                }
            }
        }
    }

    fn flush_kicks(&mut self, now_us: u64, out: &mut Out) {
        let kicked: Vec<(PlayerId, SocketAddr)> = self.players.values().filter(|p| p.kick).map(|p| (p.id, p.addr)).collect();
        for (id, addr) in kicked {
            tracing::warn!(player = id.0, "dropped: not acknowledging reliable events");
            if let Some(p) = self.players.get(&id) {
                if let Ok(b) = p.conn.build_detached(Message::Bye { reason: leave_reason::KICKED }, 1).encode() {
                    out.push((addr, b));
                }
            }
            self.leave(id, leave_reason::KICKED, now_us);
        }
    }

    /// Runs `host`'s resources from now on. `resource_dir` is where `start` finds resources by name.
    /// Scripts read the server's name, player limit and tick rate (`vicemp.server()`) from here.
    pub fn set_scripts(&mut self, mut host: ScriptHost, resource_dir: Option<PathBuf>) {
        host.set_server_info(vicemp_scripting::ServerInfo {
            name: self.cfg.server.name.clone(),
            max_players: self.cfg.server.max_players,
            tick_rate: self.cfg.server.tick_rate,
        });
        self.scripts = Some(host);
        self.resource_dir = resource_dir;
        self.sync_script_view();
    }

    pub fn scripts(&self) -> Option<&ScriptHost> {
        self.scripts.as_ref()
    }

    /// What scripts see: every player with its character's last state.
    fn sync_script_view(&mut self) {
        let Some(s) = self.scripts.as_mut() else { return };
        let registry = &self.registry;
        s.set_players(self.players.values().map(|p| {
            let e = registry.get(p.entity);
            PlayerView {
                id: p.id.0,
                name: p.name.clone(),
                pos: e.map_or([0.0; 3], |e| e.state.pos),
                health: p.vitals.map(|v| (v.health, v.max)),
                world: e.map_or(0, |e| e.world.0),
                ping: p.ping_ms(),
            }
        }));
    }

    /// Applies what scripts asked for and logs what they printed.
    fn apply_script_actions(&mut self, now_us: u64, out: &mut Out) {
        let Some(s) = self.scripts.as_mut() else { return };
        let (actions, log) = (s.take_actions(), s.take_log());
        for line in log {
            tracing::info!(target: "script", "{line}");
        }
        for a in actions {
            match a {
                Action::Kick { id, reason } => {
                    if !self.kick(PlayerId(id), &reason, now_us, out) {
                        tracing::warn!(target: "script", player = id, "kick: no such player");
                    }
                }
                Action::SetTime { minutes } => {
                    tracing::info!(target: "script", "time set to {:02}:{:02}", minutes / 60 % 24, minutes % 60);
                    self.set_world_time(minutes, now_us)
                }
                Action::SetWeather { weather } => match config::weather_hash(&weather) {
                    Ok(hash) => {
                        tracing::info!(target: "script", "weather set to {weather:?} ({hash:#010x})");
                        self.set_weather(hash)
                    }
                    Err(e) => tracing::warn!(target: "script", "setWeather: {e}"),
                },
                Action::Teleport { id, pos } => match self.teleport(PlayerId(id), pos) {
                    Ok(()) => tracing::info!(target: "script", player = id, "moved to {:.1} {:.1} {:.1}", pos[0], pos[1], pos[2]),
                    Err(e) => tracing::warn!(target: "script", player = id, "setPosition: {e}"),
                },
                Action::SetHealth { id, health } => match self.set_health(PlayerId(id), health, now_us) {
                    Ok(()) => tracing::info!(target: "script", player = id, "health set to {health}"),
                    Err(e) => tracing::warn!(target: "script", player = id, "setHealth: {e}"),
                },
                Action::GiveWeapon { id, weapon, amount } => match self.give_weapon(PlayerId(id), weapon, amount) {
                    Ok(()) => tracing::info!(target: "script", player = id, "given weapon 0x{weapon:08X} (amount {amount})"),
                    Err(e) => tracing::warn!(target: "script", player = id, "giveWeapon: {e}"),
                },
                Action::Message { to, text } => {
                    if let Err(e) = self.send_message(to.map(PlayerId), &text) {
                        tracing::warn!(target: "script", "sendMessage: {e}");
                    }
                }
                Action::SetWorld { id, world } => match self.set_player_world(PlayerId(id), world) {
                    Ok(()) => tracing::info!(target: "script", player = id, "moved to world {world}"),
                    Err(e) => tracing::warn!(target: "script", player = id, "setWorld: {e}"),
                },
                Action::Ban { id, reason } => {
                    if let Err(e) = self.ban(PlayerId(id), &reason, now_us, out) {
                        tracing::warn!(target: "script", player = id, "ban: {e}");
                    }
                }
            }
        }
    }

    /// Removes a player with a Bye. `false` when there is no such player.
    pub fn kick(&mut self, id: PlayerId, reason: &str, now_us: u64, out: &mut Out) -> bool {
        let Some(p) = self.players.get(&id) else { return false };
        tracing::info!(player = id.0, name = p.name, reason, "kicked");
        if let Ok(b) = p.conn.build_detached(Message::Bye { reason: leave_reason::KICKED }, 1).encode() {
            out.push((p.addr, b));
        }
        self.leave(id, leave_reason::KICKED, now_us);
        true
    }

    /// Checks a reported position of a player's own character against `[movement]`: the distance
    /// from the last accepted one comes out of a bucket that refills at `max_speed` m/s. A landing
    /// near a server teleport, the first report and moves while dead or just after coming back to
    /// life are free.
    fn check_move(&mut self, id: PlayerId, entity: NetId, pos: [f64; 3], now_us: u64) -> Move {
        let max_speed = self.cfg.movement.max_speed;
        let Some(old) = self.registry.get(entity).filter(|e| e.reported) else { return Move::Keep };
        let (from, since_us) = (old.state.pos, old.updated_us);
        let Some(p) = self.players.get_mut(&id) else { return Move::Keep };
        if let Some(target) = p.teleport_to {
            if dist2(&pos, &target).sqrt() <= TELEPORT_LANDING_M {
                p.teleport_to = None;
                p.moves = move_bucket(max_speed);
                return Move::Keep;
            }
        }
        let metres = dist2(&pos, &from).sqrt();
        // A dead character is moved by the game's respawn, which may be reported before the
        // character's return to life is.
        let dead = p.vitals.is_some_and(|v| v.dead());
        if max_speed == 0.0 || dead || now_us < p.respawn_until_us || p.moves.try_take(now_us, metres) {
            return Move::Keep;
        }
        self.metrics.too_fast += 1;
        let seconds = now_us.saturating_sub(since_us) as f64 / 1e6;
        if p.last_move_log_us.is_none_or(|t| now_us.saturating_sub(t) >= MOVE_LOG_EVERY_US) {
            p.last_move_log_us = Some(now_us);
            tracing::warn!(player = id.0, name = p.name, metres, seconds, max_speed, "moved too fast");
        }
        if let Some(s) = self.scripts.as_mut() {
            s.player_too_fast(id.0, metres, seconds);
        }
        match self.cfg.movement.action {
            MoveAction::Log => Move::Keep,
            MoveAction::Ignore => Move::Ignore,
            MoveAction::Kick => Move::Kick,
        }
    }

    /// Tells a player's client to put its character at `pos` (the frame clients report positions
    /// in). The server's own copy moves when the client next reports.
    pub fn teleport(&mut self, id: PlayerId, pos: [f64; 3]) -> Result<(), String> {
        if pos.iter().any(|v| !v.is_finite() || v.abs() > MAX_COORD) {
            return Err(format!("position {pos:?} is out of range"));
        }
        let p = self.players.get_mut(&id).ok_or_else(|| format!("no player {}", id.0))?;
        queue(p, &Event::Teleport { pos });
        p.teleport_to = Some(pos);
        Ok(())
    }

    /// Tells a player's client to set its character's health (0 kills; the client caps it at its
    /// character's maximum).
    pub fn set_health(&mut self, id: PlayerId, health: u16, now_us: u64) -> Result<(), String> {
        if health > MAX_HEALTH {
            return Err(format!("health {health} is above {MAX_HEALTH}"));
        }
        let p = self.players.get_mut(&id).ok_or_else(|| format!("no player {}", id.0))?;
        p.health_order = Some((health, now_us.saturating_add(HEALTH_ORDER_GRACE_US)));
        queue(p, &Event::SetHealth { health });
        Ok(())
    }

    /// Tells a player's client to give its character weapon `weapon` (the game's item hash).
    /// `amount` 0 or 1 is the game's own amount; more is that many times the standard amount, at
    /// most [`MAX_WEAPON_AMOUNT`].
    pub fn give_weapon(&mut self, id: PlayerId, weapon: u32, amount: u16) -> Result<(), String> {
        if weapon == 0 {
            return Err("weapon 0 is not a weapon".into());
        }
        if amount > MAX_WEAPON_AMOUNT {
            return Err(format!("amount {amount} is above {MAX_WEAPON_AMOUNT}"));
        }
        let p = self.players.get_mut(&id).ok_or_else(|| format!("no player {}", id.0))?;
        queue(p, &Event::GiveWeapon { weapon, amount });
        Ok(())
    }

    /// Where a player's character was last reported.
    pub fn position(&self, id: PlayerId) -> Option<[f64; 3]> {
        Some(self.registry.get(self.players.get(&id)?.entity)?.state.pos)
    }

    /// Sets the world clock and tells every player.
    pub fn set_world_time(&mut self, minutes: u16, now_us: u64) {
        self.clock_minutes = minutes % (24 * 60);
        self.clock_base_us = Some(now_us);
        self.last_world_time_us = now_us;
        let ev = Event::WorldTime { minutes: self.clock_minutes, ms_per_minute: self.cfg.world.ms_per_minute };
        for p in self.players.values_mut() {
            queue(p, &ev);
        }
    }

    /// Sets the weather hash (0: leave each game's own) and tells every player.
    pub fn set_weather(&mut self, hash: u32) {
        self.weather = hash;
        for p in self.players.values_mut() {
            queue(p, &Event::Weather { kind: hash });
        }
    }

    /// One line typed at the server console. Built in: see [`CONSOLE_HELP`]; anything else goes to
    /// the commands resources registered. Returns the datagrams to send and the lines to print.
    pub fn console(&mut self, line: &str, now_us: u64) -> (Out, Vec<String>) {
        self.started_us.get_or_insert(now_us);
        let mut out = Out::new();
        let mut say = Vec::new();
        let words: Vec<String> = line.split_whitespace().map(str::to_string).collect();
        let Some((cmd, args)) = words.split_first() else { return (out, say) };
        match (cmd.as_str(), args) {
            ("help", _) => say.push(CONSOLE_HELP.into()),
            ("status", _) => say = self.status(now_us),
            ("allow", name) if !name.is_empty() => {
                let name = name.join(" ");
                say.push(match self.allow(&name) {
                    Ok(true) => format!("allowed {name}"),
                    Ok(false) => format!("{name} is already allowed"),
                    Err(e) => e,
                });
            }
            ("disallow", name) if !name.is_empty() => {
                let name = name.join(" ");
                say.push(match self.disallow(&name) {
                    Ok(true) if self.players.values().any(|p| p.name.eq_ignore_ascii_case(&name)) => {
                        format!("removed {name} from the allowlist; they stay joined until they leave or are kicked")
                    }
                    Ok(true) => format!("removed {name} from the allowlist"),
                    Ok(false) => format!("{name} is not on the allowlist"),
                    Err(e) => e,
                });
            }
            ("allowlist", _) => {
                if !self.allowlist_enabled() {
                    say.push("the allowlist is off; anyone not banned may join".into());
                } else if self.allowlist.is_empty() {
                    say.push("the allowlist is on and empty: nobody may join".into());
                } else {
                    say.push(format!("allowed ({}): {}", self.allowlist.len(), self.allowlist.join(", ")));
                }
            }
            ("players", _) => {
                if self.players.is_empty() {
                    say.push("no players".into());
                }
                for p in self.players.values() {
                    let health = p.vitals.map_or("-".into(), |v| format!("{}/{}", v.health, v.max));
                    let at = self.position(p.id).map_or("-".into(), |q| format!("{:.1} {:.1} {:.1}", q[0], q[1], q[2]));
                    let world = self.registry.get(p.entity).map_or(0, |e| e.world.0);
                    let ping = p.ping_ms().map_or("-".into(), |ms| format!("{ms} ms"));
                    say.push(format!("{} {} ({}) ping {ping} health {health} at {at} world {world}", p.id.0, p.name, p.addr));
                }
            }
            ("tp", [id, rest @ ..]) => {
                let target = match rest {
                    [to] => to
                        .parse::<u16>()
                        .ok()
                        .and_then(|to| self.position(PlayerId(to)))
                        .ok_or(format!("no position for player {to}")),
                    [x, y, z] => match (x.parse::<f64>(), y.parse::<f64>(), z.parse::<f64>()) {
                        (Ok(x), Ok(y), Ok(z)) => Ok([x, y, z]),
                        _ => Err("tp <id> <x> <y> <z>: numbers please".to_string()),
                    },
                    _ => Err("tp <id> <x> <y> <z>, or tp <id> <to-id>".to_string()),
                };
                let done = target.and_then(|pos| {
                    let id = id.parse::<u16>().map_err(|_| format!("no player {id}"))?;
                    self.teleport(PlayerId(id), pos).map(|()| format!("moving {id} to {:.1} {:.1} {:.1}", pos[0], pos[1], pos[2]))
                });
                say.push(done.unwrap_or_else(|e| e));
            }
            ("say", words) if !words.is_empty() => {
                if let Err(e) = self.send_message(None, &words.join(" ")) {
                    say.push(e);
                }
            }
            ("ban", [id, reason @ ..]) => match id.parse::<u16>() {
                Ok(n) => match self.ban(PlayerId(n), &reason.join(" "), now_us, &mut out) {
                    Ok(()) => say.push(format!("banned {n}")),
                    Err(e) => say.push(e),
                },
                Err(_) => say.push(format!("no player {id}")),
            },
            ("unban", [who]) => match self.unban(who) {
                0 => say.push(format!("{who} is not banned")),
                n => say.push(format!("removed {n} ban(s) on {who}")),
            },
            ("bans", _) => {
                if self.bans.is_empty() {
                    say.push("no bans".into());
                }
                for b in &self.bans {
                    let addr = b.address.map_or("-".into(), |a| a.to_string());
                    say.push(format!("{} {addr} {}", if b.name.is_empty() { "-" } else { &b.name }, b.reason));
                }
            }
            ("world", [id, world]) => {
                let done = match (id.parse::<u16>(), world.parse::<u16>()) {
                    (Ok(id), Ok(w)) => self.set_player_world(PlayerId(id), w).map(|()| format!("moving {id} to world {w}")),
                    _ => Err("world <id> <world number>".to_string()),
                };
                say.push(done.unwrap_or_else(|e| e));
            }
            ("health", [id, value]) => {
                let done = match (id.parse::<u16>(), value.parse::<u16>()) {
                    (Ok(id), Ok(h)) => self.set_health(PlayerId(id), h, now_us).map(|()| format!("setting {id}'s health to {h}")),
                    _ => Err("health <id> <value>; 0 kills".to_string()),
                };
                say.push(done.unwrap_or_else(|e| e));
            }
            ("weapon", [id, weapon, amount @ ..]) if amount.len() <= 1 => {
                let done = (|| {
                    let n = id.parse::<u16>().map_err(|_| format!("no player {id}"))?;
                    let hash = vicemp_scripting::weapon_hash(weapon)?;
                    let amount = match amount {
                        [a] => a.parse::<u16>().map_err(|_| "weapon <id> <0xhash> [amount 0-10]".to_string())?,
                        _ => 1,
                    };
                    self.give_weapon(PlayerId(n), hash, amount)
                        .map(|()| format!("giving {n} weapon 0x{hash:08X} (amount {amount})"))
                })();
                say.push(done.unwrap_or_else(|e| e));
            }
            ("kick", [id, reason @ ..]) => match id.parse::<u16>() {
                Ok(id) if self.kick(PlayerId(id), &reason.join(" "), now_us, &mut out) => say.push(format!("kicked {id}")),
                _ => say.push(format!("no player {id}")),
            },
            ("resources", _) => match &self.scripts {
                Some(s) if s.resources().next().is_none() => say.push("no resources running".into()),
                Some(s) => say.push(format!("running: {}", s.resources().collect::<Vec<_>>().join(", "))),
                None => say.push("scripting is off".into()),
            },
            ("start" | "restart", [name]) => {
                if self.scripts.is_none() {
                    say.push("scripting is off".into());
                    return (out, say);
                }
                let Some(dir) = self.resource_dir.clone() else {
                    say.push("no resource folder is set".into());
                    return (out, say);
                };
                self.sync_script_view();
                let scripts = self.scripts.as_mut().expect("checked");
                let was_running = scripts.resources().any(|r| r == name.as_str());
                // A failed start leaves the resource stopped (the old copy is stopped first).
                match (scripts.load_dir(&dir, name), was_running) {
                    (Ok(()), true) => say.push(format!("restarted {name}")),
                    (Ok(()), false) => say.push(format!("started {name}")),
                    (Err(e), true) => say.push(format!("restart failed, {name} is stopped: {e}")),
                    (Err(e), false) => say.push(format!("start failed: {e}")),
                }
            }
            ("stop", [name]) => {
                if self.scripts.as_mut().is_some_and(|s| s.stop(name)) {
                    say.push(format!("stopped {name}"));
                } else {
                    say.push(format!("{name} is not running"));
                }
            }
            _ => {
                self.sync_script_view();
                let handled = self.scripts.as_mut().is_some_and(|s| s.command(cmd, args));
                if !handled {
                    say.push(CONSOLE_HELP.into());
                }
            }
        }
        self.apply_script_actions(now_us, &mut out);
        self.flush_kicks(now_us, &mut out);
        self.count_out(&out);
        (out, say)
    }

    /// Says Bye to everyone and forgets them (server shutdown).
    pub fn shutdown(&mut self) -> Out {
        let mut out = Out::new();
        for p in self.players.values() {
            if let Ok(b) = p.conn.build_detached(Message::Bye { reason: leave_reason::QUIT }, 1).encode() {
                out.push((p.addr, b));
            }
        }
        self.players.clear();
        self.by_addr.clear();
        if let Some(s) = &self.scripts {
            s.save_all();
        }
        out
    }

    /// One server tick: timeouts, world clock, ping lists, ownership migration, interest and
    /// snapshots.
    pub fn tick(&mut self, now_us: u64) -> Out {
        self.clock_base_us.get_or_insert(now_us);
        self.started_us.get_or_insert(now_us);
        let mut out = Out::new();
        let timeout_us = self.cfg.network.timeout_ms * 1000;
        let silent: Vec<PlayerId> =
            self.players.values().filter(|p| now_us.saturating_sub(p.last_heard_us) > timeout_us).map(|p| p.id).collect();
        for id in silent {
            self.leave(id, leave_reason::TIMEOUT, now_us);
        }
        self.pending.retain(|_, p| now_us.saturating_sub(p.since_us) < timeout_us);

        if now_us.saturating_sub(self.last_world_time_us) >= WORLD_TIME_EVERY_US {
            self.last_world_time_us = now_us;
            let ev = Event::WorldTime { minutes: self.world_minutes(now_us), ms_per_minute: self.cfg.world.ms_per_minute };
            for p in self.players.values_mut() {
                queue(p, &ev);
            }
        }

        if now_us.saturating_sub(self.last_migrate_us) >= MIGRATE_EVERY_US {
            self.last_migrate_us = now_us;
            let changes = self.registry.migrate_orphans(self.cfg.network.interest_radius);
            self.apply_changes(&changes);
        }

        for p in self.players.values_mut() {
            if now_us.saturating_sub(p.last_ping_us) >= PING_EVERY_US {
                // A Ping not answered by now is forgotten: this one replaces it.
                p.last_ping_us = now_us;
                p.ping_t0 = Some(now_us);
                send(p, Message::Ping { t0: now_us }, &mut out);
            }
        }
        let every_us = self.cfg.network.pings_every_ms * 1000;
        if every_us > 0 && now_us.saturating_sub(self.last_pings_us) >= every_us {
            self.last_pings_us = now_us;
            self.send_pings();
        }

        if self.scripts.is_some() {
            // Timers read positions, health and pings: give them this tick's.
            self.sync_script_view();
            self.scripts.as_mut().expect("checked").tick(now_us);
        }
        self.apply_script_actions(now_us, &mut out);

        self.update_interest();
        self.send_snapshots(now_us, &mut out);
        for p in self.players.values_mut() {
            if p.conn.has_pending_events() && !out.iter().any(|(a, _)| *a == p.addr) {
                send(p, Message::Events, &mut out);
            }
        }
        self.flush_kicks(now_us, &mut out);
        self.count_out(&out);
        out
    }

    /// Tells every player everyone's measured ping (event 16, split to fit).
    fn send_pings(&mut self) {
        let pings: Vec<(PlayerId, u16)> = self.players.values().filter_map(|p| Some((p.id, p.ping_ms()?))).collect();
        if pings.is_empty() {
            return;
        }
        let events: Vec<Event> = pings.chunks(MAX_PING_ENTRIES).map(|c| Event::PlayerPings { entries: c.to_vec() }).collect();
        for p in self.players.values_mut() {
            for ev in &events {
                queue(p, ev);
            }
        }
    }

    /// Spawns entities that came into each player's interest and despawns those that left it.
    fn update_interest(&mut self) {
        let radius = self.cfg.network.interest_radius;
        let grid = InterestGrid::build(&self.registry, radius);
        let registry = &self.registry;
        let vitals: HashMap<NetId, Vitals> = self.players.values().filter_map(|p| p.vitals.map(|v| (p.entity, v))).collect();
        for p in self.players.values_mut() {
            let Some(me) = registry.get(p.entity) else { continue };
            p.world = me.world;
            let want: BTreeSet<NetId> = if me.reported {
                grid.query(me.world, me.state.pos, radius)
                    .into_iter()
                    .filter(|id| *id != p.entity && registry.get(*id).is_some_and(|e| e.reported))
                    .take(self.cfg.network.max_visible_entities)
                    .collect()
            } else {
                BTreeSet::new()
            };
            let gone: Vec<NetId> = p.visible.difference(&want).copied().collect();
            let new: Vec<NetId> = want.difference(&p.visible).copied().collect();
            for id in gone {
                p.visible.remove(&id);
                queue(p, &Event::EntityDespawn { id });
            }
            for id in new {
                let e = registry.get(id).expect("queried");
                queue(
                    p,
                    &Event::EntitySpawn { id, kind: e.kind, model: e.model, owner: e.owner, world: e.world, state: e.state },
                );
                if let Some(v) = vitals.get(&id) {
                    queue(p, &Event::Vitals { id, vitals: *v });
                }
                p.visible.insert(id);
            }
        }
    }

    fn send_snapshots(&mut self, now_us: u64, out: &mut Out) {
        let registry = &self.registry;
        for p in self.players.values_mut() {
            let Some(me) = registry.get(p.entity) else { continue };
            let mut ents: Vec<&vicemp_entities::Entity> = p.visible.iter().filter_map(|id| registry.get(*id)).collect();
            p.priority.retain(|id, _| p.visible.contains(id));
            for e in &ents {
                let near = 1.0 / (1.0 + dist2(&e.state.pos, &me.state.pos).sqrt() / PRIORITY_HALF_AT_M);
                *p.priority.entry(e.id).or_insert(0.0) += near;
            }
            // Highest priority first, so the bandwidth budget favours what is near and what has
            // waited longest; ties go to the lower id, so the order is stable.
            let prio = |e: &vicemp_entities::Entity| p.priority.get(&e.id).copied().unwrap_or(0.0);
            ents.sort_by(|a, b| prio(b).total_cmp(&prio(a)).then(a.id.0.cmp(&b.id.0)));
            p.baselines.retain(|id| p.visible.contains(id));
            for chunk in ents.chunks(MAX_SNAPSHOT_ENTRIES) {
                // Entries are deltas from what this player acknowledged where that is smaller,
                // naming their baseline by distance from this packet's sequence number.
                let seq = p.conn.next_seq();
                let (entries, states): (Vec<_>, Vec<_>) = chunk
                    .iter()
                    .map(|e| {
                        let age_ms = (now_us.saturating_sub(e.updated_us) / 1000).min(u16::MAX as u64) as u16;
                        let (entry, q) = p.baselines.entry(seq, e.id, age_ms, &e.state);
                        (entry, (e.id, q))
                    })
                    .unzip();
                let packet = p.conn.build(Message::Snapshot { server_time_us: now_us, entries });
                debug_assert_eq!(packet.header.seq, seq);
                let Ok(bytes) = packet.encode() else { continue };
                if !p.send_budget.try_take(now_us, bytes.len() as f64) {
                    break;
                }
                out.push((p.addr, bytes));
                p.baselines.sent(seq, states);
                for e in chunk {
                    p.priority.insert(e.id, 0.0);
                }
            }
        }
    }
}

/// What [`Server::check_move`] decided.
enum Move {
    Keep,
    Ignore,
    Kick,
}

/// A second's worth of travel at `max_speed`, plus slack for a stationary start.
fn move_bucket(max_speed: f64) -> TokenBucket {
    TokenBucket::new(max_speed, max_speed + 20.0)
}

fn dist2(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

fn queue(p: &mut Player, ev: &Event) {
    match ev.encode() {
        Ok(bytes) => {
            if p.conn.send_event(bytes).is_err() {
                p.kick = true;
            }
        }
        Err(e) => tracing::error!(?ev, %e, "event does not encode"),
    }
}

fn send(p: &mut Player, msg: Message, out: &mut Out) {
    if let Ok(b) = p.conn.build(msg).encode() {
        out.push((p.addr, b));
    }
}

/// 1-32 characters: letters, digits, space and `_-.[]`, no leading or trailing space.
pub fn valid_name(name: &str) -> bool {
    let n = name.chars().count();
    (1..=vicemp_protocol::MAX_NAME).contains(&n)
        && name.trim() == name
        && name.chars().all(|c| c.is_alphanumeric() || " _-.[]".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(valid_name("Tommy_V"));
        assert!(valid_name("[VMP] Lucia"));
        assert!(!valid_name(""));
        assert!(!valid_name(" x"));
        assert!(!valid_name("a<script>"));
        assert!(!valid_name(&"x".repeat(33)));
    }

    #[test]
    fn world_clock_advances_and_wraps() {
        let cfg = Config::parse("[world]\ntime = \"23:59\"\nms_per_minute = 1000").unwrap();
        let mut s = Server::new(cfg).unwrap();
        s.tick(0);
        assert_eq!(s.world_minutes(0), 23 * 60 + 59);
        assert_eq!(s.world_minutes(1_000_000), 0);
        assert_eq!(s.world_minutes(61_000_000), 60);
    }
}
