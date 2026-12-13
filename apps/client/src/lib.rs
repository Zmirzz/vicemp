//! `vicemp.dll`: the ViceMP client plugin, loaded by Vodka from its `mods` folder.
//!
//! **Current scope (Phase 1).** The plugin loads, writes `vicemp.log` beside itself, waits for
//! Vodka to map the title image, identifies the game build through `vicemp-vodka-adapter`, logs
//! the adapter's capabilities, and stops there. It installs **no hooks** and writes **no game
//! memory**: the game-thread tick and the engine operations a multiplayer session needs are not
//! verified under Vodka yet (COMPATIBILITY.md, ROADMAP.md Phase 2). Joining a server is not
//! started, because a session without a game-thread tick could not do anything correct.
//! Multiplayer also requires a test data folder ([`save_isolation`]), so testing never touches
//! the player's own saves.
//!
//! Vodka loads every `mods\*.dll` with `LoadLibraryW` before the title starts (Vodka
//! `apps/larp/src/mods.rs`), so `DllMain` runs under the loader lock: it only starts a thread.

pub mod log;
pub mod probe;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use vicemp_game_api::GameApi;
use vicemp_vodka_adapter::{DetectError, VodkaAdapter};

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
            true
        }
        Err(why) => {
            log.line(&format!("saves NOT isolated ({why}); multiplayer stays off. Use scripts\\vodka-test.cmd"));
            false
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
    if !isolated {
        log.line("multiplayer session not started: saves are not isolated");
        return;
    }
    if let Some(server) = std::env::var("VICEMP_PROBE").ok().filter(|s| !s.trim().is_empty()) {
        run_probe(log, server.trim(), &image.module_name);
    }
    log.line("multiplayer session not started: no verified game-thread tick under Vodka yet (see COMPATIBILITY.md)");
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
