//! The `GameApi`: everything the multiplayer platform asks of a running game, and nothing else.
//!
//! The platform (client session, scripting, networking) talks only to this trait. A game
//! *adapter* implements it: today `vicemp-vodka-adapter` for the Xbox Series build running
//! under Vodka; a native PC adapter could implement the same trait later without touching the
//! server or the protocol.
//!
//! Rules every adapter follows (ARCHITECTURE.md §4, AGENTS.md):
//! - **Every method has a default that returns [`GameError::Unsupported`].** An adapter
//!   overrides a method only when the capability is backed by verified source or a
//!   reproducible in-game test, and lists it in [`GameApi::capabilities`].
//! - Readers return [`GameError::NotReady`] while the value cannot be read (loading, menus),
//!   never a guess.
//! - Methods are called on the game thread (see [`scheduler`]); they must be cheap.

pub mod builds;
pub mod scheduler;

use std::fmt;

pub use builds::{GameBuild, KNOWN_BUILDS, find_build};
pub use vicemp_protocol::{EntityKind, TransformState, Vitals};

/// Version of this trait. Major bumps break adapters; minor bumps add defaulted methods.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ApiVersion {
    pub major: u16,
    pub minor: u16,
}

pub const GAME_API_VERSION: ApiVersion = ApiVersion { major: 0, minor: 3 };

/// One thing a game adapter can do. Adapters report the set they support; the platform asks
/// before relying on one and degrades (or refuses to join) when one is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Capability {
    DetectBuild,
    DetectReadiness,
    ReadLocalPlayer,
    CreateRemotePlayer,
    CreateVehicle,
    CreateObject,
    DestroyEntity,
    ReadTransform,
    WriteTransform,
    ReadVehicleState,
    PlayAnimation,
    SetWorldTime,
    SetWeather,
    GameThreadTick,
    /// Read an entity's health (the local player's comes with [`LocalPlayer`]).
    ReadHealth,
    /// Set a created entity's health (0 kills it).
    WriteHealth,
    /// Apply damage to the local player.
    DamageLocalPlayer,
    /// Move the local player's character (a server teleport).
    TeleportLocalPlayer,
    /// Set the local player's health (a server heal or kill).
    SetLocalHealth,
    /// Give the local player's character a weapon (a server order).
    GiveWeapon,
}

impl Capability {
    pub const ALL: [Capability; 20] = [
        Capability::DetectBuild,
        Capability::DetectReadiness,
        Capability::ReadLocalPlayer,
        Capability::CreateRemotePlayer,
        Capability::CreateVehicle,
        Capability::CreateObject,
        Capability::DestroyEntity,
        Capability::ReadTransform,
        Capability::WriteTransform,
        Capability::ReadVehicleState,
        Capability::PlayAnimation,
        Capability::SetWorldTime,
        Capability::SetWeather,
        Capability::GameThreadTick,
        Capability::ReadHealth,
        Capability::WriteHealth,
        Capability::DamageLocalPlayer,
        Capability::TeleportLocalPlayer,
        Capability::SetLocalHealth,
        Capability::GiveWeapon,
    ];
}

/// A set of [`Capability`] values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct CapabilitySet(u32);

impl CapabilitySet {
    pub const NONE: CapabilitySet = CapabilitySet(0);

    pub fn of(caps: &[Capability]) -> Self {
        Self(caps.iter().fold(0, |m, c| m | (1 << *c as u32)))
    }
    pub fn has(self, c: Capability) -> bool {
        self.0 & (1 << c as u32) != 0
    }
    pub fn iter(self) -> impl Iterator<Item = Capability> {
        Capability::ALL.into_iter().filter(move |c| self.has(*c))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GameError {
    /// The adapter does not implement this operation (not verified for this game build).
    Unsupported(Capability),
    /// The value cannot be read right now (loading, menu, pointer not set up).
    NotReady,
    /// The handle does not name an entity this adapter created or knows.
    InvalidHandle,
    /// The game is not a build this adapter supports.
    UnsupportedBuild,
    /// The operation was attempted and failed.
    Failed(String),
}

impl fmt::Display for GameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GameError::Unsupported(c) => write!(f, "{c:?} is not supported by this game adapter"),
            GameError::NotReady => write!(f, "the game is not ready"),
            GameError::InvalidHandle => write!(f, "invalid entity handle"),
            GameError::UnsupportedBuild => write!(f, "unsupported game build"),
            GameError::Failed(why) => write!(f, "game operation failed: {why}"),
        }
    }
}

impl std::error::Error for GameError {}

pub type GameResult<T> = Result<T, GameError>;

/// What the game is doing, as far as the adapter can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readiness {
    /// The adapter cannot tell (no verified readiness detection).
    Unknown,
    /// The title image is not mapped yet.
    NotLoaded,
    /// Loaded but not in a playable state (boot, title screen, loading).
    Loading,
    /// In the world and playable.
    InWorld,
    /// In the world, on a pause or menu screen.
    Paused,
}

/// An entity the adapter created in the local game, opaque to the platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GameHandle(pub u64);

/// The local player's state as the game reports it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalPlayer {
    pub transform: TransformState,
    /// Model hash of the local character (0 = unknown).
    pub model: u32,
    /// Its health, when the adapter can read it.
    pub vitals: Option<Vitals>,
}

