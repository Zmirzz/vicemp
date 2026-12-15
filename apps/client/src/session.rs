//! The session experiment (`VICEMP_EXPERIMENT=session`, `vodka-test.cmd -Server host:port`): ROADMAP
//! Phase 2, the first two-client test.
//!
//! [`ShviGame`] is a [`GameApi`] over ScriptHook VI calls made in a script fiber, so
//! `vicemp_client_core::ClientSession` can run in the game: it sends the local player's position and
//! shows other players as peds. What each call does, and why, from the in-game records
//! (COMPATIBILITY.md §5, RESEARCH.md §10):
//!
//! - **Local player**: `PLAYER_PED_ID` + `GET_ENTITY_COORDS` (seen in game); the heading from
//!   `GET_ENTITY_HEADING` (radians, seen in game by ScriptHook VI's trainer) as the yaw; health from
//!   `GET_ENTITY_HEALTH` / `GET_ENTITY_MAX_HEALTH`. Velocity is zero.
//! - **Create**: `ped_create` with [`crate::spawn::MODEL_NAME`] for every remote player (the protocol's
//!   32-bit model cannot carry a GTA VI 64-bit model key). "Not ready" is retried by the session; any
//!   other failure turns creation off for the rest of the run, because ScriptHook VI leaves a failed
//!   request pinned and a retry loop would pile them up.
//! - **Move**: `SET_ENTITY_COORDS` with the first flag true, at most every [`MOVE_EVERY_US`] per ped:
//!   two a second is the rate ScriptHook VI ran 90 teleports at without a fault (`docs/TRAINER.md`
//!   §3); with the first flag false it faulted within ten.
//! - **Height**: `GET_ENTITY_COORDS` returns a ped's centre, about 1 m above the base that
//!   `ped_create` and `SET_ENTITY_COORDS` place (ScriptHook VI `docs/TRAINER.md`; ViceMP's spawn-ped
//!   run created the ped 1.00 m above the point asked for). Positions are lowered by
//!   [`CENTRE_ABOVE_BASE`] before they are written.
//! - **Delete**: on an owner tick, `SET_ENTITY_AS_MISSION_ENTITY` then `DELETE_PED` (seen in game).
//! - **Facing**: `SET_ENTITY_HEADING` (radians in the code; not confirmed in game by read-back), at
//!   most every [`TURN_EVERY_US`] and only for a turn over [`TURN_MIN`].
//! - **Health and damage**: `SET_ENTITY_HEALTH(entity, health, null, false, false)`, the form
//!   ScriptHook VI's trainer heals and kills with in game; damage to the local player is a read and
//!   a lower write. Each remote ped gets `SET_BLOCKING_OF_NON_TEMPORARY_EVENTS(ped, true)` once, so it
//!   does not run off or fight back on its own when shot (by code position only, not seen in game).
//! - **Clock and weather**: `SET_CLOCK_TIME(h, m, 0, false)` and `SET_WEATHER_TYPE(hash, true, true,
//!   false, 0.0, false, true)`, both as the trainer ran them in game.
//!
//! - **Server teleport and health**: the local player's ped moved with the same `SET_ENTITY_COORDS`
//!   call (first flag true, lowered by [`CENTRE_ABOVE_BASE`]): ScriptHook VI's trainer moves the
//!   player this way in game ("go to X Y Z", direct, and 90 teleports at two a second;
//!   `docs/TRAINER.md`). It does not wait for the area to load: a far teleport can arrive before
//!   the ground has streamed in (the trainer's streamed engine teleport is not bound here). Health
//!   is the same `SET_ENTITY_HEALTH` write as damage, capped at the player's maximum; whether it
//!   brings a dead player back has not been seen.
//! - **Weapons**: a server's weapon order goes to ScriptHook VI's `script_native_task` with
//!   `VI_GIVE_ITEM_TO_PED_ASYNC` and the task type the game's own callers pass, the task pinned for
//!   [`WEAPON_PIN_US`], exactly as ScriptHook VI's trainer gives a weapon in game (`docs/TRAINER.md`
//!   §5, `vicemp_scripthook::Fiber::give_item`). When the pin is released the session reads
//!   `HAS_PED_GOT_WEAPON` back and logs whether the player has the weapon: the engine refuses some
//!   hashes at once without an error. Never run through ViceMP yet.
//! - **Actions**: the local player's shooting, melee, running, sprinting, jumping and reloading from
//!   the getters in `vicemp_scripthook::ACTION_NATIVES` (code position only, never run in game), sent
//!   as the transform's action flags. Each change is counted and the first of each kind is logged, so
//!   a session run shows which getters report anything. Other games do not show them yet: no native
//!   that makes a ped do these has been checked.
//!
//! - **Chat**: incoming lines go to `vicemp.log` and the chat box ([`crate::chat`]), drawn every tick
//!   through ScriptHook VI's `UI_DRAW_RECT` / `UI_DRAW_TEXT` (its own draw list, which its trainer
//!   menu uses). Typing uses its keyboard callback and `input_block` to keep keys from the game
//!   while the box is open. Without the draw names lines go to `notify`; without the keyboard or
//!   the input block the box does not open. None of it has been seen through ViceMP yet.
//! - **Scoreboard**: while Tab is held ([`crate::scoreboard`]), every player with id and ping, drawn
//!   through the same two draw names from the same keyboard callback (key-ups included). Tab is not
//!   kept from the game. Without the draw names it is not shown at all. Never run in game.
//!
//! Every native past create, move and delete is optional: [`PedOps`] answers `None` or `false` when
//! it is not bound in the running build, and the matching capability is then left out.
//!
//! - **Network**: the session runs over the secure channel ([`SecureSession`], `vicemp-secure`):
//!   every datagram is sealed except the handshake. The server's key is checked against a pinned or
//!   remembered one ([`crate::known_servers`]); a new server's key is remembered by the network
//!   thread, never the game thread. The handshake's two X25519 operations run once, on the fiber.
//!   Compile-checked and tested against the real server over loopback only; not yet run in game.

use std::collections::BTreeMap;

use vicemp_game_api::{
    Capability, CapabilitySet, GameApi, GameError, GameHandle, GameResult, LocalPlayer, Readiness, RemotePlayerSpec,
};
use vicemp_protocol::{TransformState, Vitals};

use crate::chat::{ChatUi, Draw, Key};
use crate::scoreboard::ScoreboardUi;
use crate::spawn::Ref;

/// Minimum time between two moves of the same ped.
pub const MOVE_EVERY_US: u64 = 500_000;
/// How far a ped's reported centre is above the base the game places (metres).
pub const CENTRE_ABOVE_BASE: f32 = 1.0;
/// Ticks to wait for an owner tick before a delete gives up.
pub const OWNER_TICK_TRIES: u32 = 600;
/// A move this small is not written (metres): a ped standing still is left alone.
pub const MOVE_MIN: f32 = 0.05;
/// Minimum time between two heading writes for the same ped.
pub const TURN_EVERY_US: u64 = 250_000;
/// A turn this small is not written (radians).
pub const TURN_MIN: f32 = 0.1;

/// Which optional natives are bound (see the module docs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Features {
    pub health: bool,
    pub heading_read: bool,
    pub heading_write: bool,
    pub clock: bool,
    pub weather: bool,
    pub block_events: bool,
    /// Action flag bits whose getter is bound.
    pub actions: u16,
    /// `VI_GIVE_ITEM_TO_PED_ASYNC` and `HAS_PED_GOT_WEAPON` are bound and the host has native
    /// tasks and pins.
    pub weapons: bool,
}

/// How long a weapon request's task stays pinned before it is released and the weapon is looked
/// for: ScriptHook VI's trainer keeps it 5 s (`GivePin`, `samples/trainer/trainer.hpp`).
pub const WEAPON_PIN_US: u64 = 5_000_000;

/// Weapon requests in flight at once; more wait in the session (pins are a small fixed pool,
/// `shvi.h` `script_object_pin`).
pub const MAX_WEAPON_PINS: usize = 8;

/// What the host offers for chat (see the module docs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ui {
    /// `UI_DRAW_RECT` and `UI_DRAW_TEXT` are bound.
    pub draw: bool,
    /// Key events arrive (`keyboard_register`).
    pub keyboard: bool,
    /// Keys can be kept from the game (`input_block`).
    pub block: bool,
    /// `notify` exists.
    pub notify: bool,
}

