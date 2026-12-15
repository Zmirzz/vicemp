//! **Test double.** A simulated game for bots and automated tests: a local player that moves
//! along a scripted path, and a table of "spawned" remote entities whose transforms are recorded.
//!
//! This crate is deliberately separate from the production adapters: `apps/client` does not
//! depend on it (CI checks this, see `.github/workflows/ci.yml`), and nothing here says anything
//! about what the real game supports.

use std::collections::BTreeMap;

use vicemp_game_api::{
    Capability, CapabilitySet, GameApi, GameBuild, GameError, GameHandle, GameResult, KNOWN_BUILDS, LocalPlayer, Readiness,
    RemotePlayerSpec, TransformState, VehicleSpec, Vitals,
};

/// Health every simulated character starts with.
pub const MOCK_VITALS: Vitals = Vitals { health: 200, max: 200 };

/// How the simulated local player moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Path {
    Stand {
        at: [f64; 3],
    },
    /// A circle of `radius` metres around `center`, at `speed` m/s.
    Circle {
        center: [f64; 3],
        radius: f64,
        speed: f64,
    },
}

impl Path {
    pub fn at(&self, t_s: f64) -> TransformState {
        match *self {
            Path::Stand { at } => TransformState { pos: at, ..Default::default() },
            Path::Circle { center, radius, speed } => {
                let w = if radius > 0.0 { speed / radius } else { 0.0 };
                let a = w * t_s;
                let pos = [center[0] + radius * a.cos(), center[1] + radius * a.sin(), center[2]];
                let vel = [(-radius * w * a.sin()) as f32, (radius * w * a.cos()) as f32, 0.0];
                let yaw = (vel[1].atan2(vel[0])) - std::f32::consts::FRAC_PI_2;
                TransformState::with_yaw(pos, yaw, vel)
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MockEntity {
    pub name: String,
    pub model: u32,
    pub transform: TransformState,
    pub writes: u64,
    pub vitals: Vitals,
}

pub struct MockGame {
    pub path: Path,
    pub time_s: f64,
    pub readiness: Readiness,
    pub entities: BTreeMap<GameHandle, MockEntity>,
    pub world_time: Option<u16>,
    pub weather: Option<u32>,
    /// The local player's health.
    pub vitals: Vitals,
    /// Where a server teleport put the local player; it then stays there instead of following
    /// `path`.
    pub teleported: Option<[f64; 3]>,
    /// Weapons the server gave the local player, as `(weapon, amount)`, oldest first.
    pub weapons: Vec<(u32, u16)>,
    next_handle: u64,
    caps: CapabilitySet,
}

impl MockGame {
    pub fn new(path: Path) -> Self {
        Self {
            path,
            time_s: 0.0,
            readiness: Readiness::InWorld,
            entities: BTreeMap::new(),
            world_time: None,
            weather: None,
            vitals: MOCK_VITALS,
            teleported: None,
            weapons: Vec::new(),
            next_handle: 1,
            caps: CapabilitySet::of(&Capability::ALL),
        }
    }

    /// Removes capabilities, to test how the platform degrades.
    pub fn without(mut self, remove: &[Capability]) -> Self {
        self.caps = CapabilitySet::of(&self.caps.iter().filter(|c| !remove.contains(c)).collect::<Vec<_>>());
        self
    }

    pub fn advance(&mut self, dt_s: f64) {
        self.time_s += dt_s;
    }

    fn check(&self, c: Capability) -> GameResult<()> {
        if self.caps.has(c) { Ok(()) } else { Err(GameError::Unsupported(c)) }
    }

    fn spawn(&mut self, name: String, model: u32, transform: TransformState) -> GameHandle {
        let h = GameHandle(self.next_handle);
        self.next_handle += 1;
        self.entities.insert(h, MockEntity { name, model, transform, writes: 0, vitals: MOCK_VITALS });
        h
    }

    /// What the local player's attack does in a game: the entity loses `amount` health.
    pub fn hurt(&mut self, handle: GameHandle, amount: u16) {
        if let Some(e) = self.entities.get_mut(&handle) {
            e.vitals.health = e.vitals.health.saturating_sub(amount);
        }
    }
}

impl GameApi for MockGame {
    fn capabilities(&self) -> CapabilitySet {
        self.caps
    }

    fn build(&self) -> GameResult<GameBuild> {
        self.check(Capability::DetectBuild)?;
        Ok(KNOWN_BUILDS[0])
    }

    fn readiness(&self) -> Readiness {
        if self.caps.has(Capability::DetectReadiness) { self.readiness } else { Readiness::Unknown }
    }

    fn local_player(&self) -> GameResult<LocalPlayer> {
        self.check(Capability::ReadLocalPlayer)?;
        if self.readiness != Readiness::InWorld {
            return Err(GameError::NotReady);
        }
        let vitals = self.caps.has(Capability::ReadHealth).then_some(self.vitals);
        let mut transform = self.path.at(self.time_s);
        if let Some(pos) = self.teleported {
            transform.pos = pos;
        }
        Ok(LocalPlayer { transform, model: 0x1234, vitals })
    }

    fn create_remote_player(&mut self, spec: &RemotePlayerSpec) -> GameResult<GameHandle> {
        self.check(Capability::CreateRemotePlayer)?;
        Ok(self.spawn(spec.name.clone(), spec.model, spec.transform))
    }

    fn create_vehicle(&mut self, spec: &VehicleSpec) -> GameResult<GameHandle> {
        self.check(Capability::CreateVehicle)?;
        Ok(self.spawn(String::new(), spec.model, spec.transform))
    }

    fn destroy_entity(&mut self, handle: GameHandle) -> GameResult<()> {
        self.check(Capability::DestroyEntity)?;
        self.entities.remove(&handle).map(|_| ()).ok_or(GameError::InvalidHandle)
    }

    fn read_transform(&self, handle: GameHandle) -> GameResult<TransformState> {
        self.check(Capability::ReadTransform)?;
        self.entities.get(&handle).map(|e| e.transform).ok_or(GameError::InvalidHandle)
    }

    fn write_transform(&mut self, handle: GameHandle, transform: &TransformState) -> GameResult<()> {
        self.check(Capability::WriteTransform)?;
        let e = self.entities.get_mut(&handle).ok_or(GameError::InvalidHandle)?;
        e.transform = *transform;
        e.writes += 1;
        Ok(())
    }

    fn entity_vitals(&mut self, handle: GameHandle) -> GameResult<Vitals> {
        self.check(Capability::ReadHealth)?;
        self.entities.get(&handle).map(|e| e.vitals).ok_or(GameError::InvalidHandle)
    }

    fn set_entity_health(&mut self, handle: GameHandle, health: u16) -> GameResult<Vitals> {
        self.check(Capability::WriteHealth)?;
        let e = self.entities.get_mut(&handle).ok_or(GameError::InvalidHandle)?;
        // A dead character stays dead: the harder case for the client (it must make a new one).
        // Whether the real game revives one this way is not known.
        if e.vitals.health > 0 {
            e.vitals.health = health.min(e.vitals.max);
        }
        Ok(e.vitals)
    }

    fn damage_local_player(&mut self, amount: u16) -> GameResult<()> {
        self.check(Capability::DamageLocalPlayer)?;
        self.vitals.health = self.vitals.health.saturating_sub(amount);
        Ok(())
    }

    fn teleport_local_player(&mut self, pos: [f64; 3]) -> GameResult<()> {
        self.check(Capability::TeleportLocalPlayer)?;
        if self.readiness != Readiness::InWorld {
            return Err(GameError::NotReady);
        }
        self.teleported = Some(pos);
        Ok(())
    }

    fn set_local_player_health(&mut self, health: u16) -> GameResult<()> {
        self.check(Capability::SetLocalHealth)?;
        // Whether the real game brings a dead player back this way is not known; the mock refuses,
        // the case a client must survive.
        if self.vitals.dead() && health > 0 {
            return Err(GameError::Failed("the local player is dead".into()));
        }
        self.vitals.health = health.min(self.vitals.max);
        Ok(())
    }

    fn give_weapon(&mut self, weapon: u32, amount: u16) -> GameResult<()> {
        self.check(Capability::GiveWeapon)?;
        if self.readiness != Readiness::InWorld {
            return Err(GameError::NotReady);
        }
        self.weapons.push((weapon, amount));
        Ok(())
    }

    fn set_world_time(&mut self, minutes: u16) -> GameResult<()> {
        self.check(Capability::SetWorldTime)?;
        self.world_time = Some(minutes);
        Ok(())
    }

    fn set_weather(&mut self, kind: u32) -> GameResult<()> {
        self.check(Capability::SetWeather)?;
        self.weather = Some(kind);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circle_path_moves_and_reports_velocity() {
        let p = Path::Circle { center: [0.0; 3], radius: 10.0, speed: 5.0 };
        let a = p.at(0.0);
        assert!((a.pos[0] - 10.0).abs() < 1e-9);
        assert!((a.vel[1] - 5.0).abs() < 1e-5);
        let b = p.at(1.0);
        let d = ((b.pos[0] - a.pos[0]).powi(2) + (b.pos[1] - a.pos[1]).powi(2)).sqrt();
        assert!(d > 4.5 && d < 5.0, "chord of a 5 m arc: {d}");
    }

    #[test]
    fn removed_capabilities_are_unsupported() {
        let mut g = MockGame::new(Path::Stand { at: [0.0; 3] }).without(&[Capability::CreateRemotePlayer]);
        let spec = RemotePlayerSpec { model: 0, transform: TransformState::default(), name: "x".into() };
        assert_eq!(g.create_remote_player(&spec), Err(GameError::Unsupported(Capability::CreateRemotePlayer)));
        assert!(g.local_player().is_ok());
    }
}
