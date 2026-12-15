//! Calling game natives through ScriptHook VI, by name.
//!
//! Sources, all ScriptHook VI at commit `013488cf5df54dd37fa4eea86fb6bb32750ad223`:
//! - `sdk/include/shvi/shvi.h` `shvi_engine_hash`: a native's id is
//!   `SHVI_ENGINE_HASH_TAG | atStringHash(name)`; atStringHash folds ASCII case, hashes `\` as `/`
//!   and, with a leading `"`, stops at the closing quote.
//! - `sdk/include/shvi/natives_vi.hpp` (generated for build 1.0.2.1): an entity is a 16-byte
//!   reference pushed as two cells (`lo`, `hi`); a vector3 comes back as x, y, z (+ padding) in
//!   two cells; a bool argument is 1 or 0; a signed int is sign-extended.
//! - `src/core/core_main.cpp` `ApiNativeCall`: outside a tick or script callback the host refuses
//!   the call and returns zeroed cells, never null. Both buffers it can return hold four cells
//!   (`g_zero[4]`, `core_main.cpp:120`; `ret_[4]`, `core/invoker.h:148`), so reading two is safe.
//!
//! Which natives exist comes from the script host's native table. ViceMP's host is VISE, whose
//! ScriptHook VI bridge takes the same engine-hash ids (`SHVI_ENGINE_HASH_TAG` in
//! `sdk/compat/shvi/shvi.h`) and resolves their low 32 bits against the joaat of each name in its
//! map, with and without the `NAMESPACE::` prefix (`resolve_shvi_hash` in
//! `compat/scripthookvi/src/shvi_bridge.cpp`; `core/src/native_registry.cpp:735-746`); the map is
//! `profiles\natives.1.0.2.1.json` (bundled), all VISE commit `e3be05ee3bf494edc08623b4a35f9392225013b2`.
//! Every name below is in that map except `VI_GIVE_ITEM_TO_PED_ASYNC`. ViceMP checks each with
//! `native_exists` before use. What the natives mean is still cited from ScriptHook VI.
//! ScriptHook VI's `docs/TRAINER.md` records `PLAYER_PED_ID` and `GET_ENTITY_COORDS` as checked in
//! a running game (2026-11-25, "real position, updated as the game moved the player");
//! `GET_ENTITY_ROTATION` is in the table but not recorded as checked there.

use crate::Host;

/// `SHVI_ENGINE_HASH_TAG` ("VI").
pub const ENGINE_HASH_TAG: u64 = 0x5649_0000_0000_0000;

