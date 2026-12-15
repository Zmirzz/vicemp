//! The ScriptHook VI plugin ABI, as far as ViceMP uses it, and the checks ViceMP makes before
//! using it.
//!
//! Source: ScriptHook VI `sdk/include/shvi/shvi.h` at commit
//! `013488cf5df54dd37fa4eea86fb6bb32750ad223` (ABI 1.14, GPL-3.0-or-later). The host hands a
//! plugin a `const shvi_api*` in `shvi_plugin_load`. The table is append-only: a field never
//! moves, `size` says which fields exist, and a different `abi_major` is incompatible. ViceMP
//! declares only the prefix it needs, up to `native_exists` (ABI 1.5), so it also runs on any
//! newer 1.x host.
//!
//! [`script`] reads further fields, through `ped_create` (ABI 1.12), only when the host's `size`
//! covers them.
//!
//! Threading (same header): a tick callback runs on the game's script thread, before the script
//! fibers; natives may be called there and nowhere else. ScriptHook VI picks one worker thread
//! and moves to another when that one goes quiet (RESEARCH.md §9), so a callback must not assume
//! a fixed thread id, and it is not called exactly once per frame.

use std::ffi::{CString, c_char, c_int, c_void};
use std::sync::atomic::{AtomicU32, Ordering};

pub mod natives;
pub mod sample;
pub mod script;
pub mod ticks;

pub use natives::{
    ACTION_NATIVES, EntityRef, Natives, PLAYER_READ_NATIVES, SESSION_NATIVES, SESSION_OPTIONAL_NATIVES, SPAWN_PED_NATIVES,
    WEAPON_NATIVES, engine_hash,
};
pub use sample::{PlayerReading, PlayerSample, PlayerSlot};
pub use script::{Fiber, GIVE_ITEM_TASK, ScriptApi, model_key};
pub use ticks::{TickCounter, TickReport, TickSnapshot};

/// `SHVI_ABI_MAJOR` this binding speaks.
pub const ABI_MAJOR: u16 = 1;

/// `SHVI_*` status codes (`shvi.h`).
pub const SHVI_OK: c_int = 0;
pub const SHVI_E_INVALID_ARG: c_int = -1;
pub const SHVI_E_NOT_READY: c_int = -2;
pub const SHVI_E_BLOCKED: c_int = -3;
pub const SHVI_E_UNSUPPORTED: c_int = -4;
pub const SHVI_E_ABI_MISMATCH: c_int = -5;
pub const SHVI_E_FAILED: c_int = -6;

pub type ScriptFn = unsafe extern "C" fn(user: *mut c_void);
pub type KeyboardFn = unsafe extern "C" fn(vk: u32, is_down: c_int, user: *mut c_void);
pub type TickFn = unsafe extern "C" fn(user: *mut c_void);

/// The first fields of `shvi_api`, in order, through ABI 1.5. Never construct one to hand to a
/// host; it is only read through a pointer the host gave, after its `size` was checked.
#[repr(C)]
pub struct ApiPrefix {
    pub size: u32,
    pub abi_major: u16,
    pub abi_minor: u16,
    // ABI 1.0
    pub log: Option<unsafe extern "C" fn(message: *const c_char)>,
    pub game_name: Option<unsafe extern "C" fn() -> *const c_char>,
    pub game_build: Option<unsafe extern "C" fn() -> u32>,
    pub is_blocked: Option<unsafe extern "C" fn() -> c_int>,
    pub script_register: Option<unsafe extern "C" fn(module: *mut c_void, f: ScriptFn, user: *mut c_void) -> c_int>,
    pub module_unregister: Option<unsafe extern "C" fn(module: *mut c_void)>,
    pub script_wait: Option<unsafe extern "C" fn(ms: u32)>,
    pub native_init: Option<unsafe extern "C" fn(hash: u64)>,
    pub native_push64: Option<unsafe extern "C" fn(value: u64)>,
    pub native_call: Option<unsafe extern "C" fn() -> *mut u64>,
    pub global_ptr: Option<unsafe extern "C" fn(index: i32) -> *mut u64>,
    pub keyboard_register: Option<unsafe extern "C" fn(f: KeyboardFn, user: *mut c_void) -> c_int>,
    // ABI 1.1
    pub tick_register: Option<unsafe extern "C" fn(module: *mut c_void, f: TickFn, user: *mut c_void) -> c_int>,
    // ABI 1.2-1.4: declared for their positions only, never called.
    pub world_get_all: Option<unsafe extern "C" fn()>,
    pub entity_ptr: Option<unsafe extern "C" fn()>,
    pub static_ptr: Option<unsafe extern "C" fn()>,
    pub present_register: Option<unsafe extern "C" fn()>,
    pub present_unregister: Option<unsafe extern "C" fn()>,
    // ABI 1.5
    pub native_exists: Option<unsafe extern "C" fn(hash: u64) -> c_int>,
}

