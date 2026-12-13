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
    /// Game weather type hash; 0 leaves each client's own weather.
    pub weather: u32,
    pub max_entities: usize,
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
        Self { time: "12:00".into(), ms_per_minute: 2000, weather: 0, max_entities: 4096 }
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
        self.start_minutes()?;
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(Config::parse("[game]\nrequired_build = \"\"").unwrap().required_build().is_none());
    }
}