/// The id ScriptHook VI binds native `name` under (`shvi_engine_hash`).
pub const fn engine_hash(name: &str) -> u64 {
    let s = name.as_bytes();
    let mut i = 0;
    let quoted = !s.is_empty() && s[0] == b'"';
    if quoted {
        i = 1;
    }
    let mut h: u32 = 0;
    while i < s.len() && !(quoted && s[i] == b'"') {
        let mut c = s[i];
        if c.is_ascii_uppercase() {
            c += b'a' - b'A';
        } else if c == b'\\' {
            c = b'/';
        }
        h = h.wrapping_add(c as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h = h.wrapping_add(h << 15);
    ENGINE_HASH_TAG | h as u64
}

/// A script entity reference (`shvi_entity_ref`). Both words 0 is the null reference.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EntityRef {
    pub lo: u64,
    pub hi: u64,
}

impl EntityRef {
    pub fn is_null(&self) -> bool {
        self.lo == 0 && self.hi == 0
    }
}

/// The natives ViceMP's local-player read needs.
pub const PLAYER_READ_NATIVES: [&str; 3] = ["PLAYER_PED_ID", "GET_ENTITY_COORDS", "GET_ENTITY_ROTATION"];

/// The natives the spawn-ped experiment needs besides `ped_create`. Cells from ScriptHook VI
/// `nativedb/db/1794606036/natives.json`: `DOES_ENTITY_EXIST` (entity: 2 cells, returns a bool),
/// `SET_ENTITY_AS_MISSION_ENTITY` (entity, bool, bool: cells 2, 1, 1) and `DELETE_PED` (one cell: the
/// address of the reference, which the trainer notes it clears). ScriptHook VI's trainer deletes
/// peds this way on an owner tick (`samples/trainer/trainer.hpp:1209-1210`; `docs/TRAINER.md`
/// §3, "19 of 19 vehicles gone" for the vehicle equivalent).
pub const SPAWN_PED_NATIVES: [&str; 5] =
    ["PLAYER_PED_ID", "GET_ENTITY_COORDS", "DOES_ENTITY_EXIST", "SET_ENTITY_AS_MISSION_ENTITY", "DELETE_PED"];

/// The session experiment's natives: the spawn-ped ones plus `SET_ENTITY_COORDS`, which ScriptHook
/// VI's default table binds and its trainer ran in game (`docs/TRAINER.md` §3).
pub const SESSION_NATIVES: [&str; 6] = [
    "PLAYER_PED_ID",
    "GET_ENTITY_COORDS",
    "DOES_ENTITY_EXIST",
    "SET_ENTITY_AS_MISSION_ENTITY",
    "DELETE_PED",
    "SET_ENTITY_COORDS",
];

/// Natives the session uses when they are bound, each switched off on its own when not. Health,
/// clock and weather are in ScriptHook VI's default table and were run in game by its trainer
/// (`docs/TRAINER.md`, "Checked in the running game": `SET_CLOCK_TIME` 08:00 to 09:00,
/// `SET_ENTITY_HEALTH` and `GET_ENTITY_MAX_HEALTH` 130/130 to 200/200, kill nearby peds "health 150
/// to 0", weather types each giving their own read-back). The heading pair and
/// `SET_BLOCKING_OF_NON_TEMPORARY_EVENTS` were added from ScriptHook VI's full table (and are in
/// VISE's map): `GET_ENTITY_HEADING` was read in game (radians: "3.8 for a forward
/// vector at 219 degrees", `samples/trainer/trainer.hpp:113`); `SET_ENTITY_HEADING` takes radians in
/// the code but was not confirmed by read-back (`docs/TRAINER.md`); the event blocker is named by
/// its code position only and has not run in game.
pub const SESSION_OPTIONAL_NATIVES: [&str; 8] = [
    "GET_ENTITY_HEALTH",
    "GET_ENTITY_MAX_HEALTH",
    "SET_ENTITY_HEALTH",
    "GET_ENTITY_HEADING",
    "SET_ENTITY_HEADING",
    "SET_CLOCK_TIME",
    "SET_WEATHER_TYPE",
    "SET_BLOCKING_OF_NON_TEMPORARY_EVENTS",
];

/// Getters for what a ped is doing, each `BOOL f(Ped)` (two cells in, a bool out) by ScriptHook VI's
/// full table (`nativedb/db/1794606036/native_table_full.json`, `natives_full.hpp`). All are named by
/// code position only ("corroborated") and none has run in game; the session reads the local
/// player's with them and counts what they report, so a session run shows which of them work.
/// ScriptHook VI's `docs/TRAINER.md` notes `IS_PED_JUMPING` stayed 0 when its trainer tried to make
/// the player jump, which the game does not allow freely. Paired with the protocol's action flags.
pub const ACTION_NATIVES: [(&str, u16); 6] = [
    ("IS_PED_SHOOTING", 1 << 2),
    ("IS_PED_IN_MELEE_COMBAT", 1 << 3),
    ("IS_PED_RUNNING", 1 << 4),
    ("IS_PED_SPRINTING", 1 << 5),
    ("IS_PED_JUMPING", 1 << 6),
    ("IS_PED_RELOADING", 1 << 7),
];

/// The natives the session needs to give the local player weapons, as ScriptHook VI's trainer
/// does. **Off under VISE:** `VI_GIVE_ITEM_TO_PED_ASYNC` is not in VISE's map, and VISE's bridge
/// answers `script_native_task` and `script_object_pin` with `SHVI_E_UNSUPPORTED`
/// (`shvi_bridge.cpp:866-876, 996-1003` at VISE `e3be05e`), so the capability is not offered.
/// `VI_GIVE_ITEM_TO_PED_ASYNC` (10 cells: ped, the
/// item block, cancellation token, task type) is never called directly: it goes through the host's
/// `script_native_task` ([`crate::Fiber::give_item`]), as ScriptHook VI's trainer does; its record
/// (`docs/TRAINER.md` §5): `HAS_PED_GOT_WEAPON` for `0x9B877501` went from 0 to 1, and giving every
/// listed weapon took the player from 3 to 12. `HAS_PED_GOT_WEAPON(ped, hash, 0, false)` (5 cells,
/// returns a bool) is how the trainer counts the player's weapons (`samples/trainer/trainer.hpp:960`);
/// the session reads it back after each gift.
pub const WEAPON_NATIVES: [&str; 2] = ["VI_GIVE_ITEM_TO_PED_ASYNC", "HAS_PED_GOT_WEAPON"];

/// Native calls, valid only inside a tick callback or script fiber (the host refuses them anywhere
/// else).
pub struct Natives<'a> {
    host: &'a Host,
}

