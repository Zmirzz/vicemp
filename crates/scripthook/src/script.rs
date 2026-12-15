//! Script fibers, owner ticks and `ped_create` (ScriptHook VI ABI 1.10-1.12).
//!
//! Source: ScriptHook VI `sdk/include/shvi/shvi.h` at commit
//! `013488cf5df54dd37fa4eea86fb6bb32750ad223`, and its `docs/SDK.md` ("Creating a ped (ABI 1.12)"):
//! - `script_register` runs a function as a script fiber on the game's script thread;
//!   `script_wait(ms)` yields it. Natives may be called in a fiber as in a tick.
//! - `script_owner_tick` (ABI 1.10): `SHVI_OK` when this tick follows a game script that may own
//!   entities; ped creation, `SET_ENTITY_AS_MISSION_ENTITY` and `DELETE_PED` need such a tick.
//!   Otherwise `SHVI_E_NOT_READY`: ask again on the following ticks ("it can take a second or two").
//! - `ped_create` (ABI 1.12): script fibers only; it waits for an owner tick itself, takes the full
//!   64-bit model key and a heading in radians, and returns the new ped's 16-byte reference. A
//!   timed-out request stays pinned on purpose.
//! - `script_object_pin` / `_unpin` (ABI 1.7) and `script_native_task` (ABI 1.9): an async native
//!   started from a script wrapper the host builds, with a closed Task type, and the returned task
//!   held by a strong handle so the request survives. [`Fiber::give_item`] gives an item (a weapon)
//!   exactly as ScriptHook VI's trainer does in `samples/trainer/trainer.hpp` (`GiveItem`, lines
//!   680-718) and `docs/TRAINER.md` §5 ("Single-weapon give (2026-12-06)").
//!
//! None of this has run under Vodka yet; ScriptHook VI's own records are from another layer
//! (RESEARCH.md §10).

use std::ffi::{CString, c_char, c_int, c_void};

use crate::{ApiPrefix, EntityRef, Host, HostError, Natives, SHVI_OK};

/// `shvi_api` from `native_exists` (ABI 1.5) through `ped_create` (ABI 1.12). Fields ViceMP does not
/// call are kept as plain words so the ones it does call sit at the header's offsets.
#[repr(C)]
pub struct ApiThrough112 {
    pub prefix: ApiPrefix,
    /// 1.6 `script_function_call`.
    _abi_1_6: usize,
    /// 1.7: a strong handle on a script object (`*pin` receives its id), and its release.
    pub script_object_pin: Option<unsafe extern "C" fn(object: u64, pin: *mut u64) -> c_int>,
    pub script_object_unpin: Option<unsafe extern "C" fn(pin: u64) -> c_int>,
    /// 1.8 `hud_subtitle_show`, `_clear`, `hud_help_show`, `_clear`; 1.9 `script_context_enter`,
    /// `_leave`.
    _abi_1_8_to_1_9: [usize; 6],
    /// 1.9: starts async native `native` (engine hash) from a script wrapper with the closed Task
    /// type `task_type`; `args` holds `argc` cells (1-15) without the type; `*task` receives the
    /// Task object, to pin before the tick ends.
    pub script_native_task:
        Option<unsafe extern "C" fn(native: u64, task_type: u64, args: *const u64, argc: u32, task: *mut u64) -> c_int>,
    /// 1.9 `script_task_is_completed`.
    _abi_1_9_rest: usize,
    /// 1.10
    pub script_owner_tick: Option<unsafe extern "C" fn() -> c_int>,
    /// 1.11: keeps keys (and pad navigation) from the game for this frame only.
    pub input_block: Option<unsafe extern "C" fn(flags: u32) -> c_int>,
    /// 1.11: a short message in a corner of the screen, UTF-8, any thread.
    pub notify: Option<unsafe extern "C" fn(utf8: *const c_char, duration_ms: i32) -> c_int>,
    /// 1.11 `texture_load`, `draw_image`.
    _abi_1_11_rest: [usize; 2],
    /// 1.12
    pub ped_create: Option<
        unsafe extern "C" fn(model: u64, x: f32, y: f32, z: f32, heading: f32, timeout_ms: u32, out: *mut EntityRef) -> c_int,
    >,
}

/// `SHVI_INPUT_BLOCK_KEYBOARD` (`shvi.h`, ABI 1.11).
pub const INPUT_BLOCK_KEYBOARD: u32 = 0x1;

