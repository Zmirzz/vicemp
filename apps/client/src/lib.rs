//! `vicemp.dll`: the ViceMP client plugin.
//!
//! It is loaded as a ScriptHook VI–ABI plugin by VISE (`vise\plugins\vicemp.asi`, ARCHITECTURE.md D10),
//! or, without VISE, by Vodka from its `mods` folder.
//!
//! **Current scope (Phase 2 step 3).** The plugin loads, writes `vicemp.log` beside itself, waits
//! for the title image, identifies the game build through `vicemp-vodka-adapter` and logs the
//! adapter's capabilities. Under ScriptHook VI it also registers a tick callback that **only
//! counts** ([`vicemp_scripthook::TickCounter`]) and logs the tick rate from its own thread. It
//! installs **no hooks of its own** and writes **no game memory**. It calls natives only in the
//! opt-in experiment `VICEMP_EXPERIMENT=read-player` (`vodka-test.cmd -ReadPlayer`): read-only
//! `PLAYER_PED_ID`, `GET_ENTITY_COORDS` and `GET_ENTITY_ROTATION`, logged raw; and in
//! `VICEMP_EXPERIMENT=spawn-ped` (`-SpawnPed`, [`spawn`]): one ped created, watched and deleted
//! from a ScriptHook VI script fiber. Joining a
//! server is not started: no game operation is verified yet (COMPATIBILITY.md). Multiplayer also
//! requires a test data folder ([`save_isolation`]), so testing never touches the player's own
//! saves.
//!
//! Both loaders call `LoadLibrary`, so `DllMain` runs under the loader lock: it only starts a
//! thread.

pub mod chat;
#[cfg(any(windows, test))]
mod client_script;
pub mod known_servers;
pub mod log;
pub mod probe;
pub mod scoreboard;
pub mod session;
pub mod spawn;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use vicemp_game_api::GameApi;
use vicemp_scripthook::{PlayerSlot, Shared, TickSnapshot};
use vicemp_vodka_adapter::{DetectError, VodkaAdapter};

/// State shared with the ScriptHook VI entry points (`shvi_plugin_load` and the tick).
pub static SHVI: Shared = Shared::new();

/// Set when the session experiment's fiber is registered; the plugin thread then opens the link.
pub static SESSION_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How long the plugin thread waits for ScriptHook VI to call `shvi_plugin_load`. ScriptHook VI
/// calls it right after `LoadLibrary` returns; Vodka never does.
pub const SHVI_LOAD_WAIT: Duration = Duration::from_secs(5);

/// How often the tick rate is logged.
pub const TICK_REPORT_EVERY: Duration = Duration::from_secs(10);

/// The player read experiment: what the tick last read.
pub static PLAYER: PlayerSlot = PlayerSlot::new();

/// The experiment starts reading only after this many ticks, so the tick itself is seen working
/// first (a faulting native gets the whole callback dropped by ScriptHook VI's guard).
pub const READ_PLAYER_AFTER_TICKS: u64 = 600;
/// Then it reads once every this many ticks.
pub const READ_PLAYER_EVERY_TICKS: u64 = 30;

/// Whether `VICEMP_EXPERIMENT` (comma-separated) asks for `name`.
pub fn experiment(value: Option<&str>, name: &str) -> bool {
    value.is_some_and(|v| v.split(',').any(|e| e.trim().eq_ignore_ascii_case(name)))
}

/// How long to wait for the title image before giving up.
pub const IMAGE_WAIT: Duration = Duration::from_secs(600);

/// The file `scripts/vodka-test.cmd` puts in the test data folder it creates.
pub const TEST_DATA_MARKER: &str = "vicemp-test-data.txt";

/// Whether this run keeps its game saves apart from the player's own.
///
/// Vodka keeps saves under its data folder, `<data>\<title id>\saves` (Vodka
/// `apps/larp/src/run.rs:69`, `crates/larp-hle/src/runtime.rs:120`), and takes the data folder from
/// `LARP_DATA_DIR`, else `data\` beside `vodka.exe` or `%LOCALAPPDATA%\larp\data`
/// (`crates/larp-core/src/config.rs`). A run is isolated only when `LARP_DATA_DIR` names a folder
/// holding [`TEST_DATA_MARKER`], i.e. one made for testing. Any multiplayer session requires this
/// (ROADMAP Phase 2), so testing can never write to the player's own saves.
pub fn save_isolation(larp_data_dir: Option<&Path>) -> Result<PathBuf, String> {
    let Some(dir) = larp_data_dir.filter(|d| !d.as_os_str().is_empty()) else {
        return Err("LARP_DATA_DIR is not set, so the game uses your normal saves".into());
    };
    if dir.join(TEST_DATA_MARKER).is_file() {
        Ok(dir.to_path_buf())
    } else {
        Err(format!("LARP_DATA_DIR {} has no {TEST_DATA_MARKER}; it may hold your normal saves", dir.display()))
    }
}