/// What to create for a remote player.
#[derive(Clone, Debug, PartialEq)]
pub struct RemotePlayerSpec {
    pub model: u32,
    pub transform: TransformState,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VehicleSpec {
    pub model: u32,
    pub transform: TransformState,
}

/// The boundary between the platform and a game. See the crate docs for the rules.
pub trait GameApi {
    /// The trait version the adapter was written against.
    fn api_version(&self) -> ApiVersion {
        GAME_API_VERSION
    }

    /// Operations this adapter implements for the running build.
    fn capabilities(&self) -> CapabilitySet;

    /// The running game build.
    fn build(&self) -> GameResult<GameBuild> {
        Err(GameError::Unsupported(Capability::DetectBuild))
    }

    fn readiness(&self) -> Readiness {
        Readiness::Unknown
    }

    fn local_player(&self) -> GameResult<LocalPlayer> {
        Err(GameError::Unsupported(Capability::ReadLocalPlayer))
    }

    fn create_remote_player(&mut self, _spec: &RemotePlayerSpec) -> GameResult<GameHandle> {
        Err(GameError::Unsupported(Capability::CreateRemotePlayer))
    }

    fn create_vehicle(&mut self, _spec: &VehicleSpec) -> GameResult<GameHandle> {
        Err(GameError::Unsupported(Capability::CreateVehicle))
    }

    fn create_object(&mut self, _model: u32, _transform: &TransformState) -> GameResult<GameHandle> {
        Err(GameError::Unsupported(Capability::CreateObject))
    }

    fn destroy_entity(&mut self, _handle: GameHandle) -> GameResult<()> {
        Err(GameError::Unsupported(Capability::DestroyEntity))
    }

    fn read_transform(&self, _handle: GameHandle) -> GameResult<TransformState> {
        Err(GameError::Unsupported(Capability::ReadTransform))
    }

    fn write_transform(&mut self, _handle: GameHandle, _transform: &TransformState) -> GameResult<()> {
        Err(GameError::Unsupported(Capability::WriteTransform))
    }

    fn play_animation(&mut self, _handle: GameHandle, _dictionary: &str, _name: &str) -> GameResult<()> {
        Err(GameError::Unsupported(Capability::PlayAnimation))
    }

    /// Health of an entity this adapter created.
    fn entity_vitals(&mut self, _handle: GameHandle) -> GameResult<Vitals> {
        Err(GameError::Unsupported(Capability::ReadHealth))
    }

    /// Sets the health of an entity this adapter created; 0 kills it. Returns the health the game
    /// then reports (it may clamp).
    fn set_entity_health(&mut self, _handle: GameHandle, _health: u16) -> GameResult<Vitals> {
        Err(GameError::Unsupported(Capability::WriteHealth))
    }

    /// Takes `amount` health from the local player (not below 0).
    fn damage_local_player(&mut self, _amount: u16) -> GameResult<()> {
        Err(GameError::Unsupported(Capability::DamageLocalPlayer))
    }

    /// Puts the local player's character at `pos`, in the frame [`LocalPlayer::transform`] reports.
    fn teleport_local_player(&mut self, _pos: [f64; 3]) -> GameResult<()> {
        Err(GameError::Unsupported(Capability::TeleportLocalPlayer))
    }

    /// Sets the local player's health (0 kills; above its maximum is its maximum).
    fn set_local_player_health(&mut self, _health: u16) -> GameResult<()> {
        Err(GameError::Unsupported(Capability::SetLocalHealth))
    }

    /// Gives the local player's character the weapon `weapon` (the game's item hash). `amount` 0
    /// or 1 is the game's own amount; more is that many times the weapon's standard amount.
    /// Starting the request is enough: whether the game accepted the weapon may only show later.
    fn give_weapon(&mut self, _weapon: u32, _amount: u16) -> GameResult<()> {
        Err(GameError::Unsupported(Capability::GiveWeapon))
    }

    /// Sets the time of day, minutes since midnight.
    fn set_world_time(&mut self, _minutes: u16) -> GameResult<()> {
        Err(GameError::Unsupported(Capability::SetWorldTime))
    }

    /// Sets the weather by the game's weather type hash.
    fn set_weather(&mut self, _kind: u32) -> GameResult<()> {
        Err(GameError::Unsupported(Capability::SetWeather))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Nothing;
    impl GameApi for Nothing {
        fn capabilities(&self) -> CapabilitySet {
            CapabilitySet::NONE
        }
    }

    #[test]
    fn defaults_are_explicitly_unsupported() {
        let mut g = Nothing;
        assert_eq!(g.local_player(), Err(GameError::Unsupported(Capability::ReadLocalPlayer)));
        assert_eq!(g.destroy_entity(GameHandle(1)), Err(GameError::Unsupported(Capability::DestroyEntity)));
        assert_eq!(g.set_weather(1), Err(GameError::Unsupported(Capability::SetWeather)));
        assert_eq!(g.teleport_local_player([0.0; 3]), Err(GameError::Unsupported(Capability::TeleportLocalPlayer)));
        assert_eq!(g.set_local_player_health(1), Err(GameError::Unsupported(Capability::SetLocalHealth)));
        assert_eq!(g.give_weapon(1, 1), Err(GameError::Unsupported(Capability::GiveWeapon)));
        assert_eq!(g.readiness(), Readiness::Unknown);
        assert_eq!(g.api_version(), GAME_API_VERSION);
    }

    #[test]
    fn capability_set() {
        let s = CapabilitySet::of(&[Capability::DetectBuild, Capability::SetWeather]);
        assert!(s.has(Capability::DetectBuild) && s.has(Capability::SetWeather));
        assert!(!s.has(Capability::ReadLocalPlayer));
        assert_eq!(s.iter().count(), 2);
    }
}
