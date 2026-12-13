//! The server's entity registry: network ids, kinds, simulation ownership, world instances,
//! ownership migration and spatial interest queries.
//!
//! Authority model (ARCHITECTURE.md §5): the server decides which entities exist, who owns
//! them and who may see them. The *owner* simulates an entity in its own game and is the only
//! client whose state updates for it are accepted. The server does not simulate physics.

mod interest;

pub use interest::InterestGrid;

use std::collections::BTreeMap;

use vicemp_protocol::{EntityKind, NetId, Owner, PlayerId, TransformState, WorldId};

#[derive(Clone, Debug, PartialEq)]
pub struct Entity {
    pub id: NetId,
    pub kind: EntityKind,
    /// Game model hash; 0 = the game's default for the kind.
    pub model: u32,
    pub owner: Owner,
    pub world: WorldId,
    pub state: TransformState,
    /// Server time the newest state was accepted, µs.
    pub updated_us: u64,
    /// For `EntityKind::Player`: the player this character belongs to. It is destroyed with
    /// the player and never migrates.
    pub player: Option<PlayerId>,
    /// False until a state has been accepted for an entity created for a player: until then
    /// its position is a placeholder and it is shown to nobody but its owner.
    pub reported: bool,
}

/// Why a state update was not applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateError {
    UnknownEntity,
    NotOwner,
}

/// An ownership change made by [`Registry::player_left`] or [`Registry::migrate_orphans`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Destroyed(NetId),
    OwnerChanged(NetId, Owner),
}

#[derive(Default, Debug)]
pub struct Registry {
    entities: BTreeMap<NetId, Entity>,
    next_id: u32,
    /// Most entities allowed at once; creation fails past it.
    pub capacity: usize,
}

