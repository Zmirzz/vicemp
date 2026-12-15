//! Reliable ordered events: delivered exactly once, in send order, per connection.

use crate::MAX_NAME;
use crate::codec::{Error, Reader, Result, Writer};
use crate::types::{EntityKind, MAX_COORD, NetId, Owner, PlayerId, TransformState, WorldId};

/// Largest encoded event. Any single event fits in an otherwise empty packet
/// (`MAX_PACKET - HEADER_LEN - reliable-part overhead`), so the reliable channel cannot stall
/// on an event that never fits.
pub const MAX_EVENT_LEN: usize = 1024;

/// Longest chat line a client may send, bytes of UTF-8.
pub const MAX_SAY: usize = 150;
/// Longest chat line the server sends, bytes of UTF-8.
pub const MAX_CHAT: usize = 200;

/// Most entries in one [`Event::PlayerPings`]; the server splits longer lists over several.
pub const MAX_PING_ENTRIES: usize = 255;

/// Largest [`Event::GiveWeapon`] amount: that many times the weapon's standard amount (ScriptHook
/// VI's trainer offers 1 to 10).
pub const MAX_WEAPON_AMOUNT: u16 = 10;

/// Why a player left, as told to the others.
pub mod leave_reason {
    pub const QUIT: u8 = 1;
    pub const TIMEOUT: u8 = 2;
    pub const KICKED: u8 = 3;
    pub const REPLACED: u8 = 4;
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A player joined (also sent for everyone already present, right after Welcome).
    PlayerJoined {
        id: PlayerId,
        name: String,
    },
    PlayerLeft {
        id: PlayerId,
        reason: u8,
    },
    /// An entity entered this client's interest (or was created). The receiver creates its
    /// representation if its game supports the kind.
    EntitySpawn {
        id: NetId,
        kind: EntityKind,
        model: u32,
        owner: Owner,
        world: WorldId,
        state: TransformState,
    },
    /// An entity left this client's interest or was destroyed.
    EntityDespawn {
        id: NetId,
    },
    /// Simulation ownership moved. A client that now owns the entity starts sending its state.
    OwnerChanged {
        id: NetId,
        owner: Owner,
    },
    /// The server's world clock: minutes since midnight and how many real milliseconds one game
    /// minute lasts (0 = frozen).
    WorldTime {
        minutes: u16,
        ms_per_minute: u32,
    },
    /// The server's weather, as a game weather type hash (0 = leave the game's own weather).
    Weather {
        kind: u32,
    },
    /// c→s: the sender's own character's health, sent when it changes.
    ReportVitals {
        vitals: Vitals,
    },
    /// s→c: a player character's health, as its owner last reported it.
    Vitals {
        id: NetId,
        vitals: Vitals,
    },
    /// c→s: the sender's game saw `target` (a player character it shows) lose `amount` health.
    /// A claim, checked by the server before anything happens.
    Hit {
        target: NetId,
        amount: u16,
    },
    /// s→c: apply `amount` damage to your own character; `by` dealt it.
    Damage {
        by: PlayerId,
        amount: u16,
    },
    /// s→c: put your own character at `pos` (the position as clients report it in their state).
    /// Ordered by the server (a script or the console), never by another client.
    Teleport {
        pos: [f64; 3],
    },
    /// s→c: set your own character's health to `health` (0 kills it). Values above the
    /// character's maximum are taken as the maximum.
    SetHealth {
        health: u16,
    },
    /// c→s: a line the player typed. The server decides what happens to it (shown to others, a
    /// command, or nothing).
    Say {
        text: String,
    },
    /// s→c: a chat line to show. `from` is the player who said it, or `None` for the server itself
    /// (scripts and the console).
    Chat {
        from: Option<PlayerId>,
        text: String,
    },
    /// s→c: players' round-trip times as the server measured them, milliseconds (65535 = that or
    /// more). Players not measured yet are left out; a list longer than [`MAX_PING_ENTRIES`] comes
    /// in several events.
    PlayerPings {
        entries: Vec<(PlayerId, u16)>,
    },
    /// s→c: give your own character the weapon `weapon` (an item hash, opaque to the network
    /// layer: only a game adapter can interpret it). `amount` 0 or 1 is the game's own amount;
    /// more is that many times the standard amount, at most [`MAX_WEAPON_AMOUNT`]. Ordered by the
    /// server (a script or the console), never by another client.
    GiveWeapon {
        weapon: u32,
        amount: u16,
    },
}