impl<'a> Natives<'a> {
    /// # Safety
    /// Only inside a ScriptHook VI tick callback, on the thread it runs on, and only while the
    /// value lives within that callback.
    pub unsafe fn in_tick(host: &'a Host) -> Self {
        Self { host }
    }

    fn call(&self, name: &str, args: &[u64]) -> [u64; 2] {
        let api = self.host.api();
        // SAFETY: every function pointer was checked present by `Host::from_raw`; the caller of
        // `in_tick` guarantees we are in a tick, where the host allows native calls. The host
        // returns at least two readable cells (zeroed when it refuses).
        unsafe {
            (api.native_init.expect("checked"))(engine_hash(name));
            for &a in args {
                (api.native_push64.expect("checked"))(a);
            }
            let r = (api.native_call.expect("checked"))();
            if r.is_null() { [0, 0] } else { [r.read(), r.add(1).read()] }
        }
    }

    /// `PLAYER_PED_ID()`: the local player's ped, `None` for the null reference.
    pub fn player_ped(&self) -> Option<EntityRef> {
        let [lo, hi] = self.call("PLAYER_PED_ID", &[]);
        Some(EntityRef { lo, hi }).filter(|r| !r.is_null())
    }

    /// `GET_ENTITY_COORDS(entity, alive)`: x, y, z in metres.
    pub fn entity_coords(&self, e: EntityRef, alive: bool) -> [f32; 3] {
        vector3(self.call("GET_ENTITY_COORDS", &[e.lo, e.hi, alive as u64]))
    }

    /// `GET_ENTITY_ROTATION(entity, order)`: three Euler angles as the game returns them. Their
    /// units and axis order on GTA VI are not verified; ViceMP only logs them for now.
    pub fn entity_rotation(&self, e: EntityRef, order: i32) -> [f32; 3] {
        vector3(self.call("GET_ENTITY_ROTATION", &[e.lo, e.hi, order as i64 as u64]))
    }

    /// `DOES_ENTITY_EXIST(entity)`. The table records the return as a byte (`movzx al`), so only
    /// the low byte of the cell is read.
    pub fn does_entity_exist(&self, e: EntityRef) -> bool {
        self.call("DOES_ENTITY_EXIST", &[e.lo, e.hi])[0] as u8 != 0
    }

    /// `SET_ENTITY_AS_MISSION_ENTITY(entity, script_host_object, grab_from_other_script)`. Acts for
    /// the running script: call it on an owner tick.
    pub fn set_entity_as_mission_entity(&self, e: EntityRef, script_host_object: bool, grab: bool) {
        self.call("SET_ENTITY_AS_MISSION_ENTITY", &[e.lo, e.hi, script_host_object as u64, grab as u64]);
    }