/// The header every table version starts with.
#[repr(C)]
#[derive(Clone, Copy)]
struct Header {
    size: u32,
    abi_major: u16,
    abi_minor: u16,
}

/// The table size a host must report for every field of [`ApiPrefix`] to exist
/// (`SHVI_API_HAS(api, native_exists)`).
pub const PREFIX_SIZE: usize = std::mem::offset_of!(ApiPrefix, native_exists) + std::mem::size_of::<usize>();

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostError {
    /// `shvi_plugin_load` got a null table.
    Null,
    /// The host speaks another ABI major.
    AbiMajor { host: u16 },
    /// The host is older than ABI 1.5 (no `native_exists`).
    TooOld { size: u32, minor: u16 },
    /// The host is too old for one feature (the rest still works).
    TooOldFor { minor: u16, needs: &'static str },
    /// A field the binding needs is null.
    Missing(&'static str),
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HostError::Null => write!(f, "ScriptHook VI passed no API table"),
            HostError::AbiMajor { host } => write!(f, "ScriptHook VI ABI {host}.x, ViceMP needs {ABI_MAJOR}.x"),
            HostError::TooOld { size, minor } => {
                write!(f, "ScriptHook VI ABI 1.{minor} (table {size} bytes) is too old; ViceMP needs 1.5 or newer")
            }
            HostError::TooOldFor { minor, needs } => write!(f, "ScriptHook VI ABI 1.{minor} is too old; this needs {needs}"),
            HostError::Missing(name) => write!(f, "ScriptHook VI table has no {name}"),
        }
    }
}

impl std::error::Error for HostError {}

/// What a host status code means.
pub fn status_text(code: c_int) -> &'static str {
    match code {
        SHVI_OK => "ok",
        SHVI_E_INVALID_ARG => "invalid argument",
        SHVI_E_NOT_READY => "not ready",
        SHVI_E_BLOCKED => "blocked (online guard latched)",
        SHVI_E_UNSUPPORTED => "unsupported",
        SHVI_E_ABI_MISMATCH => "ABI mismatch",
        SHVI_E_FAILED => "failed",
        _ => "unknown status",
    }
}

/// A checked ScriptHook VI host table.
#[derive(Clone, Copy)]
pub struct Host {
    api: &'static ApiPrefix,
}

// SAFETY: the table is the host's, immutable for the life of the process; its functions are
// documented as callable from the threads each one names, which callers keep to.
unsafe impl Send for Host {}
unsafe impl Sync for Host {}

impl Host {
    /// Checks the table the host passed to `shvi_plugin_load`.
    ///
    /// # Safety
    /// `api` is null or the pointer the host passed, valid for the rest of the process.
    pub unsafe fn from_raw(api: *const ApiPrefix) -> Result<Host, HostError> {
        if api.is_null() {
            return Err(HostError::Null);
        }
        // SAFETY: the caller's contract; every version starts with the header.
        let header = unsafe { (api as *const Header).read() };
        if header.abi_major != ABI_MAJOR {
            return Err(HostError::AbiMajor { host: header.abi_major });
        }
        if (header.size as usize) < PREFIX_SIZE {
            return Err(HostError::TooOld { size: header.size, minor: header.abi_minor });
        }
        // SAFETY: the table holds at least the whole prefix (checked above).
        let api = unsafe { &*api };
        for (name, present) in [
            ("log", api.log.is_some()),
            ("game_build", api.game_build.is_some()),
            ("is_blocked", api.is_blocked.is_some()),
            ("tick_register", api.tick_register.is_some()),
            ("native_init", api.native_init.is_some()),
            ("native_push64", api.native_push64.is_some()),
            ("native_call", api.native_call.is_some()),
            ("native_exists", api.native_exists.is_some()),
        ] {
            if !present {
                return Err(HostError::Missing(name));
            }
        }
        // SAFETY: the table outlives the plugin (the caller's contract).
        Ok(Host { api: unsafe { &*(api as *const ApiPrefix) } })
    }

    /// Whether the running build's native table binds `name` (any thread).
    pub fn native_exists(&self, name: &str) -> bool {
        // SAFETY: checked present; documented as callable from any thread.
        unsafe { (self.api.native_exists.expect("checked"))(engine_hash(name)) != 0 }
    }