/// Largest health value accepted. Far above what the game uses (200 for a player); it only keeps
/// garbage out.
pub const MAX_HEALTH: u16 = 10_000;

/// A character's health: `health` of `max`; 0 is dead.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Vitals {
    pub health: u16,
    pub max: u16,
}

impl Vitals {
    fn encode(&self, w: &mut Writer) {
        w.u16(self.health);
        w.u16(self.max);
    }

    fn decode(r: &mut Reader) -> Result<Self> {
        let v = Self { health: r.u16()?, max: r.u16()? };
        if v.max == 0 || v.max > MAX_HEALTH || v.health > v.max {
            return Err(Error::BadValue("vitals"));
        }
        Ok(v)
    }

    pub fn dead(&self) -> bool {
        self.health == 0
    }
}

const T_PLAYER_JOINED: u16 = 1;
const T_PLAYER_LEFT: u16 = 2;
const T_ENTITY_SPAWN: u16 = 3;
const T_ENTITY_DESPAWN: u16 = 4;
const T_OWNER_CHANGED: u16 = 5;
const T_WORLD_TIME: u16 = 6;
const T_WEATHER: u16 = 7;
const T_REPORT_VITALS: u16 = 8;
const T_VITALS: u16 = 9;
const T_HIT: u16 = 10;
const T_DAMAGE: u16 = 11;
const T_TELEPORT: u16 = 12;
const T_SET_HEALTH: u16 = 13;
const T_SAY: u16 = 14;
const T_CHAT: u16 = 15;
const T_PLAYER_PINGS: u16 = 16;
const T_GIVE_WEAPON: u16 = 17;