/// The ScriptHook VI calls the adapter makes, all in the session's script fiber.
pub trait PedOps {
    fn wait(&mut self, ms: u32);
    fn blocked(&mut self) -> bool;
    fn owner_tick(&mut self) -> bool;
    fn player_pos(&mut self) -> Option<[f32; 3]>;
    /// `Err` holds a ScriptHook VI status code.
    fn ped_create(&mut self, base: [f32; 3], heading: f32) -> Result<Ref, i32>;
    /// `SET_ENTITY_COORDS(ped, base, true, false, false, false, -1.0)`.
    fn set_coords(&mut self, e: Ref, base: [f32; 3]);
    fn coords(&mut self, e: Ref) -> [f32; 3];
    fn exists(&mut self, e: Ref) -> bool;
    fn set_mission_entity(&mut self, e: Ref);
    fn delete_ped(&mut self, e: Ref) -> Ref;
    fn features(&self) -> Features;
    /// The local player's heading, radians.
    fn player_heading(&mut self) -> Option<f32>;
    /// The local player's `(health, max)`.
    fn player_health(&mut self) -> Option<(i32, i32)>;
    fn set_player_health(&mut self, health: i32);
    /// `SET_ENTITY_COORDS` on the local player's ped, as [`PedOps::set_coords`]; `false` when there
    /// is no player ped.
    fn set_player_coords(&mut self, base: [f32; 3]) -> bool;
    /// A ped's `(health, max)`.
    fn health(&mut self, e: Ref) -> (i32, i32);
    fn set_health(&mut self, e: Ref, health: i32);
    fn set_heading(&mut self, e: Ref, radians: f32);
    fn block_events(&mut self, e: Ref);
    fn set_clock(&mut self, hours: i32, minutes: i32);
    fn set_weather(&mut self, hash: u32);
    /// The local player's action flags, for the bound getters only.
    fn player_actions(&mut self) -> u16;

    /// Starts giving the local player item `hash` ([`vicemp_scripthook::Fiber::give_item`]);
    /// returns the task's pin, or a ScriptHook VI status.
    fn give_item(&mut self, _hash: u32, _count: u32) -> Result<u64, i32> {
        Err(vicemp_scripthook::SHVI_E_UNSUPPORTED)
    }
    /// Releases a pin from [`PedOps::give_item`].
    fn unpin(&mut self, _pin: u64) {}
    /// `HAS_PED_GOT_WEAPON` on the local player; `None` without a player ped.
    fn has_weapon(&mut self, _hash: u32) -> Option<bool> {
        None
    }

    /// What the host offers for chat. None by default.
    fn ui(&self) -> Ui {
        Ui::default()
    }
    /// Key events since the last call, in order.
    fn take_keys(&mut self) -> Vec<Key> {
        Vec::new()
    }
    /// Draws one item for this tick.
    fn draw(&mut self, _item: &Draw) {}
    /// Keeps keys from the game for this tick; `false` when it cannot.
    fn block_keyboard(&mut self) -> bool {
        false
    }
    /// A short message in a corner of the screen.
    fn notify(&mut self, _text: &str) {}
}

struct Ped {
    r: Ref,
    last_move_us: Option<u64>,
    last_base: [f32; 3],
    last_turn_us: Option<u64>,
    last_heading: f32,
}

/// Counters for the log.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub created: u32,
    pub create_failed: u32,
    pub moves: u32,
    pub turns: u32,
    /// How often each action flag went on (bit order of `vicemp_scripthook::ACTION_NATIVES`).
    pub actions: [u32; 6],
    pub deleted: u32,
    pub delete_failed: u32,
    /// Weapon requests the game took a task for.
    pub weapons_started: u32,
    /// Weapon requests the host refused (a status other than "not ready").
    pub weapons_failed: u32,
    /// Weapons the player had when their request's pin was released, and did not.
    pub weapons_seen: u32,
    pub weapons_missing: u32,
}

struct WeaponPin {
    pin: u64,
    hash: u32,
    release_us: u64,
}

/// [`GameApi`] over [`PedOps`].
pub struct ShviGame<P: PedOps> {
    pub ops: P,
    now_us: u64,
    next: u64,
    peds: BTreeMap<u64, Ped>,
    creation_off: bool,
    last_actions: u16,
    weapon_pins: Vec<WeaponPin>,
    pub counts: Counts,
    log: Vec<String>,
}

const NOT_READY: i32 = -2;

impl<P: PedOps> ShviGame<P> {
    pub fn new(ops: P) -> Self {
        Self {
            ops,
            now_us: 0,
            next: 1,
            peds: BTreeMap::new(),
            creation_off: false,
            last_actions: 0,
            weapon_pins: Vec::new(),
            counts: Counts::default(),
            log: Vec::new(),
        }
    }

    /// The session's clock for this poll (moves are rate-limited against it). Releases weapon
    /// requests whose pin time is over and logs whether the player has the weapon.
    pub fn set_now(&mut self, now_us: u64) {
        self.now_us = now_us;
        self.release_weapon_pins(false);
    }

    fn release_weapon_pins(&mut self, all: bool) {
        let now = self.now_us;
        let (due, keep): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.weapon_pins).into_iter().partition(|p| all || p.release_us <= now);
        self.weapon_pins = keep;
        for p in due {
            match self.ops.has_weapon(p.hash) {
                Some(true) => {
                    self.counts.weapons_seen += 1;
                    self.log.push(format!("weapon 0x{:08X}: the player has it", p.hash));
                }
                Some(false) => {
                    self.counts.weapons_missing += 1;
                    self.log.push(format!("weapon 0x{:08X}: the player does not have it (the game refused it?)", p.hash));
                }
                None => {}
            }
            self.ops.unpin(p.pin);
        }
    }

    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    pub fn peds(&self) -> usize {
        self.peds.len()
    }

    /// Deletes every ped this adapter made and releases weapon requests (end of the session).
    pub fn delete_all(&mut self) {
        self.release_weapon_pins(true);
        let handles: Vec<u64> = self.peds.keys().copied().collect();
        for h in handles {
            let _ = self.destroy_entity(GameHandle(h));
        }
    }
}

fn base_of(t: &TransformState) -> [f32; 3] {
    [t.pos[0] as f32, t.pos[1] as f32, t.pos[2] as f32 - CENTRE_ABOVE_BASE]
}

fn finite(p: [f32; 3]) -> bool {
    p.iter().all(|v| v.is_finite() && v.abs() < 100_000.0)
}

/// The game's `(health, max)` as protocol vitals; `None` for values the protocol cannot carry.
fn vitals((health, max): (i32, i32)) -> Option<Vitals> {
    let max = u16::try_from(max).ok().filter(|m| *m > 0 && *m <= vicemp_protocol::MAX_HEALTH)?;
    Some(Vitals { health: health.clamp(0, max as i32) as u16, max })
}

/// The smallest angle between two headings, radians.
fn turn(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(std::f32::consts::TAU);
    d.min(std::f32::consts::TAU - d)
}

impl<P: PedOps> GameApi for ShviGame<P> {
    fn capabilities(&self) -> CapabilitySet {
        let f = self.ops.features();
        let mut caps = vec![
            Capability::ReadLocalPlayer,
            Capability::CreateRemotePlayer,
            Capability::WriteTransform,
            Capability::DestroyEntity,
            Capability::TeleportLocalPlayer,
        ];
        if f.health {
            caps.extend([
                Capability::ReadHealth,
                Capability::WriteHealth,
                Capability::DamageLocalPlayer,
                Capability::SetLocalHealth,
            ]);
        }
        if f.clock {
            caps.push(Capability::SetWorldTime);
        }
        if f.weather {
            caps.push(Capability::SetWeather);
        }
        if f.weapons {
            caps.push(Capability::GiveWeapon);
        }
        CapabilitySet::of(&caps)
    }

    fn readiness(&self) -> Readiness {
        Readiness::Unknown
    }

    /// Needs the fiber mutably: the session loop calls [`ShviGame::read_local`] and passes the
    /// result in through [`WithLocal`].
    fn local_player(&self) -> GameResult<LocalPlayer> {
        Err(GameError::NotReady)
    }