/// The plugin's main thread. Separate from `DllMain` so it can be exercised in tests.
pub fn plugin_main(log: &log::Log) {
    log.line(&format!("ViceMP client {} loaded", env!("CARGO_PKG_VERSION")));
    let data_dir = std::env::var_os("LARP_DATA_DIR").map(PathBuf::from);
    let isolated = match save_isolation(data_dir.as_deref()) {
        Ok(dir) => {
            log.line(&format!("saves isolated: test data folder {}", dir.display()));
            Some(dir)
        }
        Err(why) => {
            log.line(&format!("saves NOT isolated ({why}); multiplayer stays off. Use scripts\\vodka-test.cmd"));
            None
        }
    };
    let start = Instant::now();
    let adapter = loop {
        match VodkaAdapter::detect() {
            Ok(a) => break a,
            Err(DetectError::ImageNotMapped) if start.elapsed() < IMAGE_WAIT => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => {
                log.line(&format!("off: {e}"));
                return;
            }
        }
    };
    let image = adapter.image();
    log.line(&format!(
        "title image {} at {:#x}, host {}, after {} ms",
        image.module_name,
        image.base,
        adapter.host_exe(),
        start.elapsed().as_millis()
    ));
    match adapter.build() {
        Ok(b) => log.line(&format!("game build: {} (PE timestamp {:#x}, size {:#x})", b.label, b.pe_timestamp, b.size_of_image)),
        Err(e) => log.line(&format!("game build: {e}")),
    }
    let caps: Vec<String> = adapter.capabilities().iter().map(|c| format!("{c:?}")).collect();
    log.line(&format!("game adapter capabilities: {}", caps.join(", ")));
    let Some(isolated) = isolated else {
        log.line("multiplayer session not started: saves are not isolated");
        return;
    };
    if let Some(server) = std::env::var("VICEMP_PROBE").ok().filter(|s| !s.trim().is_empty()) {
        run_probe(log, server.trim(), &image.module_name);
    }
    let waited = Instant::now();
    while SHVI.state() == Shared::NONE && waited.elapsed() < SHVI_LOAD_WAIT {
        std::thread::sleep(Duration::from_millis(20));
    }
    match SHVI.state() {
        Shared::TICKING => {
            log.line("game-thread tick: ScriptHook VI tick registered (game calls only in the experiments below)");
            match spawn::stage() {
                spawn::Stage::Off => {}
                s => log.line(&format!("experiment spawn-ped: {}", s.text())),
            }
            if !SESSION_READY.load(std::sync::atomic::Ordering::Acquire) {
                log.line("multiplayer session not started: only the opt-in session experiment joins one (see COMPATIBILITY.md)");
            }
            let reading = shvi_entry_state::read_player();
            if let Some(why) = shvi_entry_state::read_player_note() {
                log.line(why);
            }
            std::thread::scope(|s| {
                if SESSION_READY.load(std::sync::atomic::Ordering::Acquire) {
                    start_session_link(log, s, &image.module_name, &isolated);
                }
                watch_ticks(log, &SHVI, TICK_REPORT_EVERY, None, reading.then_some(&PLAYER));
            });
        }
        Shared::REFUSED => {
            log.line("game-thread tick: off (ViceMP refused the script host's load call; vise.log has the reason)")
        }
        _ => {
            log.line("game-thread tick: off (not loaded by VISE)");
            log.line("multiplayer session not started: no game-thread tick");
        }
    }
}

/// Logs when the first tick arrives, then the tick rate every `every`. Runs on the plugin's own
/// thread, never the game's: the tick only counts. `reports` limits the number of rate lines
/// (for tests); `None` runs for the life of the process.
pub fn watch_ticks(log: &log::Log, shared: &Shared, every: Duration, reports: Option<usize>, player: Option<&PlayerSlot>) {
    let start = Instant::now();
    while shared.ticks.snapshot().count == 0 {
        std::thread::sleep(Duration::from_millis(20));
    }
    let first = shared.ticks.snapshot();
    log.line(&format!(
        "first tick {:.1} s after registering, on thread {} (no tick runs before a save is loaded)",
        start.elapsed().as_secs_f64(),
        first.thread
    ));
    let mut last: TickSnapshot = first;
    let mut at = Instant::now();
    let mut done = 0;
    let mut spawn_seen = spawn::stage();
    while reports.is_none_or(|n| done < n) {
        std::thread::sleep(every);
        let now = shared.ticks.snapshot();
        let report = now.since(&last, at.elapsed());
        log.line(&format!("ticks: {report} (total {})", now.count));
        let s = spawn::stage();
        if s != spawn_seen {
            log.line(&format!("experiment spawn-ped: {} (details in vise.log)", s.text()));
            spawn_seen = s;
        }
        if let Some(slot) = player {
            let r = slot.read();
            match r.sample {
                Some(s) => log.line(&format!(
                    "player: pos ({:.2}, {:.2}, {:.2}) rotation ({:.2}, {:.2}, {:.2}) raw; reads {}, no player {}",
                    s.pos[0], s.pos[1], s.pos[2], s.rot[0], s.rot[1], s.rot[2], r.reads, r.misses
                )),
                None => log.line(&format!("player: no sample yet; no player {}", r.misses)),
            }
        }
        last = now;
        at = Instant::now();
        done += 1;
    }
}