/// The table size a host must report for `ped_create` to exist (`SHVI_API_HAS(api, ped_create)`).
pub const THROUGH_112_SIZE: usize = std::mem::offset_of!(ApiThrough112, ped_create) + std::mem::size_of::<usize>();

/// The ScriptHook VI calls a script fiber may make, checked present.
#[derive(Clone, Copy)]
pub struct ScriptApi {
    host: Host,
    api: &'static ApiThrough112,
}

impl Host {
    /// The fiber, owner-tick and ped-creation calls, if this host has them (ABI 1.12 or newer).
    pub fn script_api(&self) -> Result<ScriptApi, HostError> {
        let prefix = self.api();
        if (prefix.size as usize) < THROUGH_112_SIZE {
            return Err(HostError::TooOldFor { minor: prefix.abi_minor, needs: "1.12 (ped_create)" });
        }
        // SAFETY: the host's table holds at least THROUGH_112_SIZE bytes (checked above) and lives
        // for the process; `ApiThrough112` starts with `ApiPrefix`.
        let api = unsafe { &*(prefix as *const ApiPrefix as *const ApiThrough112) };
        for (name, present) in [
            ("script_register", api.prefix.script_register.is_some()),
            ("script_wait", api.prefix.script_wait.is_some()),
            ("script_owner_tick", api.script_owner_tick.is_some()),
            ("ped_create", api.ped_create.is_some()),
        ] {
            if !present {
                return Err(HostError::Missing(name));
            }
        }
        Ok(ScriptApi { host: *self, api })
    }
}

impl ScriptApi {
    pub fn host(&self) -> &Host {
        &self.host
    }

    /// Registers `f` as a script fiber of the module containing `module`.
    ///
    /// # Safety
    /// `module` is an address inside the calling plugin's image; `user` stays valid while `f` runs.
    pub unsafe fn script_register(&self, module: *mut c_void, f: crate::ScriptFn, user: *mut c_void) -> Result<(), c_int> {
        // SAFETY: checked present; arguments as the header documents them.
        let rc = unsafe { (self.api.prefix.script_register.expect("checked"))(module, f, user) };
        if rc == SHVI_OK { Ok(()) } else { Err(rc) }
    }
}

/// Calls valid only inside a script fiber the host runs.
pub struct Fiber<'a> {
    api: &'a ScriptApi,
}

impl<'a> Fiber<'a> {
    /// # Safety
    /// Only inside a ScriptHook VI script fiber (a function given to `script_register`), on the
    /// thread it runs on, while the value lives within that call.
    pub unsafe fn enter(api: &'a ScriptApi) -> Self {
        Self { api }
    }

    /// Yields to the game for at least `ms` (0: until the next tick).
    pub fn wait(&self, ms: u32) {
        // SAFETY: in a fiber (the caller of `enter`); checked present.
        unsafe { (self.api.api.prefix.script_wait.expect("checked"))(ms) }
    }

    /// Whether this tick follows a game script that may own entities.
    pub fn owner_tick(&self) -> c_int {
        // SAFETY: in a fiber; checked present.
        unsafe { (self.api.api.script_owner_tick.expect("checked"))() }
    }