    fn create_remote_player(&mut self, spec: &RemotePlayerSpec) -> GameResult<GameHandle> {
        if self.creation_off {
            return Err(GameError::Unsupported(Capability::CreateRemotePlayer));
        }
        if self.ops.blocked() {
            return Err(GameError::NotReady);
        }
        let base = base_of(&spec.transform);
        if !finite(base) {
            return Err(GameError::Failed("position is not finite".into()));
        }
        let heading = spec.transform.yaw();
        match self.ops.ped_create(base, heading) {
            Ok(r) if r != (0, 0) => {
                let h = self.next;
                self.next += 1;
                self.peds.insert(
                    h,
                    Ped {
                        r,
                        last_move_us: Some(self.now_us),
                        last_base: base,
                        last_turn_us: Some(self.now_us),
                        last_heading: heading,
                    },
                );
                if self.ops.features().block_events {
                    self.ops.block_events(r);
                }
                self.counts.created += 1;
                self.log.push(format!(
                    "remote player ped created at ({:.1}, {:.1}, {:.1}), reference {:016X}:{:016X}",
                    base[0], base[1], base[2], r.0, r.1
                ));
                Ok(GameHandle(h))
            }
            Err(NOT_READY) => Err(GameError::NotReady),
            other => {
                self.counts.create_failed += 1;
                self.creation_off = true;
                let why = match other {
                    Ok(_) => "a null reference".to_string(),
                    Err(rc) => format!("status {rc} ({})", vicemp_scripthook::status_text(rc)),
                };
                self.log.push(format!("ped_create failed ({why}); creating remote players is off for this run"));
                Err(GameError::Unsupported(Capability::CreateRemotePlayer))
            }
        }
    }

    fn destroy_entity(&mut self, handle: GameHandle) -> GameResult<()> {
        let Some(p) = self.peds.remove(&handle.0) else { return Err(GameError::InvalidHandle) };
        if !self.ops.exists(p.r) {
            self.log.push("remote player ped was already gone".into());
            return Ok(());
        }
        let mut waited = 0;
        while !self.ops.owner_tick() {
            waited += 1;
            if waited >= OWNER_TICK_TRIES {
                self.counts.delete_failed += 1;
                self.log.push(format!("no owner tick in {OWNER_TICK_TRIES} ticks; a remote player ped was left"));
                return Err(GameError::Failed("no owner tick".into()));
            }
            self.ops.wait(0);
        }
        self.ops.set_mission_entity(p.r);
        self.ops.delete_ped(p.r);
        if self.ops.exists(p.r) {
            self.counts.delete_failed += 1;
            self.log.push("DELETE_PED left a remote player ped".into());
            return Err(GameError::Failed("still exists".into()));
        }
        self.counts.deleted += 1;
        self.log.push("remote player ped deleted".into());
        Ok(())
    }

    fn read_transform(&self, handle: GameHandle) -> GameResult<TransformState> {
        if self.peds.contains_key(&handle.0) { Err(GameError::NotReady) } else { Err(GameError::InvalidHandle) }
    }

    fn write_transform(&mut self, handle: GameHandle, t: &TransformState) -> GameResult<()> {
        let now = self.now_us;
        let turns = self.ops.features().heading_write;
        let Some(p) = self.peds.get_mut(&handle.0) else { return Err(GameError::InvalidHandle) };
        let base = base_of(t);
        if !finite(base) {
            return Err(GameError::Failed("position is not finite".into()));
        }
        let move_due = p.last_move_us.is_none_or(|at| now.saturating_sub(at) >= MOVE_EVERY_US);
        let d =
            ((base[0] - p.last_base[0]).powi(2) + (base[1] - p.last_base[1]).powi(2) + (base[2] - p.last_base[2]).powi(2)).sqrt();
        let heading = t.yaw();
        let turn_due = turns
            && heading.is_finite()
            && p.last_turn_us.is_none_or(|at| now.saturating_sub(at) >= TURN_EVERY_US)
            && turn(heading, p.last_heading) >= TURN_MIN;
        let moving = move_due && d >= MOVE_MIN;
        if !moving && !turn_due {
            return Ok(());
        }
        let r = p.r;
        if !self.ops.exists(r) {
            // Gone from the game (cleaned up after death, or deleted by something else).
            self.peds.remove(&handle.0);
            self.log.push("a remote player ped was gone; it will be made again".into());
            return Err(GameError::InvalidHandle);
        }
        let p = self.peds.get_mut(&handle.0).expect("present");
        if moving {
            p.last_move_us = Some(now);
            p.last_base = base;
            self.ops.set_coords(r, base);
            self.counts.moves += 1;
        }
        if turn_due {
            let p = self.peds.get_mut(&handle.0).expect("present");
            p.last_turn_us = Some(now);
            p.last_heading = heading;
            self.ops.set_heading(r, heading);
            self.counts.turns += 1;
        }
        Ok(())
    }

    fn entity_vitals(&mut self, handle: GameHandle) -> GameResult<Vitals> {
        if !self.ops.features().health {
            return Err(GameError::Unsupported(Capability::ReadHealth));
        }
        let r = self.peds.get(&handle.0).ok_or(GameError::InvalidHandle)?.r;
        vitals(self.ops.health(r)).ok_or(GameError::NotReady)
    }

    fn set_entity_health(&mut self, handle: GameHandle, health: u16) -> GameResult<Vitals> {
        if !self.ops.features().health {
            return Err(GameError::Unsupported(Capability::WriteHealth));
        }
        let r = self.peds.get(&handle.0).ok_or(GameError::InvalidHandle)?.r;
        self.ops.set_health(r, health as i32);
        vitals(self.ops.health(r)).ok_or(GameError::NotReady)
    }

    fn damage_local_player(&mut self, amount: u16) -> GameResult<()> {
        if !self.ops.features().health {
            return Err(GameError::Unsupported(Capability::DamageLocalPlayer));
        }
        if self.ops.blocked() {
            return Err(GameError::NotReady);
        }
        let (health, _) = self.ops.player_health().ok_or(GameError::NotReady)?;
        if health <= 0 {
            return Ok(()); // already dead
        }
        self.ops.set_player_health((health - amount as i32).max(0));
        Ok(())
    }

    fn teleport_local_player(&mut self, pos: [f64; 3]) -> GameResult<()> {
        let base = [pos[0] as f32, pos[1] as f32, pos[2] as f32 - CENTRE_ABOVE_BASE];
        if !finite(base) {
            return Err(GameError::Failed("position is not finite or too far".into()));
        }
        if self.ops.blocked() || !self.ops.set_player_coords(base) {
            return Err(GameError::NotReady);
        }
        Ok(())
    }

    fn set_local_player_health(&mut self, health: u16) -> GameResult<()> {
        if !self.ops.features().health {
            return Err(GameError::Unsupported(Capability::SetLocalHealth));
        }
        if self.ops.blocked() {
            return Err(GameError::NotReady);
        }
        let (_, max) = self.ops.player_health().ok_or(GameError::NotReady)?;
        if max <= 0 {
            return Err(GameError::NotReady);
        }
        self.ops.set_player_health((health as i32).min(max));
        Ok(())
    }

    fn give_weapon(&mut self, weapon: u32, amount: u16) -> GameResult<()> {
        if !self.ops.features().weapons {
            return Err(GameError::Unsupported(Capability::GiveWeapon));
        }
        if self.ops.blocked() || self.weapon_pins.len() >= MAX_WEAPON_PINS {
            return Err(GameError::NotReady);
        }
        match self.ops.give_item(weapon, amount as u32) {
            Ok(pin) => {
                self.counts.weapons_started += 1;
                self.weapon_pins.push(WeaponPin { pin, hash: weapon, release_us: self.now_us.saturating_add(WEAPON_PIN_US) });
                Ok(())
            }
            Err(NOT_READY) => Err(GameError::NotReady),
            Err(rc) => {
                self.counts.weapons_failed += 1;
                Err(GameError::Failed(format!("ScriptHook VI refused the request: {}", vicemp_scripthook::status_text(rc))))
            }
        }
    }