impl Event {
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut w = Writer::new();
        match self {
            Event::PlayerJoined { id, name } => {
                w.u16(T_PLAYER_JOINED);
                w.u16(id.0);
                w.str(name, MAX_NAME);
            }
            Event::PlayerLeft { id, reason } => {
                w.u16(T_PLAYER_LEFT);
                w.u16(id.0);
                w.u8(*reason);
            }
            Event::EntitySpawn { id, kind, model, owner, world, state } => {
                w.u16(T_ENTITY_SPAWN);
                w.u32(id.0);
                w.u8(*kind as u8);
                w.u32(*model);
                w.u16(owner.to_wire());
                w.u16(world.0);
                state.encode(&mut w);
            }
            Event::EntityDespawn { id } => {
                w.u16(T_ENTITY_DESPAWN);
                w.u32(id.0);
            }
            Event::OwnerChanged { id, owner } => {
                w.u16(T_OWNER_CHANGED);
                w.u32(id.0);
                w.u16(owner.to_wire());
            }
            Event::WorldTime { minutes, ms_per_minute } => {
                w.u16(T_WORLD_TIME);
                w.u16(*minutes);
                w.u32(*ms_per_minute);
            }
            Event::Weather { kind } => {
                w.u16(T_WEATHER);
                w.u32(*kind);
            }
            Event::ReportVitals { vitals } => {
                w.u16(T_REPORT_VITALS);
                vitals.encode(&mut w);
            }
            Event::Vitals { id, vitals } => {
                w.u16(T_VITALS);
                w.u32(id.0);
                vitals.encode(&mut w);
            }
            Event::Hit { target, amount } => {
                w.u16(T_HIT);
                w.u32(target.0);
                w.u16(*amount);
            }
            Event::Damage { by, amount } => {
                w.u16(T_DAMAGE);
                w.u16(by.0);
                w.u16(*amount);
            }
            Event::Teleport { pos } => {
                w.u16(T_TELEPORT);
                pos.iter().for_each(|v| w.f64(*v));
            }
            Event::SetHealth { health } => {
                w.u16(T_SET_HEALTH);
                w.u16(*health);
            }
            Event::Say { text } => {
                w.u16(T_SAY);
                w.str(text, MAX_SAY);
            }
            Event::Chat { from, text } => {
                w.u16(T_CHAT);
                w.u16(from.map_or(0, |p| p.0));
                w.str(text, MAX_CHAT);
            }
            Event::PlayerPings { entries } => {
                if entries.len() > MAX_PING_ENTRIES {
                    return Err(Error::BadValue("too many ping entries"));
                }
                w.u16(T_PLAYER_PINGS);
                w.u8(entries.len() as u8);
                for (id, ms) in entries {
                    w.u16(id.0);
                    w.u16(*ms);
                }
            }
            Event::GiveWeapon { weapon, amount } => {
                w.u16(T_GIVE_WEAPON);
                w.u32(*weapon);
                w.u16(*amount);
            }
        }
        if w.buf.len() > MAX_EVENT_LEN {
            return Err(Error::TooBig(w.buf.len()));
        }
        Ok(w.buf)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_EVENT_LEN {
            return Err(Error::TooBig(bytes.len()));
        }
        let mut r = Reader::new(bytes);
        let ev = match r.u16()? {
            T_PLAYER_JOINED => Event::PlayerJoined { id: player(&mut r)?, name: r.str(MAX_NAME)? },
            T_PLAYER_LEFT => Event::PlayerLeft { id: player(&mut r)?, reason: r.u8()? },
            T_ENTITY_SPAWN => Event::EntitySpawn {
                id: net_id(&mut r)?,
                kind: EntityKind::from_wire(r.u8()?)?,
                model: r.u32()?,
                owner: Owner::from_wire(r.u16()?),
                world: WorldId(r.u16()?),
                state: TransformState::decode(&mut r)?,
            },
            T_ENTITY_DESPAWN => Event::EntityDespawn { id: net_id(&mut r)? },
            T_OWNER_CHANGED => Event::OwnerChanged { id: net_id(&mut r)?, owner: Owner::from_wire(r.u16()?) },
            T_WORLD_TIME => {
                let minutes = r.u16()?;
                if minutes >= 24 * 60 {
                    return Err(Error::BadValue("minutes of day"));
                }
                Event::WorldTime { minutes, ms_per_minute: r.u32()? }
            }
            T_WEATHER => Event::Weather { kind: r.u32()? },
            T_REPORT_VITALS => Event::ReportVitals { vitals: Vitals::decode(&mut r)? },
            T_VITALS => Event::Vitals { id: net_id(&mut r)?, vitals: Vitals::decode(&mut r)? },
            T_HIT => {
                let target = net_id(&mut r)?;
                match r.u16()? {
                    0 => return Err(Error::BadValue("hit of 0")),
                    amount => Event::Hit { target, amount },
                }
            }
            T_DAMAGE => {
                let by = player(&mut r)?;
                match r.u16()? {
                    0 => return Err(Error::BadValue("damage of 0")),
                    amount => Event::Damage { by, amount },
                }
            }
            T_TELEPORT => {
                let pos = [r.f64()?, r.f64()?, r.f64()?];
                if pos.iter().any(|v| !v.is_finite() || v.abs() > MAX_COORD) {
                    return Err(Error::BadValue("teleport position out of range"));
                }
                Event::Teleport { pos }
            }
            T_SET_HEALTH => match r.u16()? {
                h if h > MAX_HEALTH => return Err(Error::BadValue("health")),
                health => Event::SetHealth { health },
            },
            T_SAY => match r.str(MAX_SAY)? {
                t if t.trim().is_empty() => return Err(Error::BadValue("empty chat line")),
                text => Event::Say { text },
            },
            T_CHAT => {
                let from = match r.u16()? {
                    0 => None,
                    v => Some(PlayerId(v)),
                };
                Event::Chat { from, text: r.str(MAX_CHAT)? }
            }
            T_PLAYER_PINGS => {
                let n = r.u8()? as usize;
                let mut entries = Vec::with_capacity(n);
                for _ in 0..n {
                    entries.push((player(&mut r)?, r.u16()?));
                }
                Event::PlayerPings { entries }
            }
            T_GIVE_WEAPON => {
                let weapon = r.u32()?;
                if weapon == 0 {
                    return Err(Error::BadValue("weapon 0"));
                }
                match r.u16()? {
                    a if a > MAX_WEAPON_AMOUNT => return Err(Error::BadValue("weapon amount")),
                    amount => Event::GiveWeapon { weapon, amount },
                }
            }
            t => return Err(Error::UnknownEvent(t)),
        };
        r.finish()?;
        Ok(ev)
    }
}