    /// `SET_ENTITY_COORDS(entity, pos, keep_tasks, false, false, false, -1.0)`: puts the entity's
    /// base at `pos`. Cells from ScriptHook VI `sdk/include/shvi/natives_vi.hpp` (entity 2, vector3 2
    /// as `x | y << 32` then z, four bools, a float); the flags as its trainer passes them
    /// (`samples/trainer/trainer.hpp`). `docs/TRAINER.md` §3: with the first flag false the game
    /// ends the ped's tasks on every call and faulted when that was repeated, so ViceMP always
    /// passes true and has no parameter for it.
    pub fn set_entity_coords(&self, e: EntityRef, pos: [f32; 3]) {
        let xy = (pos[1].to_bits() as u64) << 32 | pos[0].to_bits() as u64;
        let float = |f: f32| f.to_bits() as u64;
        self.call("SET_ENTITY_COORDS", &[e.lo, e.hi, xy, float(pos[2]), 1, 0, 0, 0, float(-1.0)]);
    }

    /// `GET_ENTITY_HEALTH(entity)`: an int (`natives_vi.hpp`); 0 is dead.
    pub fn entity_health(&self, e: EntityRef) -> i32 {
        self.call("GET_ENTITY_HEALTH", &[e.lo, e.hi])[0] as u32 as i32
    }

    /// `GET_ENTITY_MAX_HEALTH(entity, false)`, as ScriptHook VI's trainer calls it.
    pub fn entity_max_health(&self, e: EntityRef) -> i32 {
        self.call("GET_ENTITY_MAX_HEALTH", &[e.lo, e.hi, 0])[0] as u32 as i32
    }

    /// `SET_ENTITY_HEALTH(entity, health, null, false, false)`: the form ScriptHook VI's trainer
    /// heals and kills with (`samples/trainer/trainer.hpp`, `player.heal`, `world.killpeds`). Seven
    /// cells: entity 2, int, the instigator's reference 2 (null), two bools.
    pub fn set_entity_health(&self, e: EntityRef, health: i32) {
        self.call("SET_ENTITY_HEALTH", &[e.lo, e.hi, health as i64 as u64, 0, 0, 0, 0]);
    }

    /// `UI_DRAW_TEXT(utf8, x, y, scale, font, rgba, align)`: ScriptHook VI's engine contract name
    /// for its shared draw list (`sdk/include/shvi/vi_ui.hpp`; bound in
    /// `src/games/gta6/gta6_profile.cpp` "UI_DRAW_RECT/UI_DRAW_TEXT bound to the shared draw list"),
    /// not a game native. Coordinates 0..1 from the top left; `rgba` 0xRRGGBBAA; `align` 0 left,
    /// 1 centre, 2 right; font 0 regular, 1 bold. Drawn for this tick only. The host copies the text
    /// (`src/engine/draw.h`, `AddText`: "the text is copied").
    pub fn ui_draw_text(&self, text: &str, pos: [f32; 2], scale: f32, font: i32, rgba: u32, align: i32) {
        let Ok(c) = std::ffi::CString::new(text.replace('\0', "")) else { return };
        let f = |v: f32| v.to_bits() as u64;
        self.call(
            "UI_DRAW_TEXT",
            &[c.as_ptr() as u64, f(pos[0]), f(pos[1]), f(scale), font as i64 as u64, rgba as u64, align as i64 as u64],
        );
    }

    /// `UI_DRAW_RECT(x, y, w, h, rgba)`: a filled rectangle this tick, like [`Self::ui_draw_text`].
    pub fn ui_draw_rect(&self, pos: [f32; 2], size: [f32; 2], rgba: u32) {
        let f = |v: f32| v.to_bits() as u64;
        self.call("UI_DRAW_RECT", &[f(pos[0]), f(pos[1]), f(size[0]), f(size[1]), rgba as u64]);
    }

    /// `GET_ENTITY_HEADING(entity)`: radians (see [`SESSION_OPTIONAL_NATIVES`]).
    pub fn entity_heading(&self, e: EntityRef) -> f32 {
        f32::from_bits(self.call("GET_ENTITY_HEADING", &[e.lo, e.hi])[0] as u32)
    }

    /// `SET_ENTITY_HEADING(entity, radians)`. Not confirmed in game by read-back.
    pub fn set_entity_heading(&self, e: EntityRef, radians: f32) {
        self.call("SET_ENTITY_HEADING", &[e.lo, e.hi, radians.to_bits() as u64]);
    }

