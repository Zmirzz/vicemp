//! `server.toml`. Unknown keys are errors, so a typo never silently falls back to a default.

use serde::Deserialize;
use std::net::SocketAddr;

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub server: ServerSection,
    pub game: GameSection,
    pub network: NetworkSection,
    pub world: WorldSection,
    pub combat: CombatSection,
    pub resources: ResourcesSection,
    pub chat: ChatSection,
    pub spawn: SpawnSection,
    pub query: QuerySection,
    pub movement: MovementSection,
}

/// Movement checked over time: how far a player's character may move between two reports.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct MovementSection {
    /// Fastest a character may travel, m/s, on average over a second. 0 turns the check off.
    pub max_speed: f64,
    /// What a move past `max_speed` does: `log` (count and log it, keep the move), `ignore`
    /// (keep the old position; others do not see the jump) or `kick`.
    pub action: MoveAction,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MoveAction {
    Log,
    Ignore,
    Kick,
}

impl Default for MovementSection {
    fn default() -> Self {
        // Generous: the game's fastest vehicles and its own teleports (respawns, cutscenes) are
        // not measured yet, so the default only logs.
        Self { max_speed: 250.0, action: MoveAction::Log }
    }
}

/// Answers to server-browser queries (wire spec, Query and Info): name, player count and names,
/// without joining.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct QuerySection {
    pub enabled: bool,
    /// Queries answered per second from all addresses together; the rest are dropped.
    pub per_second: u32,
    /// Include joined players' names in the answer.
    pub player_names: bool,
}

impl Default for QuerySection {
    fn default() -> Self {
        Self { enabled: true, per_second: 50, player_names: true }
    }
}

/// Player chat. Lines starting with `/` are commands for resources and are always taken.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ChatSection {
    /// Players' chat lines are shown to everyone. Off: only commands and server messages.
    pub enabled: bool,
    /// Lines one player may send per second, on average.
    pub lines_per_second: f64,
    /// Lines one player may send at once before the rate applies.
    pub burst: u32,
}

impl Default for ChatSection {
    fn default() -> Self {
        Self { enabled: true, lines_per_second: 1.0, burst: 5 }
    }
}