fn player(r: &mut Reader) -> Result<PlayerId> {
    match r.u16()? {
        0 => Err(Error::BadValue("player id 0")),
        v => Ok(PlayerId(v)),
    }
}

pub(crate) fn net_id(r: &mut Reader) -> Result<NetId> {
    match r.u32()? {
        0 => Err(Error::BadValue("net id 0")),
        v => Ok(NetId(v)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn samples() -> Vec<Event> {
        vec![
            Event::PlayerJoined { id: PlayerId(3), name: "Tester".into() },
            Event::PlayerLeft { id: PlayerId(3), reason: leave_reason::TIMEOUT },
            Event::EntitySpawn {
                id: NetId(77),
                kind: EntityKind::Player,
                model: 0xdead_beef,
                owner: Owner::Player(PlayerId(2)),
                world: WorldId(1),
                state: TransformState::with_yaw([1.0, 2.0, 3.0], 0.5, [0.0; 3]),
            },
            Event::EntityDespawn { id: NetId(77) },
            Event::OwnerChanged { id: NetId(77), owner: Owner::Server },
            Event::WorldTime { minutes: 720, ms_per_minute: 2000 },
            Event::Weather { kind: 42 },
            Event::ReportVitals { vitals: Vitals { health: 150, max: 200 } },
            Event::Vitals { id: NetId(77), vitals: Vitals { health: 0, max: 200 } },
            Event::Hit { target: NetId(77), amount: 25 },
            Event::Damage { by: PlayerId(2), amount: 25 },
            Event::Teleport { pos: [-1200.5, 300.25, 18.0] },
            Event::SetHealth { health: 0 },
            Event::SetHealth { health: 200 },
            Event::Say { text: "hello, Vice City ünïcode".into() },
            Event::Chat { from: Some(PlayerId(4)), text: "hi".into() },
            Event::Chat { from: None, text: "Server restarting in 5 minutes".into() },
            Event::PlayerPings { entries: vec![(PlayerId(1), 42), (PlayerId(7), u16::MAX)] },
            Event::PlayerPings { entries: vec![] },
            Event::GiveWeapon { weapon: 0x9B87_7501, amount: 1 },
            Event::GiveWeapon { weapon: u32::MAX, amount: MAX_WEAPON_AMOUNT },
        ]
    }

    #[test]
    fn rejects_impossible_vitals_and_zero_hits() {
        let bad = |health: u16, max: u16| {
            let mut w = Writer::new();
            w.u16(T_REPORT_VITALS);
            w.u16(health);
            w.u16(max);
            Event::decode(&w.buf).is_err()
        };
        assert!(bad(201, 200), "health above max");
        assert!(bad(0, 0), "max 0");
        assert!(bad(1, MAX_HEALTH + 1), "absurd max");
        assert!(!bad(0, 200), "dead is fine");
        let mut w = Writer::new();
        w.u16(T_HIT);
        w.u32(5);
        w.u16(0);
        assert!(Event::decode(&w.buf).is_err());
    }

    #[test]
    fn weapon_gifts_are_bounded() {
        let give = |weapon: u32, amount: u16| {
            let mut w = Writer::new();
            w.u16(T_GIVE_WEAPON);
            w.u32(weapon);
            w.u16(amount);
            Event::decode(&w.buf)
        };
        assert!(give(0x9B87_7501, 0).is_ok());
        assert!(give(0x9B87_7501, MAX_WEAPON_AMOUNT).is_ok());
        assert!(give(0x9B87_7501, MAX_WEAPON_AMOUNT + 1).is_err(), "amount over the limit");
        assert!(give(0, 1).is_err(), "no weapon 0");
    }

    #[test]
    fn chat_lines_are_bounded_and_clean() {
        let say = |text: &[u8]| {
            let mut w = Writer::new();
            w.u16(T_SAY);
            w.u8(text.len() as u8);
            w.bytes(text);
            Event::decode(&w.buf)
        };
        assert!(say(b"hi").is_ok());
        assert!(say(b"   ").is_err(), "blank");
        assert!(say(br"a\nb").is_ok(), "a backslash and an n are text");
        assert!(say(b"a\x07b").is_err(), "a bell is a control character");
        assert!(say(&[b'a', 0x0a, b'b']).is_err(), "a newline is a control character");
        assert!(say(&[0xff, 0xfe]).is_err(), "not UTF-8");
        assert!(say(&[b'x'; MAX_SAY + 1]).is_err(), "too long");
        // Encoding cuts at a character boundary instead of sending too much.
        let long = "é".repeat(MAX_SAY);
        let bytes = Event::Say { text: long }.encode().unwrap();
        match Event::decode(&bytes).unwrap() {
            Event::Say { text } => assert!(text.len() <= MAX_SAY && text.chars().all(|c| c == 'é')),
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn rejects_far_teleports_and_absurd_health() {
        let teleport = |pos: [f64; 3]| {
            let mut w = Writer::new();
            w.u16(T_TELEPORT);
            pos.iter().for_each(|v| w.f64(*v));
            Event::decode(&w.buf)
        };
        assert!(teleport([0.0, 0.0, MAX_COORD + 1.0]).is_err());
        assert!(teleport([f64::NAN, 0.0, 0.0]).is_err());
        assert!(teleport([f64::INFINITY, 0.0, 0.0]).is_err());
        assert!(teleport([MAX_COORD, -MAX_COORD, 0.0]).is_ok());
        let mut w = Writer::new();
        w.u16(T_SET_HEALTH);
        w.u16(MAX_HEALTH + 1);
        assert!(Event::decode(&w.buf).is_err());
    }

    #[test]
    fn ping_lists_are_bounded() {
        let full: Vec<(PlayerId, u16)> = (1..=MAX_PING_ENTRIES as u16).map(|i| (PlayerId(i), i)).collect();
        let bytes = Event::PlayerPings { entries: full.clone() }.encode().unwrap();
        assert!(bytes.len() <= MAX_EVENT_LEN);
        assert_eq!(Event::decode(&bytes).unwrap(), Event::PlayerPings { entries: full.clone() });
        let mut over = full;
        over.push((PlayerId(999), 1));
        assert!(Event::PlayerPings { entries: over }.encode().is_err());
        let mut w = Writer::new();
        w.u16(T_PLAYER_PINGS);
        w.u8(1);
        w.u16(0);
        w.u16(10);
        assert!(Event::decode(&w.buf).is_err(), "player id 0");
    }

    #[test]
    fn round_trip() {
        for ev in samples() {
            let bytes = ev.encode().unwrap();
            assert_eq!(Event::decode(&bytes).unwrap(), ev);
        }
    }

    #[test]
    fn truncations_never_panic() {
        for ev in samples() {
            let bytes = ev.encode().unwrap();
            for n in 0..bytes.len() {
                assert!(Event::decode(&bytes[..n]).is_err());
            }
        }
        assert!(Event::decode(&[0xff, 0xff]).is_err());
    }
}