impl Registry {
    pub fn new(capacity: usize) -> Self {
        Self { entities: BTreeMap::new(), next_id: 1, capacity }
    }

    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }

    pub fn get(&self, id: NetId) -> Option<&Entity> {
        self.entities.get(&id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Entity> {
        self.entities.values()
    }

    /// Next free id: monotonic, wrapping past `u32::MAX`, skipping 0 and ids in use, so a
    /// recently destroyed id is not reused while clients may still hold it.
    fn alloc_id(&mut self) -> Option<NetId> {
        if self.entities.len() >= self.capacity {
            return None;
        }
        loop {
            let id = NetId(self.next_id);
            self.next_id = self.next_id.wrapping_add(1).max(1);
            if !self.entities.contains_key(&id) {
                return Some(id);
            }
        }
    }

    /// Creates an entity. `None` when the registry is at capacity.
    pub fn create(
        &mut self,
        kind: EntityKind,
        model: u32,
        owner: Owner,
        world: WorldId,
        state: TransformState,
        now_us: u64,
    ) -> Option<NetId> {
        let id = self.alloc_id()?;
        let player = match (kind, owner) {
            (EntityKind::Player, Owner::Player(p)) => Some(p),
            _ => None,
        };
        let reported = player.is_none();
        self.entities.insert(id, Entity { id, kind, model, owner, world, state, updated_us: now_us, player, reported });
        Some(id)
    }

    pub fn destroy(&mut self, id: NetId) -> Option<Entity> {
        self.entities.remove(&id)
    }

    /// The character entity of `player`, if it has one.
    pub fn player_entity(&self, player: PlayerId) -> Option<NetId> {
        self.entities.values().find(|e| e.player == Some(player)).map(|e| e.id)
    }

    /// Applies a state from `from`, which must own the entity.
    pub fn apply_update(&mut self, from: PlayerId, id: NetId, state: TransformState, now_us: u64) -> Result<(), UpdateError> {
        let e = self.entities.get_mut(&id).ok_or(UpdateError::UnknownEntity)?;
        if e.owner != Owner::Player(from) {
            return Err(UpdateError::NotOwner);
        }
        e.state = state;
        e.updated_us = now_us;
        e.reported = true;
        Ok(())
    }

    pub fn set_owner(&mut self, id: NetId, owner: Owner) -> bool {
        match self.entities.get_mut(&id) {
            Some(e) if e.player.is_none() => {
                e.owner = owner;
                true
            }
            _ => false,
        }
    }

    pub fn set_world(&mut self, id: NetId, world: WorldId) -> bool {
        self.entities.get_mut(&id).map(|e| e.world = world).is_some()
    }

    /// A player left: its character is destroyed; every other entity it owned becomes
    /// server-held (frozen at its last state) until [`Registry::migrate_orphans`] hands it on.
    pub fn player_left(&mut self, player: PlayerId) -> Vec<Change> {
        let mut changes = Vec::new();
        let mine: Vec<NetId> = self.entities.values().filter(|e| e.owner == Owner::Player(player)).map(|e| e.id).collect();
        for id in mine {
            let e = &self.entities[&id];
            if e.player == Some(player) {
                self.entities.remove(&id);
                changes.push(Change::Destroyed(id));
            } else {
                self.entities.get_mut(&id).expect("listed").owner = Owner::Server;
                changes.push(Change::OwnerChanged(id, Owner::Server));
            }
        }
        changes
    }

    /// Hands every server-held, non-player entity to the nearest player whose character is in
    /// the same world and within `radius` metres. Entities with nobody near stay server-held.
    pub fn migrate_orphans(&mut self, radius: f64) -> Vec<Change> {
        let players: Vec<(PlayerId, WorldId, [f64; 3])> =
            self.entities.values().filter(|e| e.reported).filter_map(|e| e.player.map(|p| (p, e.world, e.state.pos))).collect();
        let mut changes = Vec::new();
        for e in self.entities.values_mut().filter(|e| e.owner == Owner::Server && e.player.is_none()) {
            let nearest = players
                .iter()
                .filter(|(_, w, _)| *w == e.world)
                .map(|(p, _, pos)| (*p, dist(pos, &e.state.pos)))
                .filter(|(_, d)| *d <= radius)
                .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
            if let Some((p, _)) = nearest {
                e.owner = Owner::Player(p);
                changes.push(Change::OwnerChanged(e.id, e.owner));
            }
        }
        changes
    }
}

pub(crate) fn dist(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f64) -> TransformState {
        TransformState { pos: [x, 0.0, 0.0], ..Default::default() }
    }

    fn player(reg: &mut Registry, p: u16, x: f64) -> NetId {
        let id = reg.create(EntityKind::Player, 0, Owner::Player(PlayerId(p)), WorldId(0), TransformState::default(), 0).unwrap();
        assert!(!reg.get(id).unwrap().reported);
        reg.apply_update(PlayerId(p), id, at(x), 1).unwrap();
        id
    }

    #[test]
    fn ids_are_unique_nonzero_and_capacity_bounded() {
        let mut reg = Registry::new(2);
        let a = player(&mut reg, 1, 0.0);
        let b = player(&mut reg, 2, 0.0);
        assert_ne!(a, b);
        assert!(a.0 != 0 && b.0 != 0);
        assert!(reg.create(EntityKind::Object, 0, Owner::Server, WorldId(0), at(0.0), 0).is_none());
        reg.destroy(a);
        let c = player(&mut reg, 3, 0.0);
        assert_ne!(c, a, "a destroyed id is not reused at once");
    }

    #[test]
    fn id_allocation_wraps_and_skips_zero() {
        let mut reg = Registry::new(10);
        reg.next_id = u32::MAX;
        assert_eq!(player(&mut reg, 1, 0.0), NetId(u32::MAX));
        assert_eq!(player(&mut reg, 2, 0.0), NetId(1));
    }

    #[test]
    fn only_owner_may_update() {
        let mut reg = Registry::new(10);
        let a = player(&mut reg, 1, 0.0);
        assert_eq!(reg.apply_update(PlayerId(2), a, at(5.0), 1), Err(UpdateError::NotOwner));
        assert_eq!(reg.apply_update(PlayerId(1), NetId(999), at(5.0), 1), Err(UpdateError::UnknownEntity));
        reg.apply_update(PlayerId(1), a, at(5.0), 1).unwrap();
        assert_eq!(reg.get(a).unwrap().state.pos[0], 5.0);
    }

    #[test]
    fn leaving_destroys_character_and_orphans_the_rest() {
        let mut reg = Registry::new(10);
        let a = player(&mut reg, 1, 0.0);
        let _b = player(&mut reg, 2, 50.0);
        let _c = player(&mut reg, 3, 400.0);
        let car = reg.create(EntityKind::Vehicle, 7, Owner::Player(PlayerId(1)), WorldId(0), at(10.0), 0).unwrap();
        let changes = reg.player_left(PlayerId(1));
        assert!(changes.contains(&Change::Destroyed(a)));
        assert!(changes.contains(&Change::OwnerChanged(car, Owner::Server)));
        assert!(reg.set_owner(car, Owner::Server));
        assert!(!reg.set_owner(_b, Owner::Server), "a character's owner never changes");
        let moved = reg.migrate_orphans(300.0);
        assert_eq!(moved, vec![Change::OwnerChanged(car, Owner::Player(PlayerId(2)))], "nearest player in range");
    }

    #[test]
    fn migration_respects_worlds_and_radius() {
        let mut reg = Registry::new(10);
        let b = player(&mut reg, 2, 0.0);
        reg.set_world(b, WorldId(1));
        let car = reg.create(EntityKind::Vehicle, 7, Owner::Server, WorldId(0), at(0.0), 0).unwrap();
        assert!(reg.migrate_orphans(300.0).is_empty(), "other world");
        reg.set_world(b, WorldId(0));
        assert!(reg.migrate_orphans(-1.0).is_empty(), "out of range");
        assert_eq!(reg.migrate_orphans(10.0).len(), 1);
        assert_eq!(reg.get(car).unwrap().owner, Owner::Player(PlayerId(2)));
    }
}
