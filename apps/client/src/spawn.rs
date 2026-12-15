//! The spawn-ped experiment (`VICEMP_EXPERIMENT=spawn-ped`, `vodka-test.cmd -SpawnPed`): ROADMAP
//! Phase 2 step 5, RESEARCH.md §10 (b) and (c).
//!
//! Once a save is loaded, one script fiber creates one ped 2 m from the player with ScriptHook VI's
//! `ped_create`, logs whether it exists and where for 10 s, then deletes it on an owner tick with
//! `SET_ENTITY_AS_MISSION_ENTITY` and `DELETE_PED`, and checks it is gone. Each step is logged; the
//! sequence stops at the first failure and never retries a creation the game refused (ScriptHook VI
//! leaves a timed-out request pinned on purpose).
//!
//! The sequence is written against [`World`] so it is tested without the game; the game side is
//! `shvi_entry::FiberWorld` in `lib.rs`.

use std::sync::atomic::{AtomicU32, Ordering};

/// `cs_mandy`, the model ScriptHook VI's trainer documents spawning (`docs/TRAINER.md`, "Model
/// names": `cs_mandy (0x95460BFDB3907738)`). Checked against `vicemp_scripthook::model_key`.
pub const MODEL_NAME: &str = "cs_mandy";
/// Where the ped goes, relative to the player (metres, world axes).
pub const OFFSET: [f32; 3] = [2.0, 0.0, 0.0];
/// Ticks to wait after the first one before starting (as the player read does).
pub const START_AFTER_TICKS: u64 = 600;
/// Seconds the ped is watched before it is deleted.
pub const WATCH_SECONDS: u32 = 10;
/// Ticks to wait for an owner tick before giving up on the delete.
pub const OWNER_TICK_TRIES: u32 = 600;
/// `ped_create` attempts that ended "not ready" (no owner tick within its own 10 s).
pub const CREATE_TRIES: u32 = 3;

/// What the experiment reached; shared with the plugin thread, which logs changes.
pub static STAGE: AtomicU32 = AtomicU32::new(Stage::Off as u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Stage {
    Off = 0,
    WaitingForWorld = 1,
    Creating = 2,
    Created = 3,
    Deleting = 4,
    Deleted = 5,
    Unavailable = 20,
    Blocked = 21,
    CreateFailed = 22,
    NoOwnerTick = 23,
    StillExists = 24,
    Vanished = 25,
}

impl Stage {
    pub fn from_u32(v: u32) -> Stage {
        use Stage::*;
        [
            Off,
            WaitingForWorld,
            Creating,
            Created,
            Deleting,
            Deleted,
            Unavailable,
            Blocked,
            CreateFailed,
            NoOwnerTick,
            StillExists,
            Vanished,
        ]
        .into_iter()
        .find(|s| *s as u32 == v)
        .unwrap_or(Off)
    }

    pub fn text(self) -> &'static str {
        match self {
            Stage::Off => "off",
            Stage::WaitingForWorld => "waiting for the world (a loaded save)",
            Stage::Creating => "creating one ped (ped_create)",
            Stage::Created => "ped created; watching it for 10 s",
            Stage::Deleting => "deleting it on an owner tick",
            Stage::Deleted => "done: the ped was created, seen, deleted and is gone",
            Stage::Unavailable => "off: the script host or this build lacks something it needs (see vise.log)",
            Stage::Blocked => "stopped: ScriptHook VI's online guard latched",
            Stage::CreateFailed => "stopped: ped_create failed (see vise.log)",
            Stage::NoOwnerTick => "stopped: no owner tick for the delete; the ped was left",
            Stage::StillExists => "stopped: the ped still exists after DELETE_PED",
            Stage::Vanished => "stopped: the ped was gone before the delete",
        }
    }
}

pub fn stage() -> Stage {
    Stage::from_u32(STAGE.load(Ordering::Acquire))
}

pub fn set_stage(s: Stage) {
    STAGE.store(s as u32, Ordering::Release);
}

/// A 16-byte entity reference (`shvi_entity_ref`), as the sequence sees it.
pub type Ref = (u64, u64);

/// What the sequence needs from the game. Every call is made in the fiber.
pub trait World {
    fn wait(&mut self, ms: u32);
    fn blocked(&mut self) -> bool;
    fn ticks(&mut self) -> u64;
    fn owner_tick(&mut self) -> bool;
    fn player_pos(&mut self) -> Option<[f32; 3]>;
    /// `Err` holds a ScriptHook VI status code.
    fn ped_create(&mut self, pos: [f32; 3], heading: f32) -> Result<Ref, i32>;
    fn exists(&mut self, e: Ref) -> bool;
    fn coords(&mut self, e: Ref) -> [f32; 3];
    fn set_mission_entity(&mut self, e: Ref);
    /// `DELETE_PED(&e)`; returns the reference as the game left it.
    fn delete_ped(&mut self, e: Ref) -> Ref;
    fn log(&mut self, line: &str);
}