    fn set_world_time(&mut self, minutes: u16) -> GameResult<()> {
        if !self.ops.features().clock {
            return Err(GameError::Unsupported(Capability::SetWorldTime));
        }
        let m = minutes % (24 * 60);
        self.ops.set_clock((m / 60) as i32, (m % 60) as i32);
        Ok(())
    }

    fn set_weather(&mut self, kind: u32) -> GameResult<()> {
        if !self.ops.features().weather {
            return Err(GameError::Unsupported(Capability::SetWeather));
        }
        self.ops.set_weather(kind);
        Ok(())
    }
}

impl<P: PedOps> ShviGame<P> {
    /// The local player, read through the fiber. `GameApi::local_player` takes `&self`, but a native
    /// call needs the fiber mutably, so the session loop reads it here and hands it in through
    /// [`WithLocal`].
    pub fn read_local(&mut self) -> GameResult<LocalPlayer> {
        if self.ops.blocked() {
            return Err(GameError::NotReady);
        }
        let f = self.ops.features();
        match self.ops.player_pos() {
            Some(p) if finite(p) => {
                let pos = [p[0] as f64, p[1] as f64, p[2] as f64];
                let heading = if f.heading_read { self.ops.player_heading().filter(|h| h.is_finite()) } else { None };
                let transform = match heading {
                    Some(h) => TransformState::with_yaw(pos, h, [0.0; 3]),
                    None => TransformState { pos, ..TransformState::default() },
                };
                let vitals = if f.health { self.ops.player_health().and_then(vitals) } else { None };
                let mut transform = transform;
                if f.actions != 0 {
                    let now = self.ops.player_actions() & f.actions;
                    self.count_actions(now);
                    transform.flags |= now;
                }
                Ok(LocalPlayer { transform, model: 0, vitals })
            }
            _ => Err(GameError::NotReady),
        }
    }
}

impl<P: PedOps> ShviGame<P> {
    fn count_actions(&mut self, now: u16) {
        let rose = now & !self.last_actions;
        self.last_actions = now;
        for (i, (name, bit)) in vicemp_scripthook::ACTION_NATIVES.iter().enumerate() {
            if rose & bit != 0 {
                if self.counts.actions[i] == 0 {
                    self.log.push(format!("{name} reported true for the first time"));
                }
                self.counts.actions[i] += 1;
            }
        }
    }
}

/// The adapter plus the local player read at the start of this poll.
pub struct WithLocal<'a, P: PedOps> {
    pub game: &'a mut ShviGame<P>,
    pub local: GameResult<LocalPlayer>,
}

impl<P: PedOps> GameApi for WithLocal<'_, P> {
    fn capabilities(&self) -> CapabilitySet {
        self.game.capabilities()
    }
    fn local_player(&self) -> GameResult<LocalPlayer> {
        self.local.clone()
    }
    fn create_remote_player(&mut self, spec: &RemotePlayerSpec) -> GameResult<GameHandle> {
        self.game.create_remote_player(spec)
    }
    fn destroy_entity(&mut self, handle: GameHandle) -> GameResult<()> {
        self.game.destroy_entity(handle)
    }
    fn read_transform(&self, handle: GameHandle) -> GameResult<TransformState> {
        self.game.read_transform(handle)
    }
    fn write_transform(&mut self, handle: GameHandle, t: &TransformState) -> GameResult<()> {
        self.game.write_transform(handle, t)
    }
    fn entity_vitals(&mut self, handle: GameHandle) -> GameResult<Vitals> {
        self.game.entity_vitals(handle)
    }
    fn set_entity_health(&mut self, handle: GameHandle, health: u16) -> GameResult<Vitals> {
        self.game.set_entity_health(handle, health)
    }
    fn damage_local_player(&mut self, amount: u16) -> GameResult<()> {
        self.game.damage_local_player(amount)
    }
    fn teleport_local_player(&mut self, pos: [f64; 3]) -> GameResult<()> {
        self.game.teleport_local_player(pos)
    }
    fn set_local_player_health(&mut self, health: u16) -> GameResult<()> {
        self.game.set_local_player_health(health)
    }
    fn give_weapon(&mut self, weapon: u32, amount: u16) -> GameResult<()> {
        self.game.give_weapon(weapon, amount)
    }
    fn set_world_time(&mut self, minutes: u16) -> GameResult<()> {
        self.game.set_world_time(minutes)
    }
    fn set_weather(&mut self, kind: u32) -> GameResult<()> {
        self.game.set_weather(kind)
    }
}

// ---- the link between the session fiber and the network thread ------------------------------

use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::mpsc::{Receiver, Sender, SyncSender, TryRecvError, TrySendError};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use vicemp_client_core::{ClientConfig, Phase, SecureSession};
use vicemp_scripting::client::Snapshot;

/// What the fiber hands the network thread: never I/O on the game thread (AGENTS.md rule 9).
pub enum ToNet {
    Send(Vec<u8>),
    Log(String),
    /// The secure channel is up and the server proved it holds this key; the network thread
    /// remembers it ([`crate::known_servers`]) when it was not pinned or known already.
    ServerKey([u8; 32]),
}

/// Set by the plugin thread once the socket is open; the fiber starts when it is.
pub struct Link {
    pub to_net: Sender<ToNet>,
    pub from_net: Mutex<Receiver<Vec<u8>>>,
    /// Taken once by the session fiber when local scripting is enabled.
    #[cfg(windows)]
    pub(crate) script_samples: Mutex<Option<SyncSender<Snapshot>>>,
    pub cfg: ClientConfig,
    pub server: SocketAddr,
    /// The key the server must prove it holds: pinned, or remembered from an earlier join.
    pub server_key: Option<[u8; 32]>,
}

pub static LINK: OnceLock<Link> = OnceLock::new();

/// How often the fiber logs the session's state.
pub const STATUS_EVERY: Duration = Duration::from_secs(10);

/// Resolves `server` and opens a socket for it.
pub fn open(server: &str) -> Result<(SocketAddr, UdpSocket), String> {
    let addr = server
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve {server}: {e}"))?
        .next()
        .ok_or_else(|| format!("{server} resolves to no address"))?;
    let bind: SocketAddr =
        if addr.is_ipv4() { "0.0.0.0:0".parse().expect("literal") } else { "[::]:0".parse().expect("literal") };
    let sock = UdpSocket::bind(bind).map_err(|e| format!("cannot open a UDP socket: {e}"))?;
    sock.set_read_timeout(Some(Duration::from_millis(5))).map_err(|e| e.to_string())?;
    Ok((addr, sock))
}

