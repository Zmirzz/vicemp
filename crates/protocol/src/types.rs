//! Shared value types: identifiers, entity kinds and the replicated transform.

use crate::codec::{Error, Reader, Result, Writer};

/// A connected player's id, assigned by the server. 0 is the server itself and never a player.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlayerId(pub u16);

impl PlayerId {
    pub const SERVER: PlayerId = PlayerId(0);
}

/// A network entity id, assigned by the server, unique while the entity exists. 0 is invalid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NetId(pub u32);

/// A world instance ("virtual world" / dimension). Entities only see entities in the same world.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct WorldId(pub u16);

/// Who simulates an entity and is allowed to send its state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Owner {
    /// Nobody simulates it: the server holds its last state.
    Server,
    Player(PlayerId),
}

impl Owner {
    pub fn to_wire(self) -> u16 {
        match self {
            Owner::Server => 0,
            Owner::Player(p) => p.0,
        }
    }
    pub fn from_wire(v: u16) -> Self {
        if v == 0 { Owner::Server } else { Owner::Player(PlayerId(v)) }
    }
}

/// The kinds of entity the protocol knows. Whether a client's game can represent a kind is a
/// separate question, answered by its `GameApi` capabilities.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum EntityKind {
    /// A connected player's character.
    Player = 1,
    Vehicle = 2,
    Object = 3,
}

impl EntityKind {
    pub fn from_wire(v: u8) -> Result<Self> {
        match v {
            1 => Ok(EntityKind::Player),
            2 => Ok(EntityKind::Vehicle),
            3 => Ok(EntityKind::Object),
            _ => Err(Error::BadValue("entity kind")),
        }
    }
}

/// Largest coordinate magnitude accepted, metres. Far beyond any playable map; it only keeps
/// garbage out of interest math.
pub const MAX_COORD: f64 = 1.0e6;
/// Largest speed accepted in a state, m/s.
pub const MAX_SPEED: f32 = 1000.0;

/// Transform state flag bits. Only bits defined here are kept; others are rejected.
pub mod state_flags {
    /// The owning client reports the entity as paused (menu, pause screen).
    pub const PAUSED: u16 = 1 << 0;
    /// The entity is dead or destroyed in its owner's game.
    pub const DEAD: u16 = 1 << 1;
    /// What a player character is doing, as its owner's game reports it.
    pub const SHOOTING: u16 = 1 << 2;
    pub const MELEE: u16 = 1 << 3;
    pub const RUNNING: u16 = 1 << 4;
    pub const SPRINTING: u16 = 1 << 5;
    pub const JUMPING: u16 = 1 << 6;
    pub const RELOADING: u16 = 1 << 7;
    pub const ACTIONS: u16 = SHOOTING | MELEE | RUNNING | SPRINTING | JUMPING | RELOADING;
    pub const ALL: u16 = PAUSED | DEAD | ACTIONS;
}

/// The replicated state of one entity: what every client needs to place and move it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransformState {
    /// World position, metres.
    pub pos: [f64; 3],
    /// Orientation quaternion (x, y, z, w), normalised.
    pub rot: [f32; 4],
    /// Linear velocity, m/s.
    pub vel: [f32; 3],
    pub flags: u16,
}

impl Default for TransformState {
    fn default() -> Self {
        Self { pos: [0.0; 3], rot: [0.0, 0.0, 0.0, 1.0], vel: [0.0; 3], flags: 0 }
    }
}

impl TransformState {
    pub const WIRE_LEN: usize = 3 * 8 + 4 * 4 + 3 * 4 + 2;

    /// A state with a yaw-only rotation (radians, counter-clockwise about +z).
    pub fn with_yaw(pos: [f64; 3], yaw: f32, vel: [f32; 3]) -> Self {
        let (s, c) = (yaw * 0.5).sin_cos();
        Self { pos, rot: [0.0, 0.0, s, c], vel, flags: 0 }
    }

    /// Yaw angle of the rotation about +z, radians in (-π, π].
    pub fn yaw(&self) -> f32 {
        let [x, y, z, w] = self.rot;
        (2.0 * (w * z + x * y)).atan2(1.0 - 2.0 * (y * y + z * z))
    }

    pub fn encode(&self, w: &mut Writer) {
        self.pos.iter().for_each(|v| w.f64(*v));
        self.rot.iter().for_each(|v| w.f32(*v));
        self.vel.iter().for_each(|v| w.f32(*v));
        w.u16(self.flags);
    }

    /// Decodes and validates: finite values, bounded coordinates and speed, a unit-ish
    /// quaternion (renormalised), only known flag bits.
    pub fn decode(r: &mut Reader) -> Result<Self> {
        let pos = [r.f64()?, r.f64()?, r.f64()?];
        let mut rot = [r.f32()?, r.f32()?, r.f32()?, r.f32()?];
        let vel = [r.f32()?, r.f32()?, r.f32()?];
        let flags = r.u16()?;
        if pos.iter().any(|v| v.abs() > MAX_COORD) {
            return Err(Error::BadValue("position out of range"));
        }
        let speed = (vel[0] * vel[0] + vel[1] * vel[1] + vel[2] * vel[2]).sqrt();
        if speed > MAX_SPEED {
            return Err(Error::BadValue("velocity out of range"));
        }
        let norm = rot.iter().map(|v| v * v).sum::<f32>().sqrt();
        if !(0.5..=1.5).contains(&norm) {
            return Err(Error::BadValue("rotation not a unit quaternion"));
        }
        rot.iter_mut().for_each(|v| *v /= norm);
        if flags & !state_flags::ALL != 0 {
            return Err(Error::BadValue("unknown state flags"));
        }
        Ok(Self { pos, rot, vel, flags })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaw_round_trip() {
        for yaw in [-3.0f32, -1.0, 0.0, 0.5, 2.0, 3.1] {
            let s = TransformState::with_yaw([0.0; 3], yaw, [0.0; 3]);
            assert!((s.yaw() - yaw).abs() < 1e-5, "{yaw} -> {}", s.yaw());
        }
    }

    #[test]
    fn decode_validates() {
        let good = TransformState::with_yaw([1.0, 2.0, 3.0], 1.0, [1.0, 0.0, 0.0]);
        let mut w = Writer::new();
        good.encode(&mut w);
        assert_eq!(w.buf.len(), TransformState::WIRE_LEN);
        assert_eq!(TransformState::decode(&mut Reader::new(&w.buf)).unwrap(), good);

        for bad in [
            TransformState { pos: [2.0e6, 0.0, 0.0], ..good },
            TransformState { vel: [5000.0, 0.0, 0.0], ..good },
            TransformState { rot: [0.0; 4], ..good },
            TransformState { flags: 0x8000, ..good },
        ] {
            let mut w = Writer::new();
            bad.encode(&mut w);
            assert!(TransformState::decode(&mut Reader::new(&w.buf)).is_err(), "{bad:?}");
        }
    }
}
