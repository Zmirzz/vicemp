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
    /// Outgoing snapshot bytes per client per second; nearest entities go first.
    pub max_send_bytes_per_second: u32,
    /// Entities within this distance of a player's character are replicated to it, metres.
    pub interest_radius: f64,
    pub max_visible_entities: usize,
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
    /// Hits accepted per second from one player (a burst of this many is allowed).
    pub max_hits_per_second: u32,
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
}

impl Default for ResourcesSection {
    fn default() -> Self {
        Self { dir: "resources".into(), start: Vec::new(), memory_mb: 64, call_budget_ms: 50 }
    }
}

impl Default for CombatSection {
    fn default() -> Self {
        Self { pvp: true, max_range: 300.0, max_damage_per_hit: 200, max_hits_per_second: 20 }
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
            max_send_bytes_per_second: 64 * 1024,
            interest_radius: 300.0,
            max_visible_entities: 128,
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
        if self.network.max_packets_per_second == 0 || self.network.max_hellos_per_second == 0 {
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
        if !(1..=4096).contains(&self.resources.memory_mb) || !(1..=10_000).contains(&self.resources.call_budget_ms) {
            return Err("resources.memory_mb must be 1..=4096 and resources.call_budget_ms 1..=10000".into());
        }
        if let Some(bad) = self.resources.start.iter().find(|n| !vicemp_scripting::valid_resource_name(n)) {
            return Err(format!("resources.start: {bad:?} is not a resource name"));
        }
        self.start_minutes()?;
        self.weather()?;
        Ok(())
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

    pub fn required_build(&self) -> Option<[u8; 8]> {
        vicemp_protocol::parse_build_id(&self.game.required_build)
    }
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
    if !t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!("world.weather {t:?} is not a weather name"));
    }
    Ok(joaat(t))
}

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
        assert!(weather_hash("0xZZ").is_err());
    }

    #[test]
    fn example_file_parses() {
        let cfg = Config::parse(include_str!("../../../server/server.toml")).unwrap();
        assert_eq!(cfg.server.tick_rate, 20);
        assert_eq!(cfg.start_minutes().unwrap(), 12 * 60);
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
        assert!(Config::parse("[world]\nweather = \"not a name\"").is_err());
        assert!(Config::parse("[game]\nrequired_build = \"\"").unwrap().required_build().is_none());
    }
}