/// The network thread: datagrams from `server` go to `inbound`; what the fiber sends goes out, its
/// log lines go to `log`, and the server key it reports goes to `on_key`. Returns when the fiber's
/// side is gone.
pub fn run_network(
    sock: &UdpSocket,
    server: SocketAddr,
    outbound: &Receiver<ToNet>,
    inbound: &Sender<Vec<u8>>,
    log: &dyn Fn(&str),
    on_key: &dyn Fn(&[u8; 32]),
) {
    let mut buf = [0u8; 2048];
    loop {
        match sock.recv_from(&mut buf) {
            Ok((n, from)) if from == server => {
                if inbound.send(buf[..n].to_vec()).is_err() {
                    return;
                }
            }
            Ok(_) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            // Windows reports an ICMP "port unreachable" from an earlier send this way.
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
            Err(e) => log(&format!("session: receive failed: {e}")),
        }
        loop {
            match outbound.try_recv() {
                Ok(ToNet::Send(b)) => {
                    let _ = sock.send_to(&b, server);
                }
                Ok(ToNet::Log(l)) => log(&l),
                Ok(ToNet::ServerKey(k)) => on_key(&k),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
    }
}

/// One poll of the session, as the fiber runs it every tick.
pub struct Runner<P: PedOps> {
    pub session: SecureSession,
    pub game: ShviGame<P>,
    pub chat: ChatUi,
    pub scoreboard: ScoreboardUi,
    start: Instant,
    last_status: Instant,
    /// The chat mode was logged.
    chat_mode_logged: bool,
    /// The server's key was handed to the network thread.
    key_reported: bool,
    script_samples: Option<SyncSender<Snapshot>>,
    next_script_sample_us: u64,
}

impl<P: PedOps> Runner<P> {
    /// `server_key`: the key the server must prove it holds (`None`: any, reported for the
    /// network thread to remember).
    pub fn new(cfg: ClientConfig, server_key: Option<[u8; 32]>, ops: P) -> Self {
        let now = Instant::now();
        Self {
            session: SecureSession::new(cfg, server_key),
            game: ShviGame::new(ops),
            chat: ChatUi::default(),
            scoreboard: ScoreboardUi::default(),
            start: now,
            last_status: now,
            chat_mode_logged: false,
            key_reported: false,
            script_samples: None,
            next_script_sample_us: 0,
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn set_script_samples(&mut self, samples: SyncSender<Snapshot>) {
        self.script_samples = Some(samples);
    }

    fn now_us(&self) -> u64 {
        self.start.elapsed().as_micros() as u64
    }

    /// Feeds what arrived, polls the session against the game, and queues what to send and log.
    pub fn step(&mut self, inbound: &mut dyn FnMut() -> Option<Vec<u8>>, out: &Sender<ToNet>) {
        let now = self.now_us();
        while let Some(b) = inbound() {
            self.session.handle(&b, now);
        }
        self.game.set_now(now);
        let local = self.game.read_local();
        let in_world = local.is_ok();
        for b in self.session.poll(now, &mut WithLocal { game: &mut self.game, local }) {
            let _ = out.send(ToNet::Send(b));
        }
        self.sample_client_script(now, in_world);
        // Only a key the channel accepted: a refused impostor's key is never remembered.
        if !self.key_reported && self.session.channel().is_established() {
            if let Some(k) = self.session.server_key() {
                self.key_reported = true;
                let _ = out.send(ToNet::ServerKey(k));
            }
        }
        self.step_chat(now, in_world, out);
        for l in self.session.take_log().into_iter().chain(self.game.take_log()) {
            let _ = out.send(ToNet::Log(format!("session: {l}")));
        }
        if self.last_status.elapsed() >= STATUS_EVERY {
            self.last_status = Instant::now();
            let c = self.game.counts;
            let k = self.session.combat;
            let _ = out.send(ToNet::Log(format!(
                "session: {:?}; rtt {} ms; remote peds {} (created {}, create failed {}, moves {}, turns {}, deleted {}, \
                 delete failed {}); hits sent {}, damage taken {}, health reports {}, peds remade {}; server teleports {}, \
                 server health sets {}; actions \
                 (shooting, melee, running, sprinting, jumping, reloading) went on {:?} times",
                self.session.phase(),
                self.session.rtt_us().map_or("-".to_string(), |r| format!("{:.0}", r as f64 / 1000.0)),
                self.game.peds(),
                c.created,
                c.create_failed,
                c.moves,
                c.turns,
                c.deleted,
                c.delete_failed,
                k.hits_sent,
                k.damage_taken,
                k.vitals_sent,
                k.recreated,
                k.teleports,
                k.health_set,
                c.actions
            )));
        }
    }

    fn sample_client_script(&mut self, now_us: u64, in_world: bool) {
        let Some(samples) = &self.script_samples else { return };
        let player_id = match self.session.phase() {
            Phase::Joined { player } => player.0,
            Phase::Connecting => return,
            Phase::Refused { .. } | Phase::Disconnected { .. } => {
                self.script_samples = None;
                return;
            }
        };
        if !in_world || now_us < self.next_script_sample_us {
            return;
        }
        self.next_script_sample_us = now_us.saturating_add(1_000_000);
        let sample = Snapshot {
            player_id,
            player_count: self.session.players.len(),
            rtt_ms: self.session.rtt_us().map(|us| us / 1000),
            world_minutes: self.session.world_time().map(|(minutes, _)| minutes),
        };
        if matches!(samples.try_send(sample), Err(TrySendError::Disconnected(_))) {
            self.script_samples = None;
        }
    }

    /// Chat and scoreboard: keys, incoming lines, and drawing.
    fn step_chat(&mut self, now: u64, in_world: bool, out: &Sender<ToNet>) {
        let ui = self.game.ops.ui();
        let joined = matches!(self.session.phase(), vicemp_client_core::Phase::Joined { .. });
        let can_type = ui.draw && ui.keyboard && ui.block && joined && in_world;
        if !self.chat_mode_logged {
            self.chat_mode_logged = true;
            let shown = if ui.draw {
                "chat box"
            } else if ui.notify {
                "notifications"
            } else {
                "the log only"
            };
            let typing = if ui.draw && ui.keyboard && ui.block { "T to type" } else { "no typing" };
            let _ = out.send(ToNet::Log(format!("session: chat shown in {shown}, {typing} ({ui:?})")));
        }
        for key in self.game.ops.take_keys() {
            self.scoreboard.key(key);
            if let Some(line) = self.chat.key(key, can_type) {
                self.session.say(&line);
            }
        }
        if !can_type {
            self.chat.close();
        }
        for line in self.session.take_chat() {
            let shown = match &line.from {
                Some(name) => format!("{name}: {}", line.text),
                None => line.text.clone(),
            };
            let _ = out.send(ToNet::Log(format!("chat: {shown}")));
            if !ui.draw && ui.notify {
                self.game.ops.notify(&shown);
            }
            self.chat.push(line.from, &line.text, now);
        }
        if self.chat.is_open() {
            self.game.ops.block_keyboard();
        }
        if ui.draw && in_world {
            for item in self.chat.draw(now) {
                self.game.ops.draw(&item);
            }
        }
        if !in_world {
            self.scoreboard.release();
        }
        // The scoreboard only reads Tab; it never blocks it. Without the draw names it is not shown.
        if ui.draw && in_world && joined && !self.chat.is_open() {
            for item in self.scoreboard.draw(&self.session.scoreboard()) {
                self.game.ops.draw(&item);
            }
        }
    }

    /// Leaves the server and deletes every remote ped.
    pub fn stop(&mut self, out: &Sender<ToNet>) {
        self.script_samples = None;
        if let Some(b) = self.session.bye() {
            let _ = out.send(ToNet::Send(b));
        }
        self.game.delete_all();
        for l in self.game.take_log() {
            let _ = out.send(ToNet::Log(format!("session: {l}")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        calls: Vec<String>,
        create: Vec<Result<Ref, i32>>,
        alive: Vec<Ref>,
        owner_every: u32,
        ticks: u32,
        pos: Option<[f32; 3]>,
        features: Features,
        heading: Option<f32>,
        me: (i32, i32),
        peds_health: std::collections::HashMap<Ref, (i32, i32)>,
        clock: Option<(i32, i32)>,
        weather: Option<u32>,
        actions: u16,
        ui: Ui,
        keys: Vec<Key>,
        drawn: Vec<Draw>,
        blocked_ticks: u32,
        notes: Vec<String>,
        /// What `give_item` answers next (default: a new pin); weapons the player has.
        give: Vec<Result<u64, i32>>,
        has: Vec<u32>,
        unpinned: Vec<u64>,
        next_pin: u64,
    }

    impl PedOps for Fake {
        fn wait(&mut self, _: u32) {
            self.ticks += 1;
        }
        fn blocked(&mut self) -> bool {
            false
        }
        fn owner_tick(&mut self) -> bool {
            self.owner_every != 0 && self.ticks % self.owner_every == 0
        }
        fn player_pos(&mut self) -> Option<[f32; 3]> {
            self.pos
        }
        fn ped_create(&mut self, base: [f32; 3], _: f32) -> Result<Ref, i32> {
            self.calls.push(format!("create {base:?}"));
            let r = if self.create.is_empty() { Ok((7, 8)) } else { self.create.remove(0) };
            if let Ok(x) = r {
                self.alive.push(x);
            }
            r
        }
        fn set_coords(&mut self, _: Ref, base: [f32; 3]) {
            self.calls.push(format!("move {base:?}"));
        }
        fn coords(&mut self, _: Ref) -> [f32; 3] {
            [0.0; 3]
        }
        fn exists(&mut self, e: Ref) -> bool {
            self.alive.contains(&e)
        }
        fn set_mission_entity(&mut self, _: Ref) {
            let owner = self.owner_tick();
            self.calls.push(format!("mission (owner {owner})"));
        }
        fn delete_ped(&mut self, e: Ref) -> Ref {
            self.calls.push("delete".into());
            self.alive.retain(|x| *x != e);
            (0, 0)
        }
        fn features(&self) -> Features {
            self.features
        }
        fn player_heading(&mut self) -> Option<f32> {
            self.heading
        }
        fn player_health(&mut self) -> Option<(i32, i32)> {
            Some(self.me)
        }
        fn set_player_health(&mut self, health: i32) {
            self.me.0 = health;
        }
        fn set_player_coords(&mut self, base: [f32; 3]) -> bool {
            self.calls.push(format!("move me {base:?}"));
            self.pos.is_some()
        }
        fn health(&mut self, e: Ref) -> (i32, i32) {
            *self.peds_health.entry(e).or_insert((150, 150))
        }
        fn set_health(&mut self, e: Ref, health: i32) {
            let h = self.peds_health.entry(e).or_insert((150, 150));
            h.0 = health.min(h.1);
        }
        fn set_heading(&mut self, _: Ref, radians: f32) {
            self.calls.push(format!("turn {radians:.2}"));
        }
        fn block_events(&mut self, _: Ref) {
            self.calls.push("block events".into());
        }
        fn set_clock(&mut self, hours: i32, minutes: i32) {
            self.clock = Some((hours, minutes));
        }
        fn set_weather(&mut self, hash: u32) {
            self.weather = Some(hash);
        }
        fn player_actions(&mut self) -> u16 {
            self.actions
        }
        fn ui(&self) -> Ui {
            self.ui
        }
        fn take_keys(&mut self) -> Vec<Key> {
            std::mem::take(&mut self.keys)
        }
        fn draw(&mut self, item: &Draw) {
            self.drawn.push(item.clone());
        }
        fn block_keyboard(&mut self) -> bool {
            self.blocked_ticks += 1;
            true
        }
        fn notify(&mut self, text: &str) {
            self.notes.push(text.to_string());
        }
        fn give_item(&mut self, hash: u32, count: u32) -> Result<u64, i32> {
            self.calls.push(format!("give 0x{hash:08X} x{count}"));
            if !self.give.is_empty() {
                return self.give.remove(0);
            }
            self.next_pin += 1;
            Ok(self.next_pin)
        }
        fn unpin(&mut self, pin: u64) {
            self.unpinned.push(pin);
        }
        fn has_weapon(&mut self, hash: u32) -> Option<bool> {
            Some(self.has.contains(&hash))
        }
    }

    const ALL: Features = Features {
        health: true,
        heading_read: true,
        heading_write: true,
        clock: true,
        weather: true,
        block_events: true,
        actions: vicemp_protocol::state_flags::ACTIONS,
        weapons: true,
    };

    #[test]
    fn weapons_are_requested_pinned_then_looked_for() {
        let mut g = ShviGame::new(Fake { features: ALL, has: vec![0x9B87_7501], ..Fake::default() });
        assert!(g.capabilities().has(Capability::GiveWeapon));
        g.set_now(1_000_000);
        g.give_weapon(0x9B87_7501, 1).unwrap();
        g.give_weapon(0x5595_784F, 3).unwrap();
        assert_eq!(g.ops.calls, ["give 0x9B877501 x1", "give 0x5595784F x3"]);
        assert_eq!(g.counts.weapons_started, 2);

        g.set_now(1_000_000 + WEAPON_PIN_US - 1);
        assert!(g.ops.unpinned.is_empty(), "pinned for the whole pin time");
        g.set_now(1_000_000 + WEAPON_PIN_US);
        assert_eq!(g.ops.unpinned, [1, 2]);
        assert_eq!((g.counts.weapons_seen, g.counts.weapons_missing), (1, 1));
        let log = g.take_log();
        assert!(log.contains(&"weapon 0x9B877501: the player has it".to_string()), "{log:?}");
        assert!(log.iter().any(|l| l.starts_with("weapon 0x5595784F: the player does not have it")), "{log:?}");
    }

    #[test]
    fn weapon_requests_wait_for_pins_and_report_refusals() {
        let mut g = ShviGame::new(Fake { features: ALL, ..Fake::default() });
        for _ in 0..MAX_WEAPON_PINS {
            g.give_weapon(1, 1).unwrap();
        }
        assert_eq!(g.give_weapon(1, 1), Err(GameError::NotReady), "every pin in use: wait");
        g.set_now(WEAPON_PIN_US);
        assert_eq!(g.ops.unpinned.len(), MAX_WEAPON_PINS);

        g.ops.give = vec![Err(NOT_READY), Err(vicemp_scripthook::SHVI_E_UNSUPPORTED)];
        assert_eq!(g.give_weapon(2, 1), Err(GameError::NotReady), "no player ped yet");
        assert!(matches!(g.give_weapon(2, 1), Err(GameError::Failed(_))));
        assert_eq!(g.counts.weapons_failed, 1);

        // Pins still held at the end of a session are released.
        g.give_weapon(3, 1).unwrap();
        g.delete_all();
        assert_eq!(g.ops.unpinned.len(), MAX_WEAPON_PINS + 1);

        let mut g = ShviGame::new(Fake { features: Features { weapons: false, ..ALL }, ..Fake::default() });
        assert!(!g.capabilities().has(Capability::GiveWeapon));
        assert_eq!(g.give_weapon(1, 1), Err(GameError::Unsupported(Capability::GiveWeapon)));
        assert!(g.ops.calls.is_empty());
    }

    #[test]
    fn actions_are_sent_and_counted_once_per_start() {
        use vicemp_protocol::state_flags::{JUMPING, RUNNING, SHOOTING};
        let mut g = ShviGame::new(Fake { features: Features { actions: SHOOTING | RUNNING, ..ALL }, ..Fake::default() });
        g.ops.pos = Some([0.0; 3]);
        g.ops.actions = SHOOTING | JUMPING;
        assert_eq!(g.read_local().unwrap().transform.flags, SHOOTING, "an unbound getter's bit is never sent");
        g.read_local().unwrap();
        g.ops.actions = 0;
        g.read_local().unwrap();
        g.ops.actions = SHOOTING | RUNNING;
        g.read_local().unwrap();
        assert_eq!(g.counts.actions, [2, 0, 1, 0, 0, 0]);
        let log = g.take_log();
        assert_eq!(log.len(), 2, "the first of each kind is logged: {log:?}");
    }

    fn facing(x: f64, yaw: f32) -> TransformState {
        TransformState::with_yaw([x, 0.0, 5.0], yaw, [0.0; 3])
    }

    #[test]
    fn turns_without_moving_and_at_most_four_times_a_second() {
        let mut g = ShviGame::new(Fake { owner_every: 1, features: ALL, ..Fake::default() });
        g.set_now(0);
        let h = g.create_remote_player(&RemotePlayerSpec { model: 0, transform: facing(0.0, 1.0), name: String::new() }).unwrap();
        assert_eq!(g.ops.calls, ["create [0.0, 0.0, 4.0]", "block events"]);
        g.set_now(100_000);
        g.write_transform(h, &facing(0.0, 2.0)).unwrap();
        assert_eq!(g.counts.turns, 0, "too soon");
        g.set_now(300_000);
        g.write_transform(h, &facing(0.0, 2.0)).unwrap();
        g.set_now(600_000);
        g.write_transform(h, &facing(0.0, 2.05)).unwrap();
        assert_eq!(g.counts.turns, 1, "a 0.05 rad turn is not written");
        assert_eq!(g.counts.moves, 0, "standing still");
        assert_eq!(g.ops.calls.last().unwrap(), "turn 2.00");
        // Without the setter there are no turns.
        let mut g = ShviGame::new(Fake { owner_every: 1, ..Fake::default() });
        let h = g.create_remote_player(&RemotePlayerSpec { model: 0, transform: facing(0.0, 1.0), name: String::new() }).unwrap();
        g.set_now(1_000_000);
        g.write_transform(h, &facing(0.0, 3.0)).unwrap();
        assert_eq!(g.counts.turns, 0);
        assert!(!g.ops.calls.iter().any(|c| c == "block events"), "not bound, not called");
    }

    #[test]
    fn a_ped_the_game_removed_is_reported_gone() {
        let mut g = ShviGame::new(Fake { owner_every: 1, ..Fake::default() });
        let h = g.create_remote_player(&spec(0.0)).unwrap();
        g.ops.alive.clear();
        g.set_now(1_000_000);
        assert_eq!(g.write_transform(h, &at(5.0, 0.0, 5.0)), Err(GameError::InvalidHandle));
        assert_eq!(g.peds(), 0);
        assert_eq!(g.counts.moves, 0);
    }

    #[test]
    fn server_teleport_and_health() {
        let mut g = ShviGame::new(Fake { features: ALL, me: (150, 200), ..Fake::default() });
        assert_eq!(g.teleport_local_player([1.0, 2.0, 3.0]), Err(GameError::NotReady), "no player ped yet");
        g.ops.pos = Some([0.0; 3]);
        g.teleport_local_player([1.0, 2.0, 3.0]).unwrap();
        assert_eq!(g.ops.calls.last().unwrap(), "move me [1.0, 2.0, 2.0]", "lowered from centre to base");
        assert!(g.teleport_local_player([f64::NAN, 0.0, 0.0]).is_err());
        assert!(g.teleport_local_player([1.0e9, 0.0, 0.0]).is_err());
        g.set_local_player_health(500).unwrap();
        assert_eq!(g.ops.me.0, 200, "capped at the maximum");
        g.set_local_player_health(0).unwrap();
        assert_eq!(g.ops.me.0, 0);
        assert!(g.capabilities().has(Capability::TeleportLocalPlayer) && g.capabilities().has(Capability::SetLocalHealth));
        let mut g = ShviGame::new(Fake { me: (150, 200), ..Fake::default() });
        assert_eq!(g.set_local_player_health(10), Err(GameError::Unsupported(Capability::SetLocalHealth)));
        assert!(!g.capabilities().has(Capability::SetLocalHealth));
    }

    #[test]
    fn health_damage_clock_and_weather() {
        let mut g = ShviGame::new(Fake { owner_every: 1, features: ALL, me: (200, 200), heading: Some(3.8), ..Fake::default() });
        g.ops.pos = Some([1.0, 2.0, 3.0]);
        let me = g.read_local().unwrap();
        assert_eq!(me.vitals, Some(Vitals { health: 200, max: 200 }));
        assert!((me.transform.yaw() - (3.8 - std::f32::consts::TAU)).abs() < 1e-5, "the heading as yaw");
        g.damage_local_player(30).unwrap();
        assert_eq!(g.ops.me.0, 170);
        g.damage_local_player(500).unwrap();
        assert_eq!(g.ops.me.0, 0, "never below 0");
        g.damage_local_player(5).unwrap();
        assert_eq!(g.ops.me.0, 0);

        let h = g.create_remote_player(&spec(0.0)).unwrap();
        assert_eq!(g.entity_vitals(h), Ok(Vitals { health: 150, max: 150 }));
        assert_eq!(g.set_entity_health(h, 400), Ok(Vitals { health: 150, max: 150 }), "the game's clamp is read back");
        assert_eq!(g.set_entity_health(h, 0), Ok(Vitals { health: 0, max: 150 }));

        g.set_world_time(9 * 60 + 30).unwrap();
        assert_eq!(g.ops.clock, Some((9, 30)));
        g.set_weather(0x614A_1F91).unwrap();
        assert_eq!(g.ops.weather, Some(0x614A_1F91));
        assert!(g.capabilities().has(Capability::DamageLocalPlayer));

        // None of it without the natives.
        let mut g = ShviGame::new(Fake { me: (200, 200), ..Fake::default() });
        g.ops.pos = Some([1.0, 2.0, 3.0]);
        assert_eq!(g.read_local().unwrap().vitals, None);
        assert_eq!(g.damage_local_player(30), Err(GameError::Unsupported(Capability::DamageLocalPlayer)));
        assert_eq!(g.set_world_time(0), Err(GameError::Unsupported(Capability::SetWorldTime)));
        assert!(!g.capabilities().has(Capability::ReadHealth));
    }

    #[test]
    fn odd_game_health_values_are_not_sent() {
        assert_eq!(vitals((-5, 200)), Some(Vitals { health: 0, max: 200 }));
        assert_eq!(vitals((250, 200)), Some(Vitals { health: 200, max: 200 }));
        assert_eq!(vitals((10, 0)), None);
        assert_eq!(vitals((10, -1)), None);
        assert_eq!(vitals((10, 100_000)), None);
        assert!((turn(0.1, std::f32::consts::TAU - 0.1) - 0.2).abs() < 1e-5, "turns wrap");
    }

    fn at(x: f64, y: f64, z: f64) -> TransformState {
        TransformState { pos: [x, y, z], ..TransformState::default() }
    }

    fn spec(x: f64) -> RemotePlayerSpec {
        RemotePlayerSpec { model: 0, transform: at(x, 0.0, 5.0), name: String::new() }
    }

    #[test]
    fn creates_at_the_base_and_moves_at_most_twice_a_second() {
        let mut g = ShviGame::new(Fake { owner_every: 3, ..Fake::default() });
        g.set_now(1_000_000);
        let h = g.create_remote_player(&spec(10.0)).unwrap();
        assert_eq!(g.ops.calls, ["create [10.0, 0.0, 4.0]"], "a centre 1 m above the base");
        // Within 0.5 s of the last write nothing moves; after it, one move.
        g.set_now(1_400_000);
        g.write_transform(h, &at(11.0, 0.0, 5.0)).unwrap();
        g.set_now(1_500_000);
        g.write_transform(h, &at(12.0, 0.0, 5.0)).unwrap();
        g.set_now(1_600_000);
        g.write_transform(h, &at(13.0, 0.0, 5.0)).unwrap();
        assert_eq!(g.ops.calls[1..], ["move [12.0, 0.0, 4.0]"]);
        // Standing still: no write even when the time has come.
        g.set_now(2_100_000);
        g.write_transform(h, &at(12.01, 0.0, 5.0)).unwrap();
        assert_eq!(g.counts.moves, 1);
        // Never NaN or absurd positions.
        g.set_now(3_000_000);
        assert!(g.write_transform(h, &at(f64::NAN, 0.0, 0.0)).is_err());
        assert_eq!(g.counts.moves, 1);
    }

    #[test]
    fn deletes_only_on_an_owner_tick() {
        let mut g = ShviGame::new(Fake { owner_every: 4, ticks: 1, ..Fake::default() });
        let h = g.create_remote_player(&spec(0.0)).unwrap();
        g.destroy_entity(h).unwrap();
        assert_eq!(g.ops.calls[1..], ["mission (owner true)", "delete"]);
        assert_eq!(g.counts.deleted, 1);
        assert_eq!(g.destroy_entity(h), Err(GameError::InvalidHandle));

        let mut g = ShviGame::new(Fake { owner_every: 0, ..Fake::default() });
        let h = g.create_remote_player(&spec(0.0)).unwrap();
        assert!(g.destroy_entity(h).is_err());
        assert_eq!(g.ops.calls.len(), 1, "no delete without an owner tick");
        assert_eq!(g.counts.delete_failed, 1);
    }

    #[test]
    fn a_failed_creation_turns_creation_off() {
        let mut g = ShviGame::new(Fake { create: vec![Err(-2), Err(-6)], owner_every: 1, ..Fake::default() });
        assert_eq!(g.create_remote_player(&spec(0.0)), Err(GameError::NotReady), "not ready: the session retries");
        assert_eq!(g.create_remote_player(&spec(0.0)), Err(GameError::Unsupported(Capability::CreateRemotePlayer)));
        assert_eq!(g.create_remote_player(&spec(0.0)), Err(GameError::Unsupported(Capability::CreateRemotePlayer)));
        assert_eq!(g.ops.calls.len(), 2, "no call after the failure");
        assert!(g.take_log().iter().any(|l| l.contains("is off for this run")));
    }

    #[test]
    fn the_local_player_is_its_position_only() {
        let mut g = ShviGame::new(Fake { pos: Some([1.0, 2.0, 3.0]), ..Fake::default() });
        let p = g.read_local().unwrap();
        assert_eq!(p.transform.pos, [1.0, 2.0, 3.0]);
        assert_eq!(p.transform.rot, [0.0, 0.0, 0.0, 1.0]);
        g.ops.pos = None;
        assert_eq!(g.read_local(), Err(GameError::NotReady));
    }

    /// Two clients with fake games through the real server code: each shows the other as a ped
    /// where the other stands, and moves it when the other moves. Network only: this says nothing
    /// about the game (AGENTS.md rule 2).
    #[test]
    fn two_clients_see_each_other_through_the_server() {
        let mut server = vicemp_server::Server::new(vicemp_server::Config::default()).unwrap();
        let mut secure = vicemp_secure::ServerEndpoint::new(
            vicemp_secure::ServerKey::generate().unwrap(),
            vicemp_server::Config::default().secure_limits(),
        );
        let key = secure.public_key();
        let addrs: [SocketAddr; 2] = ["127.0.0.1:1001".parse().unwrap(), "127.0.0.1:1002".parse().unwrap()];
        let mut runners: Vec<Runner<Fake>> = [("alpha", [10.0, 0.0, 5.0]), ("bravo", [20.0, 0.0, 5.0])]
            .into_iter()
            .map(|(name, pos)| {
                let mut cfg = ClientConfig::new(name);
                cfg.game_build = vicemp_protocol::parse_build_id("b99f876b74d4a77f").unwrap();
                let ui = if name == "alpha" {
                    Ui { draw: true, keyboard: true, block: true, notify: true }
                } else {
                    Ui { notify: true, ..Ui::default() }
                };
                // alpha pins the server's key; bravo trusts on first use.
                let pin = (name == "alpha").then_some(key);
                Runner::new(
                    cfg,
                    pin,
                    Fake { owner_every: 1, pos: Some(pos), features: ALL, me: (200, 200), ui, ..Fake::default() },
                )
            })
            .collect();
        let channels: Vec<_> = (0..2).map(|_| std::sync::mpsc::channel::<ToNet>()).collect();
        let (samples_tx, samples_rx) = std::sync::mpsc::sync_channel(1);
        runners[0].set_script_samples(samples_tx);
        let mut script_samples = Vec::new();
        let mut inboxes: Vec<Vec<Vec<u8>>> = vec![Vec::new(), Vec::new()];
        let start = Instant::now();
        let mut logs: Vec<String> = Vec::new();
        let mut keys: Vec<[u8; 32]> = Vec::new();
        let mut hurt = false;
        let (mut opened, mut typed) = (false, false);
        let mut blocked_before_tab = 0;
        while start.elapsed() < Duration::from_millis(3000) {
            use crate::chat::vk;
            if !opened && start.elapsed() > Duration::from_millis(1000) {
                // Alpha opens the chat box, then (some ticks later) types "gg" and sends it.
                opened = true;
                runners[0].game.ops.keys = vec![Key::Down(vk::T), Key::Char('t')];
            }
            if !typed && start.elapsed() > Duration::from_millis(1200) {
                typed = true;
                runners[0].game.ops.keys = vec![Key::Char('g'), Key::Down(0x47), Key::Char('g'), Key::Down(vk::RETURN)];
            }
            let now = start.elapsed().as_micros() as u64;
            if start.elapsed() > Duration::from_millis(1500) {
                runners[1].game.ops.pos = Some([25.0, 0.0, 5.0]); // bravo walks 5 m
            }
            if start.elapsed() > Duration::from_millis(2600) && !runners[0].scoreboard.is_held() {
                // Alpha holds Tab: its scoreboard draws both players.
                runners[0].game.ops.keys.push(Key::Down(vk::TAB));
                blocked_before_tab = runners[0].game.ops.blocked_ticks;
            }
            if !hurt && start.elapsed() > Duration::from_millis(2000) {
                // Alice's game shows bravo's ped losing 30 of its 150.
                hurt = true;
                let ped = runners[0].game.ops.alive[0];
                runners[0].game.ops.peds_health.get_mut(&ped).unwrap().0 -= 30;
            }
            for i in 0..2 {
                let mut inbox = std::mem::take(&mut inboxes[i]).into_iter();
                runners[i].step(&mut || inbox.next(), &channels[i].0);
                while let Ok(m) = channels[i].1.try_recv() {
                    match m {
                        ToNet::Send(b) => {
                            let from = addrs[i];
                            for (to, bytes) in secure.receive(from, &b, now, |p| server.handle(from, p, now)) {
                                if let Some(j) = addrs.iter().position(|a| *a == to) {
                                    inboxes[j].push(bytes);
                                }
                            }
                        }
                        ToNet::Log(l) => logs.push(l),
                        ToNet::ServerKey(k) => keys.push(k),
                    }
                }
            }
            for (to, bytes) in secure.seal(server.tick(now)) {
                if let Some(j) = addrs.iter().position(|a| *a == to) {
                    inboxes[j].push(bytes);
                }
            }
            script_samples.extend(samples_rx.try_iter());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!((1..=3).contains(&script_samples.len()), "{script_samples:?}");
        assert!(script_samples.iter().all(|sample| sample.player_id == 1), "{script_samples:?}");
        assert!(script_samples.iter().any(|sample| sample.player_count == 2), "{script_samples:?}");
        let a = &runners[0].game;
        let b = &runners[1].game;
        assert_eq!(a.counts.created, 1, "alpha shows bravo once: {logs:?}");
        assert_eq!(b.counts.created, 1, "bravo shows alpha once: {logs:?}");
        assert_eq!(a.ops.calls[0], "create [20.0, 0.0, 4.0]", "{:?}", a.ops.calls);
        assert_eq!(b.ops.calls[0], "create [10.0, 0.0, 4.0]", "{:?}", b.ops.calls);
        assert!(a.ops.calls.iter().any(|c| c.starts_with("move [2")), "alpha moves bravo: {:?}", a.ops.calls);
        assert!(a.ops.calls.last().unwrap().starts_with("move [25.0"), "and ends where bravo stands: {:?}", a.ops.calls);
        assert_eq!(b.counts.moves, 0, "alpha stood still, so bravo never moved its ped");
        // 30 of the ped's 150 is 40 of bravo's 200.
        assert_eq!(b.ops.me.0, 160, "bravo took alice's hit: {logs:?}");
        assert_eq!(a.ops.peds_health.values().next().unwrap().0, 120, "alice's copy shows bravo's report");
        assert_eq!(server.metrics.hits_forwarded, 1);
        // Chat: alpha's box drew the line; bravo, without the draw names, got a notification.
        assert!(
            a.ops.drawn.iter().any(|d| matches!(d, Draw::Text { text, .. } if text == "alpha: gg")),
            "{:?}",
            a.ops.drawn.iter().rev().take(5).collect::<Vec<_>>()
        );
        assert!(a.ops.blocked_ticks >= 1, "keys were kept from the game while typing");
        assert_eq!(b.ops.notes, ["alpha: gg"]);
        assert!(b.ops.drawn.is_empty(), "bravo cannot draw");
        assert!(logs.iter().any(|l| l == "chat: alpha: gg"), "{logs:?}");
        assert!(logs.iter().any(|l| l.contains("chat shown in notifications, no typing")), "{logs:?}");
        // Scoreboard: alpha drew both names while Tab was held, and never kept Tab from the game.
        let drew = |name: &str| a.ops.drawn.iter().any(|d| matches!(d, Draw::Text { text, .. } if text == name));
        assert!(
            drew("2 players") && drew("alpha") && drew("bravo"),
            "{:?}",
            a.ops.drawn.iter().rev().take(12).collect::<Vec<_>>()
        );
        assert!(a.ops.drawn.iter().any(|d| matches!(d, Draw::Text { text, .. } if text.ends_with(" ms"))), "alpha's own ping");
        assert_eq!(a.ops.blocked_ticks, blocked_before_tab, "holding Tab keeps no keys from the game");
        // Both reported the server's key once, for the network thread to remember.
        assert_eq!(keys, [key, key]);
        assert!(logs.iter().any(|l| l.contains("secure channel up")), "{logs:?}");
    }

    #[test]
    fn delete_all_removes_every_ped() {
        let mut g = ShviGame::new(Fake { owner_every: 1, ..Fake::default() });
        g.create_remote_player(&spec(0.0)).unwrap();
        g.ops.create.push(Ok((9, 9)));
        g.create_remote_player(&spec(1.0)).unwrap();
        g.delete_all();
        assert_eq!(g.peds(), 0);
        assert_eq!(g.counts.deleted, 2);
    }
}