const NOT_READY: i32 = -2;

/// Runs the experiment to its end or its first failure, and returns the stage it ended on.
pub fn run(w: &mut impl World) -> Stage {
    let end = |w: &mut dyn FnMut(&str), s: Stage| {
        w(&format!("ViceMP spawn-ped: {}", s.text()));
        set_stage(s);
        s
    };
    set_stage(Stage::WaitingForWorld);
    let me = loop {
        if w.blocked() {
            return end(&mut |l| w.log(l), Stage::Blocked);
        }
        if w.ticks() >= START_AFTER_TICKS {
            if let Some(p) = w.player_pos() {
                break p;
            }
        }
        w.wait(1000);
    };
    let at = [me[0] + OFFSET[0], me[1] + OFFSET[1], me[2] + OFFSET[2]];
    set_stage(Stage::Creating);
    w.log(&format!(
        "ViceMP spawn-ped: player at ({:.2}, {:.2}, {:.2}); creating {MODEL_NAME} at ({:.2}, {:.2}, {:.2}), heading 0",
        me[0], me[1], me[2], at[0], at[1], at[2]
    ));
    let mut tries = 0;
    let ped = loop {
        tries += 1;
        match w.ped_create(at, 0.0) {
            Ok(p) if p != (0, 0) => break p,
            Ok(_) => {
                w.log("ViceMP spawn-ped: ped_create returned ok with a null reference");
                return end(&mut |l| w.log(l), Stage::CreateFailed);
            }
            Err(NOT_READY) if tries < CREATE_TRIES => {
                w.log(&format!("ViceMP spawn-ped: ped_create: not ready (try {tries} of {CREATE_TRIES}); trying again"))
            }
            Err(rc) => {
                w.log(&format!("ViceMP spawn-ped: ped_create returned {rc} ({})", vicemp_scripthook::status_text(rc)));
                return end(&mut |l| w.log(l), Stage::CreateFailed);
            }
        }
    };
    let c = w.coords(ped);
    let exists = w.exists(ped);
    w.log(&format!(
        "ViceMP spawn-ped: created reference {:016X}:{:016X}; exists {exists}, at ({:.2}, {:.2}, {:.2}), {:.2} m from the request",
        ped.0,
        ped.1,
        c[0],
        c[1],
        c[2],
        distance(c, at)
    ));
    set_stage(Stage::Created);
    for s in 1..=WATCH_SECONDS {
        w.wait(1000);
        if w.blocked() {
            return end(&mut |l| w.log(l), Stage::Blocked);
        }
        let exists = w.exists(ped);
        if !exists {
            w.log(&format!("ViceMP spawn-ped: after {s} s the ped no longer exists"));
            return end(&mut |l| w.log(l), Stage::Vanished);
        }
        let c = w.coords(ped);
        w.log(&format!("ViceMP spawn-ped: after {s} s: exists, at ({:.2}, {:.2}, {:.2})", c[0], c[1], c[2]));
    }
    set_stage(Stage::Deleting);
    let mut waited = 0;
    while !w.owner_tick() {
        waited += 1;
        if waited >= OWNER_TICK_TRIES {
            w.log(&format!("ViceMP spawn-ped: no owner tick in {OWNER_TICK_TRIES} ticks"));
            return end(&mut |l| w.log(l), Stage::NoOwnerTick);
        }
        w.wait(0);
    }
    w.set_mission_entity(ped);
    let after = w.delete_ped(ped);
    w.log(&format!(
        "ViceMP spawn-ped: DELETE_PED on an owner tick (after {waited} ticks waiting); reference afterwards {:016X}:{:016X}",
        after.0, after.1
    ));
    w.wait(1000);
    if w.exists(ped) {
        return end(&mut |l| w.log(l), Stage::StillExists);
    }
    end(&mut |l| w.log(l), Stage::Deleted)
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake game: ticks advance on each wait; the ped lives until deleted on an owner tick.
    #[derive(Default)]
    struct Fake {
        ticks: u64,
        owner_every: u64,
        create: Vec<Result<Ref, i32>>,
        alive: bool,
        vanish_after_waits: Option<u32>,
        delete_works: bool,
        waits: u32,
        calls: Vec<String>,
        lines: Vec<String>,
    }

    impl World for Fake {
        fn wait(&mut self, ms: u32) {
            self.waits += 1;
            self.ticks += if ms == 0 { 1 } else { 30 };
            if self.vanish_after_waits.is_some_and(|n| self.waits >= n) {
                self.alive = false;
            }
        }
        fn blocked(&mut self) -> bool {
            false
        }
        fn ticks(&mut self) -> u64 {
            self.ticks
        }
        fn owner_tick(&mut self) -> bool {
            self.owner_every != 0 && self.ticks % self.owner_every == 0
        }
        fn player_pos(&mut self) -> Option<[f32; 3]> {
            Some([10.0, 20.0, 3.0])
        }
        fn ped_create(&mut self, pos: [f32; 3], _: f32) -> Result<Ref, i32> {
            self.calls.push(format!("create {pos:?}"));
            let r = self.create.remove(0);
            self.alive = r.is_ok();
            r
        }
        fn exists(&mut self, _: Ref) -> bool {
            self.alive
        }
        fn coords(&mut self, _: Ref) -> [f32; 3] {
            [12.0, 20.0, 3.0]
        }
        fn set_mission_entity(&mut self, _: Ref) {
            let owner = self.owner_tick();
            self.calls.push(format!("mission (owner {owner})"));
        }
        fn delete_ped(&mut self, _: Ref) -> Ref {
            let owner = self.owner_tick();
            self.calls.push(format!("delete (owner {owner})"));
            if self.delete_works {
                self.alive = false;
            }
            (0, 0)
        }
        fn log(&mut self, line: &str) {
            self.lines.push(line.to_string());
        }
    }

    fn fake() -> Fake {
        Fake { owner_every: 7, create: vec![Ok((0xA, 0xB))], delete_works: true, ..Fake::default() }
    }

    #[test]
    fn the_model_key_is_the_cited_one() {
        assert_eq!(vicemp_scripthook::model_key(MODEL_NAME), 0x9546_0BFD_B390_7738);
    }

    // The tests share STAGE, so they run in one test to keep the order fixed.
    #[test]
    fn sequences() {
        // Success: waits for the world, creates 2 m away, watches, deletes on an owner tick.
        let mut w = fake();
        assert_eq!(run(&mut w), Stage::Deleted);
        assert_eq!(stage(), Stage::Deleted);
        assert!(w.ticks >= START_AFTER_TICKS);
        assert_eq!(w.calls, ["create [12.0, 20.0, 3.0]", "mission (owner true)", "delete (owner true)"]);
        assert!(w.lines.iter().any(|l| l.contains("0.00 m from the request")), "{:?}", w.lines);
        assert_eq!(w.lines.iter().filter(|l| l.contains(": exists, at")).count(), WATCH_SECONDS as usize);

        // "Not ready" is retried up to CREATE_TRIES; a refusal is not.
        let mut w = fake();
        w.create = vec![Err(-2), Err(-2), Ok((1, 2))];
        assert_eq!(run(&mut w), Stage::Deleted);
        let mut w = fake();
        w.create = vec![Err(-2), Err(-2), Err(-2)];
        assert_eq!(run(&mut w), Stage::CreateFailed);
        let mut w = fake();
        w.create = vec![Err(-6)];
        assert_eq!(run(&mut w), Stage::CreateFailed);
        assert_eq!(w.calls.len(), 1, "a failed creation is not repeated");
        assert!(w.lines.iter().any(|l| l.contains("returned -6 (failed)")), "{:?}", w.lines);
        let mut w = fake();
        w.create = vec![Ok((0, 0))];
        assert_eq!(run(&mut w), Stage::CreateFailed);

        // No owner tick: the delete is never attempted.
        let mut w = fake();
        w.owner_every = 0;
        assert_eq!(run(&mut w), Stage::NoOwnerTick);
        assert_eq!(w.calls.len(), 1);

        // The game keeps the ped, or drops it on its own.
        let mut w = fake();
        w.delete_works = false;
        assert_eq!(run(&mut w), Stage::StillExists);
        let mut w = fake();
        w.vanish_after_waits = Some(25);
        assert_eq!(run(&mut w), Stage::Vanished);
        assert_eq!(w.calls.len(), 1, "nothing is deleted that is gone");
    }

    #[test]
    fn every_stage_round_trips() {
        for v in 0..30 {
            let s = Stage::from_u32(v);
            assert!(s == Stage::Off || s as u32 == v);
            assert!(!s.text().is_empty());
        }
    }
}