    /// Natives, as in a tick.
    pub fn natives(&self) -> Natives<'a> {
        // SAFETY: a script fiber is a script callback, where the host allows natives (shvi.h).
        unsafe { Natives::in_tick(&self.api.host) }
    }

    /// `input_block(SHVI_INPUT_BLOCK_KEYBOARD)`: the game reads no keys this frame; the plugin's own
    /// keyboard callback still gets them. Call on every tick it should last. `Err` holds the host's
    /// status (`SHVI_E_UNSUPPORTED` where it cannot block); `None` when the host lacks the call.
    pub fn block_keyboard(&self) -> Option<Result<(), c_int>> {
        let f = self.api.api.input_block?;
        // SAFETY: in a fiber (a script callback); the flag is the header's SHVI_INPUT_BLOCK_KEYBOARD.
        let rc = unsafe { f(INPUT_BLOCK_KEYBOARD) };
        Some(if rc == SHVI_OK { Ok(()) } else { Err(rc) })
    }

    /// Whether the host has `input_block` (ABI 1.11).
    pub fn has_input_block(&self) -> bool {
        self.api.api.input_block.is_some()
    }

    /// Whether the host has `notify` (ABI 1.11).
    pub fn has_notify(&self) -> bool {
        self.api.api.notify.is_some()
    }

    /// `notify`: shows `text` in a corner of the screen for about `ms` (0: the host's default).
    /// `false` when the host lacks the call or refused it.
    pub fn notify(&self, text: &str, ms: i32) -> bool {
        let Some(f) = self.api.api.notify else { return false };
        let Ok(c) = CString::new(text.replace('\0', "")) else { return false };
        // SAFETY: `c` is a valid NUL-terminated string for the call; the host copies it.
        unsafe { f(c.as_ptr(), ms) == SHVI_OK }
    }

    /// Whether the host has what [`Fiber::give_item`] needs: `script_native_task` (ABI 1.9) and
    /// `script_object_pin` / `_unpin` (ABI 1.7).
    pub fn has_native_tasks(&self) -> bool {
        let a = self.api.api;
        a.script_native_task.is_some() && a.script_object_pin.is_some() && a.script_object_unpin.is_some()
    }

    /// Gives item `item` (a weapon's hash) to `ped` through `VI_GIVE_ITEM_TO_PED_ASYNC`, as
    /// ScriptHook VI's trainer does (`GiveItem`): the nine cells are the ped's two words, two empty
    /// cells, the item hash, the count mode and count (`count` 0 or 1: mode 2 with count -1, "what
    /// scripts pass"; more: mode 0, that many times the standard amount), the reason hash
    /// `0xE4DF46D5` in the high half, and the flag 1; the task type is [`GIVE_ITEM_TASK`]. The
    /// task is pinned at once (the native holds it weakly). Returns the pin: release it with
    /// [`Fiber::unpin`] after a few seconds (the trainer keeps it 5 s). `Err` holds the host's
    /// status. Whether the game took the item shows later (`HAS_PED_GOT_WEAPON`): the engine
    /// refuses some hashes at once.
    pub fn give_item(&self, ped: EntityRef, item: u32, count: u32) -> Result<u64, c_int> {
        if !self.has_native_tasks() {
            return Err(crate::SHVI_E_UNSUPPORTED);
        }
        let mut a = [0u64; 9];
        a[0] = ped.lo;
        a[1] = ped.hi;
        a[4] = item as u64;
        a[5] = if count <= 1 { 2 | (0xFFFF_FFFF << 32) } else { (count as u64) << 32 };
        a[6] = 0xE4DF_46D5 << 32;
        a[7] = 1;
        let mut task = 0u64;
        // SAFETY: in a fiber (a script callback); checked present; `a` holds the 9 cells passed and
        // `task` is a valid word to fill.
        let rc = unsafe {
            (self.api.api.script_native_task.expect("checked"))(
                crate::engine_hash("VI_GIVE_ITEM_TO_PED_ASYNC"),
                GIVE_ITEM_TASK,
                a.as_ptr(),
                a.len() as u32,
                &mut task,
            )
        };
        if rc != SHVI_OK {
            return Err(rc);
        }
        if task == 0 {
            return Err(crate::SHVI_E_FAILED);
        }
        let mut pin = 0u64;
        // SAFETY: in a fiber, before the tick ends; checked present; `pin` is a valid word to fill.
        let rc = unsafe { (self.api.api.script_object_pin.expect("checked"))(task, &mut pin) };
        if rc != SHVI_OK || pin == 0 {
            return Err(if rc == SHVI_OK { crate::SHVI_E_FAILED } else { rc });
        }
        Ok(pin)
    }

    /// Releases a pin from [`Fiber::give_item`].
    pub fn unpin(&self, pin: u64) {
        if let Some(f) = self.api.api.script_object_unpin {
            // SAFETY: in a fiber; `pin` came from `script_object_pin` and is released once.
            unsafe {
                f(pin);
            }
        }
    }

    /// `ped_create`: a ped of `model` at `pos` facing `heading` (radians). Waits in the fiber until
    /// the ped exists or the request fails; `timeout_ms` 0 is ScriptHook VI's default (10 s).
    pub fn ped_create(&self, model: u64, pos: [f32; 3], heading: f32, timeout_ms: u32) -> Result<EntityRef, c_int> {
        let mut out = EntityRef::default();
        // SAFETY: in a fiber; checked present; `out` is a valid 16-byte reference to fill.
        let rc =
            unsafe { (self.api.api.ped_create.expect("checked"))(model, pos[0], pos[1], pos[2], heading, timeout_ms, &mut out) };
        if rc == SHVI_OK { Ok(out) } else { Err(rc) }
    }
}

/// The closed Task type hash the game's own callers of `VI_GIVE_ITEM_TO_PED_ASYNC` pass (read from
/// `lib_C3607FD5`): ScriptHook VI `samples/trainer/trainer.hpp` `kGiveItemTask`, `docs/TRAINER.md` §5.
pub const GIVE_ITEM_TASK: u64 = 0x8DD8_5191_8FCD_CCA4;