/// The server key a session must see: `VICEMP_SERVER_KEY` when the player pinned one, else the one
/// remembered for `server` in the portable folder's `known_servers.txt`. Also returns where a new
/// key is remembered (`None`: not remembered, with the reason logged).
fn expected_server_key(log: &log::Log, server: &str, isolated: &Path) -> Result<(Option<[u8; 32]>, Option<PathBuf>), String> {
    let portable = std::env::var_os("VICEMP_PORTABLE").map(PathBuf::from);
    let known = match known_servers::path(portable.as_deref(), isolated) {
        Ok(p) => Some(p),
        Err(why) => {
            log.line(&format!("session: server keys are not remembered ({why})"));
            None
        }
    };
    if let Some(pin) = std::env::var("VICEMP_SERVER_KEY").ok().filter(|v| !v.trim().is_empty()) {
        let key = vicemp_secure::parse_key_hex(&pin).ok_or("VICEMP_SERVER_KEY is not 64 hex digits")?;
        log.line(&format!("session: server key pinned: {}", vicemp_secure::key_hex(&key)));
        return Ok((Some(key), None));
    }
    let Some(file) = known else { return Ok((None, None)) };
    match known_servers::read(&file, server)? {
        Some(key) => {
            log.line(&format!("session: server key remembered from {}: {}", file.display(), vicemp_secure::key_hex(&key)));
            Ok((Some(key), None))
        }
        None => {
            log.line(&format!("session: {server} is new; its key will be trusted and remembered in {}", file.display()));
            Ok((None, Some(file)))
        }
    }
}

/// The session experiment: opens the socket for `VICEMP_SERVER`, hands the fiber its link and runs
/// the network thread (never the game's).
fn start_session_link<'s>(log: &'s log::Log, s: &'s std::thread::Scope<'s, '_>, image_name: &str, isolated: &Path) {
    let Some(server) = std::env::var("VICEMP_SERVER").ok().filter(|v| !v.trim().is_empty()) else {
        log.line("session: off, VICEMP_SERVER is not set (vodka-test.cmd -Server host:port)");
        return;
    };
    let server = server.trim().to_string();
    let (addr, sock) = match session::open(&server) {
        Ok(v) => v,
        Err(e) => {
            log.line(&format!("session: off, {e}"));
            return;
        }
    };
    let (server_key, remember_in) = match expected_server_key(log, &server, isolated) {
        Ok(v) => v,
        Err(e) => {
            log.line(&format!("session: off, {e}"));
            return;
        }
    };
    let name = std::env::var("VICEMP_NAME")
        .ok()
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| format!("player-{}", std::process::id() % 10_000));
    let mut cfg = vicemp_client_core::ClientConfig::new(&name);
    cfg.password = std::env::var("VICEMP_SESSION_PASSWORD").unwrap_or_default();
    cfg.game_build = vicemp_vodka_adapter::pe::parse_image_name(image_name)
        .and_then(|hex| vicemp_protocol::parse_build_id(&hex))
        .unwrap_or([0; 8]);
    let (to_net, outbound) = std::sync::mpsc::channel();
    let (inbound, from_net) = std::sync::mpsc::channel();
    #[cfg(windows)]
    let (script_samples, script_worker) = if std::env::var("VICEMP_CLIENT_SCRIPTS").as_deref() == Ok("1") {
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        (Some(sender), Some(receiver))
    } else {
        (None, None)
    };
    let link = session::Link {
        to_net,
        from_net: std::sync::Mutex::new(from_net),
        #[cfg(windows)]
        script_samples: std::sync::Mutex::new(script_samples),
        cfg,
        server: addr,
        server_key,
    };
    if session::LINK.set(link).is_err() {
        return;
    }
    #[cfg(windows)]
    if let Some(worker) = script_worker {
        let portable = std::env::var_os("VICEMP_PORTABLE").map(PathBuf::from);
        let isolated = isolated.to_path_buf();
        s.spawn(move || client_script::run(portable.as_deref(), &isolated, worker, &|l| log.line(l)));
    }
    log.line(&format!(
        "experiment session: on; server {addr}, name {name}; peds are {} moved at most every {} ms (details below)",
        spawn::MODEL_NAME,
        session::MOVE_EVERY_US / 1000
    ));
    let on_key = move |key: &[u8; 32]| {
        let Some(file) = &remember_in else { return };
        match known_servers::remember(file, &server, key) {
            Ok(known_servers::Remembered::Added) => {
                log.line(&format!("session: remembered {server}'s key {} in {}", vicemp_secure::key_hex(key), file.display()))
            }
            Ok(known_servers::Remembered::AlreadyKnown) => {}
            Err(e) => log.line(&format!("session: server key not remembered: {e}")),
        }
    };
    s.spawn(move || session::run_network(&sock, addr, &outbound, &inbound, &|l| log.line(l), &on_key));
}