    /// `SET_CLOCK_TIME(hours, minutes, seconds, false)`, as ScriptHook VI's trainer sets the hour.
    pub fn set_clock_time(&self, hours: i32, minutes: i32, seconds: i32) {
        self.call("SET_CLOCK_TIME", &[hours as i64 as u64, minutes as i64 as u64, seconds as i64 as u64, 0]);
    }

    /// `SET_WEATHER_TYPE(hash, true, true, false, 0.0, false, true)`: the only form that worked in
    /// game for ScriptHook VI's trainer (`samples/trainer/trainer.hpp`, `SetWeatherNow`).
    pub fn set_weather_type(&self, hash: u32) {
        self.call("SET_WEATHER_TYPE", &[hash as u64, 1, 1, 0, 0.0f32.to_bits() as u64, 0, 1]);
    }

    /// `SET_BLOCKING_OF_NON_TEMPORARY_EVENTS(ped, on)`: meant to keep a ped from reacting on its own
    /// (fleeing, fighting back). Named by code position only; not run in game yet.
    pub fn set_blocking_of_non_temporary_events(&self, e: EntityRef, on: bool) {
        self.call("SET_BLOCKING_OF_NON_TEMPORARY_EVENTS", &[e.lo, e.hi, on as u64]);
    }

    /// `HAS_PED_GOT_WEAPON(ped, hash, 0, false)`, as ScriptHook VI's trainer reads it.
    pub fn has_ped_got_weapon(&self, e: EntityRef, hash: u32) -> bool {
        self.call("HAS_PED_GOT_WEAPON", &[e.lo, e.hi, hash as u64, 0, 0])[0] as u8 != 0
    }

    /// One of [`ACTION_NATIVES`] on `e`; `None` for a name not in that list.
    pub fn ped_is(&self, name: &str, e: EntityRef) -> Option<bool> {
        ACTION_NATIVES.iter().any(|(n, _)| *n == name).then(|| self.call(name, &[e.lo, e.hi])[0] as u8 != 0)
    }

    /// `DELETE_PED(&ped)`: deletes the ped if the running script owns it. Call it on an owner tick
    /// after [`Natives::set_entity_as_mission_entity`]. The game may clear `*ped`.
    pub fn delete_ped(&self, ped: &mut EntityRef) {
        self.call("DELETE_PED", &[ped as *mut EntityRef as u64]);
    }
}