/// Where joining players are put. Empty: wherever their game has them.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct SpawnSection {
    /// `[x, y, z]` positions, metres, in the frame clients report; used in turn.
    pub points: Vec<[f64; 3]>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ServerSection {
    pub name: String,
    pub bind: SocketAddr,
    pub max_players: u16,
    /// Empty: no password.
    pub password: String,
    pub tick_rate: u8,
    /// The ban list, relative to the config file; written when bans change.
    pub bans: String,
    /// The allowlist, relative to the config file; empty turns it off. When on, only names on it
    /// may join. Written when it changes at the console.
    pub allowlist: String,
    /// Sent to each joining player as server chat lines, one per line of text; empty sends none.
    pub motd: String,
    /// A file the log is appended to besides stderr, relative to the config file; empty: stderr
    /// only.
    pub log_file: String,
    /// The server's secret key for the secure channel, relative to the config file. Made on the
    /// first start; clients pin or remember its public half.
    pub key: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct GameSection {
    /// 16 hex digits of the game build every client must run; empty accepts any (and bots).
    pub required_build: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkSection {
    pub timeout_ms: u64,
    /// Per joined client; packets over this are dropped.
    pub max_packets_per_second: u32,
    /// Hello packets accepted per second from all unknown addresses together.
    pub max_hellos_per_second: u32,
    /// Secure-channel handshakes answered per second from everyone together.
    pub max_handshakes_per_second: u32,
    /// Outgoing snapshot bytes per client per second; nearest entities go first.
    pub max_send_bytes_per_second: u32,
    /// Entities within this distance of a player's character are replicated to it, metres.
    pub interest_radius: f64,
    pub max_visible_entities: usize,
    /// Players joined at once from one IP address; 0 is no limit.
    pub max_players_per_address: u16,
    /// How often every player is sent everyone's ping (wire event 16), milliseconds; 0 never.
    pub pings_every_ms: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct WorldSection {
    /// "HH:MM" at server start.
    pub time: String,
    /// Real milliseconds per game minute; 0 freezes the clock.
    pub ms_per_minute: u32,
    /// A game weather type name (`SUNNY`, `THUNDERSTORM`, ...) or its hash as `0x...`; empty
    /// leaves each client's own weather. See [`weather_hash`].
    pub weather: String,
    pub max_entities: usize,
}

/// Player-versus-player damage rules. The server never applies damage itself: it checks each hit
/// a client reports and forwards the accepted ones to the victim's client (wire spec, events 10
/// and 11).
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct CombatSection {
    /// Players can hurt each other.
    pub pvp: bool,
    /// Farthest a hit is accepted from, metres between the two characters.
    pub max_range: f64,
    /// Most damage one hit may claim.
    pub max_damage_per_hit: u16,
    /// Hit allowance refilled per second for each player.
    pub max_hits_per_second: u32,
    /// Most hits a player can report in a burst. 0 uses max_hits_per_second.
    pub hit_burst: u32,
    /// How long an accepted hit can be credited for a subsequent death. 0 disables credit.
    pub hit_credit_ms: u32,
    /// Health points gained per second before a report is flagged. 0 disables the observation.
    pub max_health_gain_per_second: u16,
}

/// Server scripts (Luau resources, `docs/scripting.md`).
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ResourcesSection {
    /// Folder holding one folder per resource, relative to the config file.
    pub dir: String,
    /// Resources started with the server, in this order.
    pub start: Vec<String>,
    /// Most memory one resource may use, MiB.
    pub memory_mb: u32,
    /// Longest one call into a script may run, milliseconds.
    pub call_budget_ms: u32,
    /// Where resources keep `vicemp.store` values, relative to the config file.
    pub data: String,
}

impl Default for ResourcesSection {
    fn default() -> Self {
        Self { dir: "resources".into(), start: Vec::new(), memory_mb: 64, call_budget_ms: 50, data: "data".into() }
    }
}

impl Default for CombatSection {
    fn default() -> Self {
        Self {
            pvp: true,
            max_range: 300.0,
            max_damage_per_hit: 200,
            max_hits_per_second: 20,
            hit_burst: 0,
            hit_credit_ms: 5000,
            max_health_gain_per_second: 0,
        }
    }
}

impl Default for ServerSection {
    fn default() -> Self {
        Self {
            name: "ViceMP Server".into(),
            bind: "0.0.0.0:7788".parse().expect("literal"),
            max_players: 32,
            password: String::new(),
            tick_rate: 20,
            bans: "bans.toml".into(),
            allowlist: String::new(),
            motd: String::new(),
            log_file: String::new(),
            key: "server.key".into(),
        }
    }
}

impl Default for GameSection {
    fn default() -> Self {
        Self { required_build: "b99f876b74d4a77f".into() }
    }
}

impl Default for NetworkSection {
    fn default() -> Self {
        Self {
            timeout_ms: 10_000,
            max_packets_per_second: 120,
            max_hellos_per_second: 50,
            max_handshakes_per_second: 50,
            max_send_bytes_per_second: 64 * 1024,
            interest_radius: 300.0,
            max_visible_entities: 128,
            max_players_per_address: 4,
            pings_every_ms: 2000,
        }
    }
}

impl Default for WorldSection {
    fn default() -> Self {
        Self { time: "12:00".into(), ms_per_minute: 2000, weather: String::new(), max_entities: 4096 }
    }
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, String> {
        let cfg: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<(), String> {
        let name = &self.server.name;
        if name.trim().is_empty() || name.len() > vicemp_protocol::MAX_SERVER_NAME || name.chars().any(char::is_control) {
            return Err(format!("server.name must be 1..={} bytes with no control characters", vicemp_protocol::MAX_SERVER_NAME));
        }
        if !(self.movement.max_speed.is_finite() && self.movement.max_speed >= 0.0) {
            return Err("movement.max_speed must be 0 (off) or positive".into());
        }
        if self.query.per_second == 0 {
            return Err("query.per_second must be positive (set query.enabled = false to turn queries off)".into());
        }
        if !(1..=1000).contains(&self.server.max_players) {
            return Err("server.max_players must be 1..=1000".into());
        }
        if !(1..=60).contains(&self.server.tick_rate) {
            return Err("server.tick_rate must be 1..=60".into());
        }
        if !self.game.required_build.is_empty() && vicemp_protocol::parse_build_id(&self.game.required_build).is_none() {
            return Err("game.required_build must be 16 hex digits or empty".into());
        }
        if self.network.timeout_ms < 1000 {
            return Err("network.timeout_ms must be at least 1000".into());
        }
        if !(self.network.interest_radius.is_finite() && self.network.interest_radius > 0.0) {
            return Err("network.interest_radius must be positive".into());
        }
        if self.network.pings_every_ms != 0 && self.network.pings_every_ms < 500 {
            return Err("network.pings_every_ms must be 0 (never) or at least 500".into());
        }
        if self.network.max_packets_per_second == 0
            || self.network.max_hellos_per_second == 0
            || self.network.max_handshakes_per_second == 0
        {
            return Err("network packet limits must be positive".into());
        }
        if self.network.max_send_bytes_per_second < vicemp_protocol::MAX_PACKET as u32 {
            return Err("network.max_send_bytes_per_second must allow at least one packet".into());
        }
        if !(self.combat.max_range.is_finite() && self.combat.max_range > 0.0) {
            return Err("combat.max_range must be positive".into());
        }
        if self.combat.max_damage_per_hit == 0 || self.combat.max_hits_per_second == 0 {
            return Err("combat.max_damage_per_hit and combat.max_hits_per_second must be positive".into());
        }
        if self.combat.hit_burst > self.combat.max_hits_per_second {
            return Err("combat.hit_burst must be at most combat.max_hits_per_second".into());
        }
        if self.combat.max_health_gain_per_second > vicemp_protocol::MAX_HEALTH {
            return Err("combat.max_health_gain_per_second must be at most the wire health limit".into());
        }
        if !(1..=4096).contains(&self.resources.memory_mb) || !(1..=10_000).contains(&self.resources.call_budget_ms) {
            return Err("resources.memory_mb must be 1..=4096 and resources.call_budget_ms 1..=10000".into());
        }
        if let Some(bad) = self.resources.start.iter().find(|n| !vicemp_scripting::valid_resource_name(n)) {
            return Err(format!("resources.start: {bad:?} is not a resource name"));
        }
        if !(self.chat.lines_per_second.is_finite() && self.chat.lines_per_second > 0.0) || self.chat.burst == 0 {
            return Err("chat.lines_per_second and chat.burst must be positive".into());
        }
        if self.spawn.points.iter().flatten().any(|v| !v.is_finite() || v.abs() > vicemp_protocol::MAX_COORD) {
            return Err("spawn.points must be finite positions within the map's range".into());
        }
        for (key, path) in [("server.allowlist", &self.server.allowlist), ("server.log_file", &self.server.log_file)] {
            if !path.is_empty() && !inside_server_folder(path) {
                return Err(format!("{key} {path:?} must be a relative path inside the server folder (no .., no drive)"));
            }
        }
        for line in self.motd_lines() {
            if line.len() > vicemp_protocol::MAX_CHAT || line.chars().any(char::is_control) {
                return Err(format!(
                    "server.motd: each line must be at most {} bytes with no control characters",
                    vicemp_protocol::MAX_CHAT
                ));
            }
        }
        if self.motd_lines().count() > MAX_MOTD_LINES {
            return Err(format!("server.motd: at most {MAX_MOTD_LINES} lines"));
        }
        if self.server.key.trim().is_empty() {
            return Err("server.key must name the key file".into());
        }
        self.start_minutes()?;
        self.weather()?;
        Ok(())
    }

    /// The non-blank lines of `server.motd`, trimmed.
    pub fn motd_lines(&self) -> impl Iterator<Item = &str> {
        self.server.motd.lines().map(str::trim).filter(|l| !l.is_empty())
    }

    /// The weather hash to send, 0 for none.
    pub fn weather(&self) -> Result<u32, String> {
        weather_hash(&self.world.weather)
    }

    /// Minutes since midnight of `world.time`.
    pub fn start_minutes(&self) -> Result<u16, String> {
        let bad = || format!("world.time {:?} is not HH:MM", self.world.time);
        let (h, m) = self.world.time.split_once(':').ok_or_else(bad)?;
        let (h, m): (u16, u16) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
        if h > 23 || m > 59 {
            return Err(bad());
        }
        Ok(h * 60 + m)
    }

    /// Bounds for the secure channel's handshake and session state (`vicemp_secure::Limits`).
    pub fn secure_limits(&self) -> vicemp_secure::Limits {
        let timeout_us = self.network.timeout_ms * 1000;
        vicemp_secure::Limits {
            handshakes_per_second: self.network.max_handshakes_per_second,
            // Every player, plus as many again joining or being refused at once.
            max_sessions: usize::from(self.server.max_players) * 2 + 32,
            max_unconfirmed: 256,
            idle_timeout_us: timeout_us,
            unconfirmed_timeout_us: 5_000_000,
        }
    }

    pub fn required_build(&self) -> Option<[u8; 8]> {
        vicemp_protocol::parse_build_id(&self.game.required_build)
    }
}

/// Most lines `server.motd` may have (each is one reliable event per joining player).
pub const MAX_MOTD_LINES: usize = 20;

/// A relative path with no `..`, root, drive or `:`, judged the same on every platform (both `/`
/// and `\` separate), so files the server writes stay in its folder.
fn inside_server_folder(path: &str) -> bool {
    !path.starts_with(['/', '\\']) && !path.contains(':') && path.split(['/', '\\']).all(|part| part != "..")
}

/// `world.weather` as the hash the game takes: empty is 0 (leave the game's weather), `0x...` is
/// taken as written, and a name is hashed with Jenkins one-at-a-time over its lowercase ASCII
/// (`joaat`, the same function as ScriptHook VI's `atStringHash`). Weather names and their hashes
/// are ScriptHook VI's (`samples/trainer/trainer_models.inc` `kWeatherList`, names from
/// ragetools/vi-data; commit 013488cf5df54dd37fa4eea86fb6bb32750ad223), where `SET_WEATHER_TYPE`
/// with them was checked in game (`docs/TRAINER.md`, 2026-11-26 and 2026-12-06).
pub fn weather_hash(text: &str) -> Result<u32, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(0);
    }
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return u32::from_str_radix(hex, 16).map_err(|_| format!("world.weather {t:?} is not a hex hash"));
    }
    match WEATHER_NAMES.iter().find(|n| n.eq_ignore_ascii_case(t)) {
        Some(name) => Ok(joaat(name)),
        None => {
            Err(format!("world.weather {t:?} is not a known weather name (one of {}, or a 0x hash)", WEATHER_NAMES.join(", ")))
        }
    }
}

/// The weather names in ScriptHook VI's `kWeatherList` (`samples/trainer/trainer_models.inc`,
/// commit 013488cf5df54dd37fa4eea86fb6bb32750ad223). Only these are taken by name, so a typo is an
/// error here and never an unknown hash sent to every game.
pub const WEATHER_NAMES: [&str; 24] = [
    "AM_Clear",
    "SUNNY",
    "AM_Sunny",
    "FOG",
    "AM_VeryFoggy",
    "AM_HighPressure_Su",
    "AM_Fog",
    "OVERCAST",
    "HURRICANE",
    "AM_Clear_Au",
    "AM_Mixed",
    "AM_Hurricane",
    "AM_Overcast",
    "THUNDERSTORM",
    "HIGHPRESSURE",
    "MISTY",
    "CLOUDS",
    "OVERCASTDARK",
    "DRIZZLE",
    "RAIN",
    "THUNDER",
    "SHOWER",
    "HAIL",
    "SandStorm",
];

fn joaat(s: &str) -> u32 {
    let mut h: u32 = 0;
    for b in s.bytes() {
        h = h.wrapping_add(b.to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weather_names_hash_to_the_cited_values() {
        // ScriptHook VI samples/trainer/trainer_models.inc kWeatherList.
        assert_eq!(weather_hash("SUNNY"), Ok(0x614A_1F91));
        assert_eq!(weather_hash("THUNDERSTORM"), Ok(0x7C1C_4A13));
        assert_eq!(weather_hash("HURRICANE"), Ok(0x320D_0951));
        assert_eq!(weather_hash("AM_Sunny"), Ok(0x57F5_3C65));
        assert_eq!(weather_hash(""), Ok(0));
        assert_eq!(weather_hash("0x614A1F91"), Ok(0x614A_1F91));
        assert!(weather_hash("sun ny").is_err());
        assert!(weather_hash("NOPE").is_err(), "an unknown name is not hashed and sent");
        assert_eq!(weather_hash("thunderstorm"), Ok(0x7C1C_4A13), "names are case-insensitive");
        // Every hash in kWeatherList, in its order (trainer_models.inc lines 1477-1500).
        let cited: [u32; 24] = [
            0xCF3A0F21, 0x614A1F91, 0x57F53C65, 0xD61BDE01, 0x6563BA05, 0xF1444588, 0x9033FF87, 0xBB898D2D, 0x320D0951,
            0xA0730CC0, 0xE606165B, 0x03653F47, 0x5EBC0DF0, 0x7C1C4A13, 0xF5A87B65, 0x5974E8E5, 0x30FDAF5C, 0x19D4F1D9,
            0x995C7F44, 0x54A69840, 0xB677829F, 0xE72679D5, 0x75A9E268, 0xB17F6111,
        ];
        for (name, hash) in WEATHER_NAMES.iter().zip(cited) {
            assert_eq!(weather_hash(name), Ok(hash), "{name}");
        }
        assert!(weather_hash("0xZZ").is_err());
    }

    #[test]
    fn example_file_parses() {
        let cfg = Config::parse(include_str!("../../../server/server.toml")).unwrap();
        assert_eq!(cfg.server.tick_rate, 20);
        assert_eq!(cfg.network, NetworkSection::default());
        assert_eq!(cfg.start_minutes().unwrap(), 12 * 60);
        assert_eq!(cfg.server.key, "server.key");
        assert_eq!(cfg.network.max_handshakes_per_second, 50);
        assert_eq!(cfg.combat, CombatSection::default());
    }

    #[test]
    fn empty_is_defaults() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[test]
    fn rejects_typos_and_bad_values() {
        assert!(Config::parse("[server]\nmax_player = 3").is_err());
        assert!(Config::parse("[server]\ntick_rate = 0").is_err());
        assert!(Config::parse("[game]\nrequired_build = \"abc\"").is_err());
        assert!(Config::parse("[world]\ntime = \"25:00\"").is_err());
        assert!(Config::parse("[combat]\nmax_range = 0").is_err());
        assert!(Config::parse("[combat]\nmax_hits_per_second = 2\nhit_burst = 3").is_err());
        assert!(Config::parse("[combat]\nmax_health_gain_per_second = 10001").is_err());
        assert!(Config::parse("[world]\nweather = \"not a name\"").is_err());
        assert!(Config::parse("[network]\npings_every_ms = 100").is_err());
        assert_eq!(Config::parse("[network]\npings_every_ms = 0").unwrap().network.pings_every_ms, 0);
        assert!(Config::parse("[game]\nrequired_build = \"\"").unwrap().required_build().is_none());
        assert!(Config::parse("[network]\nmax_handshakes_per_second = 0").is_err());
        assert!(Config::parse("[server]\nkey = \" \"").is_err());
    }

    #[test]
    fn operator_keys_are_checked() {
        let d = Config::default();
        assert_eq!(d.network.max_players_per_address, 4);
        assert!(d.server.allowlist.is_empty() && d.server.motd.is_empty() && d.server.log_file.is_empty());
        let ok = Config::parse(
            "[server]\nallowlist = \"allowlist.toml\"\nlog_file = \"logs/server.log\"\nmotd = \"\"\"\nWelcome!\n\n  Be nice.  \n\"\"\"\n[network]\nmax_players_per_address = 0",
        )
        .unwrap();
        assert_eq!(ok.motd_lines().collect::<Vec<_>>(), ["Welcome!", "Be nice."], "blank lines dropped, trimmed");
        assert_eq!(ok.network.max_players_per_address, 0, "0 is no limit");
        for bad in [
            "[server]\nallowlist = \"../allow.toml\"",
            "[server]\nallowlist = \"/etc/allow.toml\"",
            "[server]\nlog_file = \"C:/logs/server.log\"",
            "[server]\nlog_file = \"\\\\\\\\host\\\\share\\\\server.log\"",
            "[server]\nlog_file = \"logs/../../server.log\"",
            "[server]\nlog_file = \"logs\\\\..\\\\..\\\\server.log\"",
            "[network]\nmax_players_per_address = -1",
            "[server]\nmotd = \"tab\\there\"",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
        let long = format!("[server]\nmotd = \"{}\"", "x".repeat(vicemp_protocol::MAX_CHAT + 1));
        assert!(Config::parse(&long).is_err(), "a line longer than a chat line");
        let fits = format!("[server]\nmotd = \"{}\"", "x".repeat(vicemp_protocol::MAX_CHAT));
        assert!(Config::parse(&fits).is_ok());
        let many = format!("[server]\nmotd = \"{}\"", "line\\n".repeat(MAX_MOTD_LINES + 1));
        assert!(Config::parse(&many).is_err(), "too many lines");
    }
}