    /// Registers `f` for key events from the game window: `(virtual key, 1 down / 0 up)`, key
    /// repeat as more downs, on the window's thread (`shvi.h`: "Don't call natives from it").
    ///
    /// # Safety
    /// `f` must not call natives and must be safe to run on another thread; `user` stays valid for
    /// the plugin's life.
    pub unsafe fn keyboard_register(&self, f: KeyboardFn, user: *mut c_void) -> Result<(), c_int> {
        let Some(register) = self.api.keyboard_register else { return Err(SHVI_E_UNSUPPORTED) };
        // SAFETY: the caller's contract; arguments as the header documents them.
        let rc = unsafe { register(f, user) };
        if rc == SHVI_OK { Ok(()) } else { Err(rc) }
    }

    pub(crate) fn api(&self) -> &'static ApiPrefix {
        self.api
    }

    pub fn abi(&self) -> (u16, u16) {
        (self.api.abi_major, self.api.abi_minor)
    }

    /// The game build the host's profile reports: the title's PE `TimeDateStamp` on GTA VI
    /// (ScriptHook VI `src/games/gta6/gta6_profile.cpp` `build_ = TimeDateStamp`), 0 if none.
    pub fn game_build(&self) -> u32 {
        // SAFETY: checked present; callable from any thread (it reads the profile).
        unsafe { (self.api.game_build.expect("checked"))() }
    }

    /// Whether the host's online guard has latched (it then refuses natives for good).
    pub fn is_blocked(&self) -> bool {
        // SAFETY: checked present.
        unsafe { (self.api.is_blocked.expect("checked"))() != 0 }
    }

    /// One line in the host's log (VISE: `vise.log`). Interior NULs are replaced.
    pub fn log(&self, msg: &str) {
        let line = CString::new(msg.replace('\0', " ")).unwrap_or_default();
        // SAFETY: checked present; a NUL-terminated string valid during the call.
        unsafe { (self.api.log.expect("checked"))(line.as_ptr()) }
    }

    /// Registers `f` as a tick callback owned by the module containing `module` (any address in
    /// the plugin's own image; the host maps it with `GetModuleHandleEx`).
    ///
    /// # Safety
    /// `module` is an address inside the calling plugin's image, and `user` stays valid for as
    /// long as `f` may be called with it.
    pub unsafe fn tick_register(&self, module: *mut c_void, f: TickFn, user: *mut c_void) -> Result<(), c_int> {
        // SAFETY: checked present; arguments as the header documents them.
        let rc = unsafe { (self.api.tick_register.expect("checked"))(module, f, user) };
        if rc == SHVI_OK { Ok(()) } else { Err(rc) }
    }
}

/// Whether ViceMP supports the build a host reports (one of `vicemp_game_api::builds`, by PE
/// timestamp).
pub fn supported_build(host_build: u32) -> Option<&'static vicemp_game_api::builds::GameBuild> {
    vicemp_game_api::builds::KNOWN_BUILDS.iter().find(|b| b.pe_timestamp == host_build)
}

/// State a plugin shares between its load call, its tick and its own threads.
#[derive(Default)]
pub struct Shared {
    /// 0 none, 1 tick registered, 2 load refused.
    pub state: AtomicU32,
    pub ticks: TickCounter,
}

impl Shared {
    pub const NONE: u32 = 0;
    pub const TICKING: u32 = 1;
    pub const REFUSED: u32 = 2;

    pub const fn new() -> Self {
        Self { state: AtomicU32::new(0), ticks: TickCounter::new() }
    }