/// `VICEMP_PROBE=host:port`: join that server, log its answer, leave (see [`probe`]).
fn run_probe(log: &log::Log, server: &str, image_name: &str) {
    let build = vicemp_vodka_adapter::pe::parse_image_name(image_name)
        .and_then(|hex| vicemp_protocol::parse_build_id(&hex))
        .unwrap_or([0; 8]);
    log.line(&format!("network probe: asking {server} (client {:?})", probe::client_version()));
    match probe::probe(server, "vicemp-probe", build, probe::PROBE_TIMEOUT) {
        Ok((addr, probe::Outcome::Joined { player, session, max_players })) => log.line(&format!(
            "network probe: {addr} answered: joined as player {player} of {max_players} (session {session:#010x}), then left"
        )),
        Ok((addr, probe::Outcome::PasswordRequired)) => {
            log.line(&format!("network probe: {addr} answered: it wants a password (reachable)"))
        }
        Ok((addr, probe::Outcome::Refused { reason, text })) => {
            log.line(&format!("network probe: {addr} answered: refused ({reason}: {text}) (reachable)"))
        }
        Err(e) => log.line(&format!("network probe: failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_watch_logs_first_tick_and_rate() {
        let shared: &'static Shared = Box::leak(Box::new(Shared::new()));
        let path = std::env::temp_dir().join(format!("vicemp-ticks-{}.log", std::process::id()));
        let log = log::Log::open(&path);
        let ticker = std::thread::spawn(move || {
            for i in 0..400u32 {
                shared.ticks.record(if i < 200 { 11 } else { 12 });
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        watch_ticks(&log, shared, Duration::from_millis(200), Some(2), None);
        ticker.join().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(text.contains("first tick"), "{text}");
        assert!(text.contains("on thread 11"), "{text}");
        assert_eq!(text.matches("ticks: ").count(), 2, "{text}");
    }

    #[test]
    fn experiments_are_named_in_a_list() {
        assert!(!experiment(None, "read-player"));
        assert!(!experiment(Some(""), "read-player"));
        assert!(experiment(Some("read-player"), "read-player"));
        assert!(experiment(Some("x, READ-PLAYER"), "read-player"));
        assert!(!experiment(Some("read-players"), "read-player"));
    }

    #[test]
    fn tick_watch_logs_the_player_sample() {
        let shared: &'static Shared = Box::leak(Box::new(Shared::new()));
        let slot: &'static PlayerSlot = Box::leak(Box::new(PlayerSlot::new()));
        shared.ticks.record(5);
        slot.publish(&vicemp_scripthook::PlayerSample { pos: [1.0, 2.0, 3.0], rot: [0.0, 0.0, 90.0] });
        let path = std::env::temp_dir().join(format!("vicemp-player-{}.log", std::process::id()));
        let log = log::Log::open(&path);
        watch_ticks(&log, shared, Duration::from_millis(10), Some(1), Some(slot));
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(text.contains("player: pos (1.00, 2.00, 3.00) rotation (0.00, 0.00, 90.00) raw; reads 1, no player 0"), "{text}");
    }

    #[test]
    fn isolation_needs_a_marked_data_dir() {
        assert!(save_isolation(None).is_err());
        assert!(save_isolation(Some(Path::new(""))).is_err());
        let dir = std::env::temp_dir().join(format!("vicemp-isolation-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(save_isolation(Some(&dir)).is_err(), "an unmarked folder may be the player's own");
        std::fs::write(dir.join(TEST_DATA_MARKER), "test").unwrap();
        assert_eq!(save_isolation(Some(&dir)).unwrap(), dir);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// What the ScriptHook VI load decided about the player read experiment.
mod shvi_entry_state {
    use std::sync::atomic::{AtomicU32, Ordering};
    /// 0 off (not asked), 1 on, 2 asked but a native is missing, 3 asked but the guard latched.
    pub static READ_PLAYER: AtomicU32 = AtomicU32::new(0);
    pub fn read_player() -> bool {
        READ_PLAYER.load(Ordering::Acquire) == 1
    }
    pub fn read_player_note() -> Option<&'static str> {
        match READ_PLAYER.load(Ordering::Acquire) {
            1 => {
                Some("experiment read-player: on (PLAYER_PED_ID, GET_ENTITY_COORDS, GET_ENTITY_ROTATION; read only, logged raw)")
            }
            2 => Some("experiment read-player: off, a native it needs is not in the script host's native table (see vise.log)"),
            3 => Some("experiment read-player: off, ScriptHook VI's online guard has latched"),
            _ => None,
        }
    }
}

/// ScriptHook VI entry points (`shvi.h`: `shvi_plugin_load`, a tick callback).
#[cfg(windows)]
mod shvi_entry {
    use super::chat::{Draw, Key};
    use super::session::{self, Features, PedOps, Runner, ToNet, Ui};
    use super::shvi_entry_state::READ_PLAYER;
    use super::spawn::{self, Ref, Stage, World};
    use super::{PLAYER, READ_PLAYER_AFTER_TICKS, READ_PLAYER_EVERY_TICKS, SHVI};
    use std::collections::VecDeque;
    use std::ffi::{c_int, c_void};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};
    use vicemp_scripthook::{
        ACTION_NATIVES, ApiPrefix, EntityRef, Fiber, Host, Natives, PLAYER_READ_NATIVES, PlayerSample, SESSION_NATIVES,
        SHVI_E_ABI_MISMATCH, SHVI_E_NOT_READY, SHVI_E_UNSUPPORTED, SHVI_OK, SPAWN_PED_NATIVES, ScriptApi, Shared, WEAPON_NATIVES,
        model_key, status_text, supported_build,
    };
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;

    static HOST: OnceLock<Host> = OnceLock::new();

    /// GTA V's rotation order 2, which ScriptHook VI's trainer uses (`docs/TRAINER.md`).
    const ROTATION_ORDER: i32 = 2;

    /// Any address inside this DLL identifies it to the host (`SHVI_THIS_MODULE`).
    static MODULE_ANCHOR: u8 = 0;

    /// Runs on the game's script thread, once per ScriptHook VI tick. Atomic counters, and in the
    /// read-player experiment three read-only natives every 30th tick: no allocation, no lock, no
    /// I/O (rule 9: never block the game thread).
    unsafe extern "C" fn on_tick(_user: *mut c_void) {
        // SAFETY: no preconditions.
        SHVI.ticks.record(unsafe { GetCurrentThreadId() });
        if READ_PLAYER.load(Ordering::Relaxed) != 1 {
            return;
        }
        let n = SHVI.ticks.snapshot().count;
        if n < READ_PLAYER_AFTER_TICKS || n % READ_PLAYER_EVERY_TICKS != 0 {
            return;
        }
        let Some(host) = HOST.get() else { return };
        if host.is_blocked() {
            READ_PLAYER.store(3, Ordering::Release);
            return;
        }
        // SAFETY: we are inside the host's tick callback.
        let natives = unsafe { Natives::in_tick(host) };
        match natives.player_ped() {
            Some(me) => PLAYER.publish(&PlayerSample {
                pos: natives.entity_coords(me, true),
                rot: natives.entity_rotation(me, ROTATION_ORDER),
            }),
            None => PLAYER.miss(),
        }
    }

    static SCRIPT: OnceLock<ScriptApi> = OnceLock::new();

    /// The spawn-ped experiment's view of the game, inside its fiber.
    struct FiberWorld<'a> {
        fiber: Fiber<'a>,
        model: u64,
    }

    impl World for FiberWorld<'_> {
        fn wait(&mut self, ms: u32) {
            self.fiber.wait(ms)
        }
        fn blocked(&mut self) -> bool {
            HOST.get().is_none_or(|h| h.is_blocked())
        }
        fn ticks(&mut self) -> u64 {
            SHVI.ticks.snapshot().count
        }
        fn owner_tick(&mut self) -> bool {
            self.fiber.owner_tick() == SHVI_OK
        }
        fn player_pos(&mut self) -> Option<[f32; 3]> {
            let n = self.fiber.natives();
            n.player_ped().map(|me| n.entity_coords(me, true))
        }
        fn ped_create(&mut self, pos: [f32; 3], heading: f32) -> Result<Ref, i32> {
            self.fiber.ped_create(self.model, pos, heading, 0).map(|r| (r.lo, r.hi))
        }
        fn exists(&mut self, e: Ref) -> bool {
            self.fiber.natives().does_entity_exist(EntityRef { lo: e.0, hi: e.1 })
        }
        fn coords(&mut self, e: Ref) -> [f32; 3] {
            self.fiber.natives().entity_coords(EntityRef { lo: e.0, hi: e.1 }, false)
        }
        fn set_mission_entity(&mut self, e: Ref) {
            self.fiber.natives().set_entity_as_mission_entity(EntityRef { lo: e.0, hi: e.1 }, true, true)
        }
        fn delete_ped(&mut self, e: Ref) -> Ref {
            let mut r = EntityRef { lo: e.0, hi: e.1 };
            self.fiber.natives().delete_ped(&mut r);
            (r.lo, r.hi)
        }
        fn log(&mut self, line: &str) {
            if let Some(h) = HOST.get() {
                h.log(line)
            }
        }
    }

    /// The session experiment's calls, inside its fiber.
    struct FiberPeds<'a> {
        fiber: Fiber<'a>,
        model: u64,
        features: Features,
        ui: Ui,
    }

    /// Key events from the game window for the session fiber. Bounded: keys pressed while nothing
    /// takes them (before the session starts) are dropped.
    static KEYS: Mutex<VecDeque<Key>> = Mutex::new(VecDeque::new());
    const MAX_KEYS: usize = 256;
    static KEYBOARD: AtomicBool = AtomicBool::new(false);

    /// ScriptHook VI's keyboard callback, on the game window's thread: no natives. Each key down
    /// is queued with the character(s) it types under the current layout and Shift state
    /// (`ToUnicode` with flag 4: the keyboard state is left as it was); each key up is queued as
    /// it is (the scoreboard shows while Tab is held).
    unsafe extern "C" fn on_key(vk: u32, is_down: c_int, _user: *mut c_void) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardState, MAPVK_VK_TO_VSC, MapVirtualKeyW, ToUnicode};
        if is_down == 0 {
            if let Ok(mut q) = KEYS.lock() {
                if q.len() < MAX_KEYS {
                    q.push_back(Key::Up(vk));
                }
            }
            return;
        }
        let mut state = [0u8; 256];
        let mut buf = [0u16; 8];
        // SAFETY: valid buffers of the sizes passed; these calls only read the calling thread's
        // keyboard state.
        let n = unsafe {
            if GetKeyboardState(state.as_mut_ptr()) == 0 {
                0
            } else {
                let scan = MapVirtualKeyW(vk, MAPVK_VK_TO_VSC);
                ToUnicode(vk, scan, state.as_ptr(), buf.as_mut_ptr(), buf.len() as i32, 4)
            }
        };
        let Ok(mut q) = KEYS.lock() else { return };
        if q.len() + 4 > MAX_KEYS {
            return;
        }
        q.push_back(Key::Down(vk));
        if n > 0 {
            for c in char::decode_utf16(buf[..n as usize].iter().copied()).flatten() {
                q.push_back(Key::Char(c));
            }
        }
    }

    /// What the host offers for chat. The draw names are ScriptHook VI's own, so `native_exists`
    /// may or may not list them; the log line says which.
    fn chat_ui(host: &Host, fiber: &Fiber) -> Ui {
        Ui {
            draw: host.native_exists("UI_DRAW_TEXT") && host.native_exists("UI_DRAW_RECT"),
            keyboard: KEYBOARD.load(Ordering::Acquire),
            block: fiber.has_input_block(),
            notify: fiber.has_notify(),
        }
    }

    /// Which of the session's optional natives this build binds.
    fn session_features(host: &Host) -> Features {
        let has = |n: &str| host.native_exists(n);
        Features {
            health: has("GET_ENTITY_HEALTH") && has("GET_ENTITY_MAX_HEALTH") && has("SET_ENTITY_HEALTH"),
            heading_read: has("GET_ENTITY_HEADING"),
            heading_write: has("SET_ENTITY_HEADING"),
            clock: has("SET_CLOCK_TIME"),
            weather: has("SET_WEATHER_TYPE"),
            block_events: has("SET_BLOCKING_OF_NON_TEMPORARY_EVENTS"),
            actions: ACTION_NATIVES.iter().filter(|(n, _)| has(n)).fold(0, |m, (_, bit)| m | bit),
            // The host's native-task and pin calls are checked in the fiber.
            weapons: WEAPON_NATIVES.iter().all(|n| has(n)),
        }
    }

    fn eref(e: Ref) -> EntityRef {
        EntityRef { lo: e.0, hi: e.1 }
    }

    impl PedOps for FiberPeds<'_> {
        fn wait(&mut self, ms: u32) {
            self.fiber.wait(ms)
        }
        fn blocked(&mut self) -> bool {
            HOST.get().is_none_or(|h| h.is_blocked())
        }
        fn owner_tick(&mut self) -> bool {
            self.fiber.owner_tick() == SHVI_OK
        }
        fn player_pos(&mut self) -> Option<[f32; 3]> {
            let n = self.fiber.natives();
            n.player_ped().map(|me| n.entity_coords(me, true))
        }
        fn ped_create(&mut self, base: [f32; 3], heading: f32) -> Result<Ref, i32> {
            self.fiber.ped_create(self.model, base, heading, 0).map(|r| (r.lo, r.hi))
        }
        fn set_coords(&mut self, e: Ref, base: [f32; 3]) {
            self.fiber.natives().set_entity_coords(EntityRef { lo: e.0, hi: e.1 }, base)
        }
        fn coords(&mut self, e: Ref) -> [f32; 3] {
            self.fiber.natives().entity_coords(EntityRef { lo: e.0, hi: e.1 }, false)
        }
        fn exists(&mut self, e: Ref) -> bool {
            self.fiber.natives().does_entity_exist(EntityRef { lo: e.0, hi: e.1 })
        }
        fn set_mission_entity(&mut self, e: Ref) {
            self.fiber.natives().set_entity_as_mission_entity(EntityRef { lo: e.0, hi: e.1 }, true, true)
        }
        fn delete_ped(&mut self, e: Ref) -> Ref {
            let mut r = EntityRef { lo: e.0, hi: e.1 };
            self.fiber.natives().delete_ped(&mut r);
            (r.lo, r.hi)
        }
        fn features(&self) -> Features {
            self.features
        }
        fn player_heading(&mut self) -> Option<f32> {
            let n = self.fiber.natives();
            n.player_ped().map(|me| n.entity_heading(me))
        }
        fn player_health(&mut self) -> Option<(i32, i32)> {
            let n = self.fiber.natives();
            n.player_ped().map(|me| (n.entity_health(me), n.entity_max_health(me)))
        }
        fn set_player_health(&mut self, health: i32) {
            let n = self.fiber.natives();
            if let Some(me) = n.player_ped() {
                n.set_entity_health(me, health);
            }
        }
        fn set_player_coords(&mut self, base: [f32; 3]) -> bool {
            let n = self.fiber.natives();
            match n.player_ped() {
                Some(me) => {
                    n.set_entity_coords(me, base);
                    true
                }
                None => false,
            }
        }
        fn health(&mut self, e: Ref) -> (i32, i32) {
            let n = self.fiber.natives();
            (n.entity_health(eref(e)), n.entity_max_health(eref(e)))
        }
        fn set_health(&mut self, e: Ref, health: i32) {
            self.fiber.natives().set_entity_health(eref(e), health)
        }
        fn set_heading(&mut self, e: Ref, radians: f32) {
            self.fiber.natives().set_entity_heading(eref(e), radians)
        }
        fn block_events(&mut self, e: Ref) {
            self.fiber.natives().set_blocking_of_non_temporary_events(eref(e), true)
        }
        fn set_clock(&mut self, hours: i32, minutes: i32) {
            self.fiber.natives().set_clock_time(hours, minutes, 0)
        }
        fn set_weather(&mut self, hash: u32) {
            self.fiber.natives().set_weather_type(hash)
        }
        fn player_actions(&mut self) -> u16 {
            let n = self.fiber.natives();
            let Some(me) = n.player_ped() else { return 0 };
            ACTION_NATIVES
                .iter()
                .filter(|(_, bit)| self.features.actions & bit != 0)
                .filter(|(name, _)| n.ped_is(name, me) == Some(true))
                .fold(0, |m, (_, bit)| m | bit)
        }
        fn give_item(&mut self, hash: u32, count: u32) -> Result<u64, i32> {
            let me = self.fiber.natives().player_ped().ok_or(SHVI_E_NOT_READY)?;
            self.fiber.give_item(me, hash, count)
        }
        fn unpin(&mut self, pin: u64) {
            self.fiber.unpin(pin)
        }
        fn has_weapon(&mut self, hash: u32) -> Option<bool> {
            let n = self.fiber.natives();
            n.player_ped().map(|me| n.has_ped_got_weapon(me, hash))
        }
        fn ui(&self) -> Ui {
            self.ui
        }
        fn take_keys(&mut self) -> Vec<Key> {
            // Never wait on the window thread from the game thread: a busy lock skips this tick.
            match KEYS.try_lock() {
                Ok(mut q) => q.drain(..).collect(),
                Err(_) => Vec::new(),
            }
        }
        fn draw(&mut self, item: &Draw) {
            let n = self.fiber.natives();
            match item {
                Draw::Rect { pos, size, rgba } => n.ui_draw_rect(*pos, *size, *rgba),
                Draw::Text { text, pos, scale, rgba } => n.ui_draw_text(text, *pos, *scale, 0, *rgba, 0),
            }
        }
        fn block_keyboard(&mut self) -> bool {
            matches!(self.fiber.block_keyboard(), Some(Ok(())))
        }
        fn notify(&mut self, text: &str) {
            self.fiber.notify(text, 0);
        }
    }

    /// The session fiber: waits for the plugin thread's link and a loaded world, then polls the
    /// session once per tick until the online guard latches.
    unsafe extern "C" fn session_fiber(_user: *mut c_void) {
        let Some(api) = SCRIPT.get() else { return };
        // SAFETY: ScriptHook VI runs this function as a script fiber.
        let fiber = unsafe { Fiber::enter(api) };
        let link = loop {
            if let Some(l) = session::LINK.get() {
                if SHVI.ticks.snapshot().count >= spawn::START_AFTER_TICKS && fiber.natives().player_ped().is_some() {
                    break l;
                }
            }
            fiber.wait(1000);
        };
        let _ = link.to_net.send(ToNet::Log(format!("session: in the world; joining {} as {}", link.server, link.cfg.name)));
        let mut features = HOST.get().map(session_features).unwrap_or_default();
        features.weapons &= fiber.has_native_tasks();
        let _ = link.to_net.send(ToNet::Log(format!("session: optional natives bound: {features:?}")));
        let ui = HOST.get().map(|h| chat_ui(h, &fiber)).unwrap_or_default();
        if let Ok(mut q) = KEYS.lock() {
            q.clear(); // keys typed before joining are not chat
        }
        let peds = FiberPeds { fiber, model: model_key(spawn::MODEL_NAME), features, ui };
        let mut runner = Runner::new(link.cfg.clone(), link.server_key, peds);
        if let Some(tx) = link.script_samples.try_lock().ok().and_then(|mut samples| samples.take()) {
            runner.set_script_samples(tx);
        }
        loop {
            if HOST.get().is_none_or(|h| h.is_blocked()) {
                let _ = link.to_net.send(ToNet::Log("session: ScriptHook VI's online guard latched; leaving".into()));
                runner.stop(&link.to_net);
                break;
            }
            // Only this fiber takes the receiver, so the lock is never contended.
            if let Ok(rx) = link.from_net.try_lock() {
                runner.step(&mut || rx.try_recv().ok(), &link.to_net);
            }
            runner.game.ops.fiber.wait(0);
        }
        loop {
            runner.game.ops.fiber.wait(1000);
        }
    }

    /// Checks what the session experiment needs and registers its fiber.
    fn start_session(host: &Host, module: *mut c_void) {
        let api = match host.script_api() {
            Ok(a) => a,
            Err(e) => {
                host.log(&format!("ViceMP: session off: {e}"));
                return;
            }
        };
        let missing: Vec<&str> = SESSION_NATIVES.iter().copied().filter(|n| !host.native_exists(n)).collect();
        if !missing.is_empty() {
            host.log(&format!("ViceMP: session off, not bound in this build: {}", missing.join(", ")));
            return;
        }
        let api = *SCRIPT.get_or_init(|| api);
        // SAFETY: `on_key` calls no natives and only takes a short lock; no user data.
        match unsafe { host.keyboard_register(on_key, std::ptr::null_mut()) } {
            Ok(()) => KEYBOARD.store(true, Ordering::Release),
            Err(rc) => host.log(&format!("ViceMP: no chat typing: keyboard_register refused: {}", status_text(rc))),
        }
        // SAFETY: `module` is in this DLL; the fiber takes no user data.
        match unsafe { api.script_register(module, session_fiber, std::ptr::null_mut()) } {
            Ok(()) => {
                host.log("ViceMP: session fiber registered");
                super::SESSION_READY.store(true, Ordering::Release);
            }
            Err(rc) => host.log(&format!("ViceMP: session off: script_register refused: {}", status_text(rc))),
        }
    }

    /// The spawn-ped fiber: runs the sequence once, then only yields.
    unsafe extern "C" fn spawn_fiber(_user: *mut c_void) {
        if let Some(api) = SCRIPT.get() {
            // SAFETY: ScriptHook VI runs this function as a script fiber.
            let fiber = unsafe { Fiber::enter(api) };
            let mut world = FiberWorld { fiber, model: model_key(spawn::MODEL_NAME) };
            spawn::run(&mut world);
            loop {
                world.fiber.wait(1000);
            }
        }
    }

    /// Checks what the spawn-ped experiment needs and registers its fiber.
    fn start_spawn(host: &Host, module: *mut c_void) {
        let api = match host.script_api() {
            Ok(a) => a,
            Err(e) => {
                host.log(&format!("ViceMP: spawn-ped off: {e}"));
                spawn::set_stage(Stage::Unavailable);
                return;
            }
        };
        let missing: Vec<&str> = SPAWN_PED_NATIVES.iter().copied().filter(|n| !host.native_exists(n)).collect();
        if !missing.is_empty() {
            host.log(&format!("ViceMP: spawn-ped off, not bound in this build: {}", missing.join(", ")));
            spawn::set_stage(Stage::Unavailable);
            return;
        }
        let api = *SCRIPT.get_or_init(|| api);
        // SAFETY: `module` is in this DLL; the fiber takes no user data.
        match unsafe { api.script_register(module, spawn_fiber, std::ptr::null_mut()) } {
            Ok(()) => {
                host.log("ViceMP: spawn-ped fiber registered");
                spawn::set_stage(Stage::WaitingForWorld);
            }
            Err(rc) => {
                host.log(&format!("ViceMP: spawn-ped off: script_register refused: {}", status_text(rc)));
                spawn::set_stage(Stage::Unavailable);
            }
        }
    }

    /// # Safety
    /// Called by ScriptHook VI with its API table.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn shvi_plugin_load(api: *const ApiPrefix) -> c_int {
        // SAFETY: the host's table, valid for the process.
        let host = match unsafe { Host::from_raw(api) } {
            Ok(h) => h,
            Err(_) => {
                SHVI.state.store(Shared::REFUSED, Ordering::Release);
                return SHVI_E_ABI_MISMATCH;
            }
        };
        let (major, minor) = host.abi();
        let build = host.game_build();
        let Some(known) = supported_build(build) else {
            host.log(&format!("ViceMP: game build {build} is not supported; not ticking"));
            SHVI.state.store(Shared::REFUSED, Ordering::Release);
            return SHVI_E_UNSUPPORTED;
        };
        if super::experiment(std::env::var("VICEMP_EXPERIMENT").ok().as_deref(), "read-player") {
            let missing: Vec<&str> = PLAYER_READ_NATIVES.iter().copied().filter(|n| !host.native_exists(n)).collect();
            if missing.is_empty() {
                READ_PLAYER.store(1, Ordering::Release);
            } else {
                host.log(&format!("ViceMP: read-player off, not bound in this build: {}", missing.join(", ")));
                READ_PLAYER.store(2, Ordering::Release);
            }
        }
        let _ = HOST.set(host);
        let module = &MODULE_ANCHOR as *const u8 as *mut c_void;
        let exp = std::env::var("VICEMP_EXPERIMENT").ok();
        if super::experiment(exp.as_deref(), "spawn-ped") && super::experiment(exp.as_deref(), "session") {
            host.log("ViceMP: spawn-ped and session both make peds from one plugin; running only the session");
        } else if super::experiment(exp.as_deref(), "spawn-ped") {
            start_spawn(&host, module);
        }
        if super::experiment(exp.as_deref(), "session") {
            start_session(&host, module);
        }
        // SAFETY: `module` is in this DLL; `on_tick` takes no user data.
        match unsafe { host.tick_register(module, on_tick, std::ptr::null_mut()) } {
            Ok(()) => {
                host.log(&format!("ViceMP: ABI {major}.{minor}, {}; tick registered", known.label));
                SHVI.state.store(Shared::TICKING, Ordering::Release);
                SHVI_OK
            }
            Err(rc) => {
                host.log(&format!("ViceMP: tick_register refused: {}", status_text(rc)));
                SHVI.state.store(Shared::REFUSED, Ordering::Release);
                rc
            }
        }
    }
}