/// A GTA VI model key: the low 64 bits of MurmurHash3 x64_128 (seed 0) of the lowercase model name
/// (`shvi.h`, `ped_create`). Not the 32-bit joaat, which the game refuses for creation.
pub fn model_key(name: &str) -> u64 {
    murmur3_x64_128_low(name.to_ascii_lowercase().as_bytes(), 0)
}

/// The low 64 bits (h1) of MurmurHash3_x64_128 (Austin Appleby's public-domain reference).
fn murmur3_x64_128_low(data: &[u8], seed: u64) -> u64 {
    const C1: u64 = 0x87c3_7b91_1142_53d5;
    const C2: u64 = 0x4cf5_ad43_2745_937f;
    fn fmix(mut k: u64) -> u64 {
        k ^= k >> 33;
        k = k.wrapping_mul(0xff51_afd7_ed55_8ccd);
        k ^= k >> 33;
        k = k.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        k ^ (k >> 33)
    }
    let (mut h1, mut h2) = (seed, seed);
    let blocks = data.chunks_exact(16);
    let tail = blocks.remainder();
    for b in blocks {
        let k1 = u64::from_le_bytes(b[..8].try_into().expect("8 bytes"));
        let k2 = u64::from_le_bytes(b[8..].try_into().expect("8 bytes"));
        h1 ^= k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
        h1 = h1.rotate_left(27).wrapping_add(h2).wrapping_mul(5).wrapping_add(0x52dc_e729);
        h2 ^= k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
        h2 = h2.rotate_left(31).wrapping_add(h1).wrapping_mul(5).wrapping_add(0x3849_5ab5);
    }
    let (mut k1, mut k2) = (0u64, 0u64);
    for (i, &byte) in tail.iter().enumerate() {
        if i < 8 {
            k1 |= (byte as u64) << (8 * i);
        } else {
            k2 |= (byte as u64) << (8 * (i - 8));
        }
    }
    if tail.len() > 8 {
        h2 ^= k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
    }
    if !tail.is_empty() {
        h1 ^= k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
    }
    let len = data.len() as u64;
    h1 ^= len;
    h2 ^= len;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    h1 = fmix(h1);
    h2 = fmix(h2);
    h1.wrapping_add(h2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_keys_match_the_cited_values() {
        // ScriptHook VI docs/TRAINER.md: "cs_mandy (0x95460BFDB3907738)"; the player's model key is
        // 0x6B13B6B43F959856, `player_story000_00` in its name table; cs_vicki is 0x63073D1EE4A0783A.
        assert_eq!(model_key("cs_mandy"), 0x9546_0BFD_B390_7738);
        assert_eq!(model_key("CS_MANDY"), 0x9546_0BFD_B390_7738, "names are lowercased");
        assert_eq!(model_key("player_story000_00"), 0x6B13_B6B4_3F95_9856);
        assert_eq!(model_key("cs_vicki"), 0x6307_3D1E_E4A0_783A);
    }

    #[test]
    fn murmur_matches_the_reference_for_empty_input() {
        // MurmurHash3_x64_128("", seed 0) is all zero.
        assert_eq!(murmur3_x64_128_low(b"", 0), 0);
    }

    #[test]
    fn layout_matches_the_header() {
        // shvi.h: native_exists (1.5) at 152, then 11 pointers (1.6-1.9), script_owner_tick (1.10),
        // 4 pointers (1.11), ped_create (1.12).
        assert_eq!(std::mem::offset_of!(ApiThrough112, script_owner_tick), 248);
        // 1.6 script_function_call at 160, 1.7 pin and unpin, 4 HUD calls (1.8), 2 context calls
        // and then script_native_task (1.9).
        assert_eq!(std::mem::offset_of!(ApiThrough112, script_object_pin), 168);
        assert_eq!(std::mem::offset_of!(ApiThrough112, script_object_unpin), 176);
        assert_eq!(std::mem::offset_of!(ApiThrough112, script_native_task), 232);
        assert_eq!(std::mem::offset_of!(ApiThrough112, ped_create), 288);
        assert_eq!(std::mem::offset_of!(ApiThrough112, input_block), 256, "first of 1.11");
        assert_eq!(std::mem::offset_of!(ApiThrough112, notify), 264);
        assert_eq!(THROUGH_112_SIZE, 296);
        assert_eq!(std::mem::size_of::<EntityRef>(), 16);
    }
}