    pub fn state(&self) -> u32 {
        self.state.load(Ordering::Acquire)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU64;

    static LOGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static REGISTERED: AtomicU64 = AtomicU64::new(0);

    unsafe extern "C" fn fake_log(m: *const c_char) {
        // SAFETY: the binding passes a valid C string.
        let s = unsafe { std::ffi::CStr::from_ptr(m) }.to_string_lossy().into_owned();
        LOGGED.lock().unwrap().push(s);
    }
    unsafe extern "C" fn fake_build() -> u32 {
        0x6AF7_83D4
    }
    unsafe extern "C" fn fake_blocked() -> c_int {
        0
    }
    unsafe extern "C" fn fake_tick_register(_: *mut c_void, _: TickFn, _: *mut c_void) -> c_int {
        REGISTERED.fetch_add(1, Ordering::SeqCst);
        SHVI_OK
    }
    unsafe extern "C" fn a_tick(_: *mut c_void) {}
    unsafe extern "C" fn fake_exists(hash: u64) -> c_int {
        (hash == engine_hash("PLAYER_PED_ID")) as c_int
    }
    unsafe extern "C" fn fake_init(_: u64) {}
    unsafe extern "C" fn fake_push(_: u64) {}
    unsafe extern "C" fn fake_call() -> *mut u64 {
        static mut SLOTS: [u64; 4] = [0; 4];
        &raw mut SLOTS as *mut u64
    }

    pub(crate) fn table() -> ApiPrefix {
        ApiPrefix {
            size: PREFIX_SIZE as u32,
            abi_major: 1,
            abi_minor: 5,
            log: Some(fake_log),
            game_name: None,
            game_build: Some(fake_build),
            is_blocked: Some(fake_blocked),
            script_register: None,
            module_unregister: None,
            script_wait: None,
            global_ptr: None,
            keyboard_register: None,
            tick_register: Some(fake_tick_register),
            world_get_all: None,
            entity_ptr: None,
            static_ptr: None,
            present_register: None,
            present_unregister: None,
            native_exists: Some(fake_exists),
            native_init: Some(fake_init),
            native_push64: Some(fake_push),
            native_call: Some(fake_call),
        }
    }

    fn leak(t: ApiPrefix) -> *const ApiPrefix {
        Box::leak(Box::new(t))
    }

    #[test]
    fn layout_matches_the_header() {
        // shvi.h: u32 size, u16 abi_major, u16 abi_minor, then 13 pointers through tick_register.
        assert_eq!(std::mem::offset_of!(ApiPrefix, log), 8);
        assert_eq!(std::mem::offset_of!(ApiPrefix, game_build), 24);
        assert_eq!(std::mem::offset_of!(ApiPrefix, keyboard_register), 96);
        assert_eq!(std::mem::offset_of!(ApiPrefix, tick_register), 104);
        // then world_get_all, entity_ptr (1.2), static_ptr (1.3), present_register and
        // present_unregister (1.4), native_exists (1.5).
        assert_eq!(std::mem::offset_of!(ApiPrefix, native_exists), 152);
        assert_eq!(PREFIX_SIZE, 160);
        assert_eq!(std::mem::size_of::<ApiPrefix>(), 160);
    }

    #[test]
    fn accepts_a_1_5_or_newer_host_and_calls_through() {
        // SAFETY: a leaked table valid for the process.
        let host = unsafe { Host::from_raw(leak(table())) }.unwrap();
        assert_eq!(host.abi(), (1, 5));
        assert!(host.native_exists("player_ped_id"), "names are hashed case-folded");
        assert!(!host.native_exists("GET_ENTITY_COORDS"));
        assert_eq!(host.game_build(), 0x6AF7_83D4);
        assert!(!host.is_blocked());
        host.log("hello\0world");
        assert_eq!(LOGGED.lock().unwrap().last().unwrap(), "hello world");
        // SAFETY: the fake host ignores both pointers.
        assert_eq!(unsafe { host.tick_register(std::ptr::null_mut(), a_tick, std::ptr::null_mut()) }, Ok(()));
        assert_eq!(REGISTERED.load(Ordering::SeqCst), 1);

        let mut newer = table();
        newer.abi_minor = 14;
        newer.size = 400; // a newer host has a longer table
        // SAFETY: as above.
        assert!(unsafe { Host::from_raw(leak(newer)) }.is_ok());
    }

    #[test]
    fn refuses_what_it_cannot_use() {
        // SAFETY: null is allowed by the contract; the others are leaked tables.
        unsafe {
            assert_eq!(Host::from_raw(std::ptr::null()).err(), Some(HostError::Null));
            let mut t = table();
            t.abi_major = 2;
            assert_eq!(Host::from_raw(leak(t)).err(), Some(HostError::AbiMajor { host: 2 }));
            let mut t = table();
            t.abi_minor = 4;
            t.size = 152; // a 1.4 table ends before native_exists
            assert_eq!(Host::from_raw(leak(t)).err(), Some(HostError::TooOld { size: 152, minor: 4 }));
            let mut t = table();
            t.tick_register = None;
            assert_eq!(Host::from_raw(leak(t)).err(), Some(HostError::Missing("tick_register")));
        }
    }

    #[test]
    fn only_known_builds_are_supported() {
        assert_eq!(supported_build(1_794_606_036).map(|b| b.label), Some("Xbox Series 1.0.2.1"));
        assert!(supported_build(0).is_none());
        assert!(supported_build(1_794_606_037).is_none());
    }

    #[test]
    fn status_codes_have_text() {
        assert_eq!(status_text(SHVI_E_BLOCKED), "blocked (online guard latched)");
        assert_eq!(status_text(42), "unknown status");
    }
}