#[cfg(windows)]
mod entry {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use windows_sys::Win32::Foundation::{HMODULE, TRUE};
    use windows_sys::Win32::System::LibraryLoader::{DisableThreadLibraryCalls, GetModuleFileNameW};
    use windows_sys::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
    use windows_sys::Win32::System::Threading::CreateThread;

    static MODULE: AtomicUsize = AtomicUsize::new(0);

    fn module_dir() -> std::path::PathBuf {
        let mut buf = [0u16; 1024];
        // SAFETY: our buffer and its length; MODULE is this DLL's handle.
        let n =
            unsafe { GetModuleFileNameW(MODULE.load(Ordering::Relaxed) as HMODULE, buf.as_mut_ptr(), buf.len() as u32) } as usize;
        let path = std::path::PathBuf::from(String::from_utf16_lossy(&buf[..n]));
        path.parent().map(|p| p.to_path_buf()).unwrap_or_default()
    }

    unsafe extern "system" fn main_thread(_: *mut c_void) -> u32 {
        let log = super::log::Log::open(&module_dir().join("vicemp.log"));
        // A panic must never unwind into the game; with panic=abort it ends the process, so
        // catch what can be caught and log it instead.
        if std::panic::catch_unwind(|| super::plugin_main(&log)).is_err() {
            log.line("internal error: the plugin stopped");
        }
        0
    }

    /// # Safety
    /// Called by the Windows loader.
    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn DllMain(module: HMODULE, reason: u32, _: *mut c_void) -> i32 {
        if reason == DLL_PROCESS_ATTACH {
            MODULE.store(module as usize, Ordering::Relaxed);
            // SAFETY: our own module handle.
            unsafe { DisableThreadLibraryCalls(module) };
            // Only start a thread under the loader lock; it runs once the lock is released.
            // SAFETY: a plain thread with no parameter.
            let thread =
                unsafe { CreateThread(std::ptr::null(), 0, Some(main_thread), std::ptr::null(), 0, std::ptr::null_mut()) };
            if !thread.is_null() {
                // SAFETY: the handle we just got; the thread keeps running.
                unsafe { windows_sys::Win32::Foundation::CloseHandle(thread) };
            }
        }
        TRUE
    }
}