/// x, y, z from the two cells of a returned vector3.
pub fn vector3(cells: [u64; 2]) -> [f32; 3] {
    let lo = cells[0];
    [f32::from_bits(lo as u32), f32::from_bits((lo >> 32) as u32), f32::from_bits(cells[1] as u32)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ApiPrefix, Host};
    use std::cell::RefCell;
    use std::ffi::c_int;

    #[test]
    fn hash_matches_the_cited_vectors() {
        // ScriptHook VI tests/trainer_tests.cpp: joaat("adder") == 0xB779A091, "the public GTA V
        // value"; atStringHash is the same function.
        assert_eq!(engine_hash("adder"), ENGINE_HASH_TAG | 0xB779_A091);
        assert_eq!(engine_hash("ADDER"), engine_hash("adder"), "case folds");
        assert_eq!(engine_hash("\"adder\" ignored"), engine_hash("adder"), "a quoted name stops at the quote");
        assert_eq!(engine_hash("a\\b"), engine_hash("a/b"));
        assert_eq!(engine_hash(""), ENGINE_HASH_TAG);
    }

    #[test]
    fn vector3_reads_two_cells() {
        let cells = [(2.5f32.to_bits() as u64) << 32 | 1.0f32.to_bits() as u64, (-3.0f32).to_bits() as u64];
        assert_eq!(vector3(cells), [1.0, 2.5, -3.0]);
    }

    thread_local! {
        static CALLS: RefCell<Vec<(u64, Vec<u64>)>> = const { RefCell::new(Vec::new()) };
        static REPLY: RefCell<[u64; 4]> = const { RefCell::new([0; 4]) };
    }
    unsafe extern "C" fn init(h: u64) {
        CALLS.with(|c| c.borrow_mut().push((h, Vec::new())));
    }
    unsafe extern "C" fn push(v: u64) {
        CALLS.with(|c| c.borrow_mut().last_mut().unwrap().1.push(v));
    }
    unsafe extern "C" fn call() -> *mut u64 {
        REPLY.with(|r| r.as_ptr() as *mut u64)
    }
    unsafe extern "C" fn exists(_: u64) -> c_int {
        1
    }

    fn host() -> Host {
        let mut t = crate::tests::table();
        t.native_init = Some(init);
        t.native_push64 = Some(push);
        t.native_call = Some(call);
        t.native_exists = Some(exists);
        let t: &'static ApiPrefix = Box::leak(Box::new(t));
        // SAFETY: a leaked table.
        unsafe { Host::from_raw(t) }.unwrap()
    }

    #[test]
    fn calls_push_the_documented_cells() {
        let host = host();
        // SAFETY: the fake host allows calls anywhere.
        let n = unsafe { Natives::in_tick(&host) };

        REPLY.with(|r| *r.borrow_mut() = [0, 0, 0, 0]);
        assert_eq!(n.player_ped(), None, "a null reference is no player");
        REPLY.with(|r| *r.borrow_mut() = [0x11, 0x22, 0, 0]);
        let me = n.player_ped().unwrap();
        assert_eq!(me, EntityRef { lo: 0x11, hi: 0x22 });

        let xy = (20.0f32.to_bits() as u64) << 32 | 10.0f32.to_bits() as u64;
        REPLY.with(|r| *r.borrow_mut() = [xy, 30.0f32.to_bits() as u64, 0, 0]);
        assert_eq!(n.entity_coords(me, true), [10.0, 20.0, 30.0]);
        n.entity_rotation(me, -1);

        let calls = CALLS.with(|c| c.borrow().clone());
        assert_eq!(calls.len(), 4);
        assert_eq!(calls[0], (engine_hash("PLAYER_PED_ID"), vec![]));
        assert_eq!(calls[2], (engine_hash("GET_ENTITY_COORDS"), vec![0x11, 0x22, 1]));
        assert_eq!(calls[3], (engine_hash("GET_ENTITY_ROTATION"), vec![0x11, 0x22, u64::MAX]), "ints sign-extend");
    }

    #[test]
    fn ui_draw_calls_push_the_contract_cells() {
        let host = host();
        // SAFETY: the fake host accepts calls anywhere.
        let n = unsafe { Natives::in_tick(&host) };
        CALLS.with(|c| c.borrow_mut().clear());
        n.ui_draw_rect([0.1, 0.2], [0.3, 0.4], 0x0000_0080);
        n.ui_draw_text("hi", [0.5, 0.25], 0.35, 1, 0xFFFF_FFFF, 2);
        let calls = CALLS.with(|c| c.borrow().clone());
        let f = |v: f32| v.to_bits() as u64;
        assert_eq!(calls[0], (engine_hash("UI_DRAW_RECT"), vec![f(0.1), f(0.2), f(0.3), f(0.4), 0x80]));
        let (h, cells) = &calls[1];
        assert_eq!(*h, engine_hash("UI_DRAW_TEXT"));
        assert_eq!(cells.len(), 7, "utf8, x, y, scale, font, rgba, align");
        assert_eq!(&cells[1..], &[f(0.5), f(0.25), f(0.35), 1, 0xFFFF_FFFF, 2]);
        assert_ne!(cells[0], 0, "a pointer to the text");
    }

    #[test]
    fn spawn_natives_push_the_table_cells() {
        let host = host();
        // SAFETY: the fake host allows calls anywhere.
        let n = unsafe { Natives::in_tick(&host) };
        let mut ped = EntityRef { lo: 0x33, hi: 0x44 };

        REPLY.with(|r| *r.borrow_mut() = [0xFFFF_FF00, 0, 0, 0]);
        assert!(!n.does_entity_exist(ped), "only the low byte is the bool");
        REPLY.with(|r| *r.borrow_mut() = [1, 0, 0, 0]);
        assert!(n.does_entity_exist(ped));
        n.set_entity_as_mission_entity(ped, true, true);
        n.delete_ped(&mut ped);

        let calls = CALLS.with(|c| c.borrow().clone());
        let tail = &calls[calls.len() - 3..];
        assert_eq!(tail[0], (engine_hash("DOES_ENTITY_EXIST"), vec![0x33, 0x44]));
        assert_eq!(tail[1], (engine_hash("SET_ENTITY_AS_MISSION_ENTITY"), vec![0x33, 0x44, 1, 1]));
        assert_eq!(tail[2], (engine_hash("DELETE_PED"), vec![&raw mut ped as u64]), "one cell: the reference's address");

        n.set_entity_coords(ped, [1.0, 2.5, -3.0]);
        let calls = CALLS.with(|c| c.borrow().clone());
        let xy = (2.5f32.to_bits() as u64) << 32 | 1.0f32.to_bits() as u64;
        assert_eq!(
            calls.last().unwrap(),
            &(
                engine_hash("SET_ENTITY_COORDS"),
                vec![0x33, 0x44, xy, (-3.0f32).to_bits() as u64, 1, 0, 0, 0, (-1.0f32).to_bits() as u64]
            ),
            "nine cells, the first flag true"
        );
    }

    #[test]
    fn session_natives_push_the_cited_cells() {
        let host = host();
        // SAFETY: the fake host allows calls anywhere.
        let n = unsafe { Natives::in_tick(&host) };
        let e = EntityRef { lo: 5, hi: 6 };
        REPLY.with(|r| *r.borrow_mut() = [0xFFFF_FFFF_0000_00C8, 0, 0, 0]);
        assert_eq!(n.entity_health(e), 200, "an int in the low half");
        REPLY.with(|r| *r.borrow_mut() = [3.8f32.to_bits() as u64, 0, 0, 0]);
        assert_eq!(n.entity_heading(e), 3.8);
        n.entity_max_health(e);
        n.set_entity_health(e, 150);
        n.set_entity_heading(e, 1.5);
        n.set_clock_time(9, 30, 0);
        n.set_weather_type(0x614A_1F91);
        n.set_blocking_of_non_temporary_events(e, true);
        let calls = CALLS.with(|c| c.borrow().clone());
        let tail = &calls[calls.len() - 6..];
        assert_eq!(tail[0], (engine_hash("GET_ENTITY_MAX_HEALTH"), vec![5, 6, 0]));
        assert_eq!(tail[1], (engine_hash("SET_ENTITY_HEALTH"), vec![5, 6, 150, 0, 0, 0, 0]), "seven cells, null instigator");
        assert_eq!(tail[2], (engine_hash("SET_ENTITY_HEADING"), vec![5, 6, 1.5f32.to_bits() as u64]));
        assert_eq!(tail[3], (engine_hash("SET_CLOCK_TIME"), vec![9, 30, 0, 0]));
        assert_eq!(tail[4], (engine_hash("SET_WEATHER_TYPE"), vec![0x614A_1F91, 1, 1, 0, 0, 0, 1]));
        assert_eq!(tail[5], (engine_hash("SET_BLOCKING_OF_NON_TEMPORARY_EVENTS"), vec![5, 6, 1]));

        REPLY.with(|r| *r.borrow_mut() = [0x100, 0, 0, 0]);
        assert_eq!(n.ped_is("IS_PED_SHOOTING", e), Some(false), "only the low byte");
        REPLY.with(|r| *r.borrow_mut() = [1, 0, 0, 0]);
        assert_eq!(n.ped_is("IS_PED_JUMPING", e), Some(true));
        assert_eq!(n.ped_is("DELETE_PED", e), None, "only the listed getters");
        let calls = CALLS.with(|c| c.borrow().clone());
        assert_eq!(calls.last().unwrap(), &(engine_hash("IS_PED_JUMPING"), vec![5, 6]));
        for (_, bit) in ACTION_NATIVES {
            assert_eq!(bit & vicemp_protocol::state_flags::ACTIONS, bit);
        }
    }
}
