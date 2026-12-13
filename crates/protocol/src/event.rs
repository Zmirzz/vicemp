//! Reliable ordered events: delivered exactly once, in send order, per connection.

use crate::MAX_NAME;
use crate::codec::{Error, Reader, Result, Writer};
use crate::types::{EntityKind, NetId, Owner, PlayerId, TransformState, WorldId};

/// Largest encoded event. Any single event fits in an otherwise empty packet
/// (`MAX_PACKET - HEADER_LEN - reliable-part overhead`), so the reliable channel cannot stall
/// on an event that never fits.
pub const MAX_EVENT_LEN: usize = 1024;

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
}

const T_PLAYER_JOINED: u16 = 1;
const T_PLAYER_LEFT: u16 = 2;
const T_ENTITY_SPAWN: u16 = 3;
const T_ENTITY_DESPAWN: u16 = 4;
const T_OWNER_CHANGED: u16 = 5;
const T_WORLD_TIME: u16 = 6;
const T_WEATHER: u16 = 7;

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
        ]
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
