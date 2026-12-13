//! `vicemp.dll`: the ViceMP client plugin, loaded by Vodka from its `mods` folder.
//!
//! **Current scope (Phase 1).** The plugin loads, writes `vicemp.log` beside itself, waits for
//! Vodka to map the title image, identifies the game build through `vicemp-vodka-adapter`, logs
//! the adapter's capabilities, and stops there. It installs **no hooks** and writes **no game
//! memory**: the game-thread tick and the engine operations a multiplayer session needs are not
//! verified under Vodka yet (COMPATIBILITY.md, ROADMAP.md Phase 2). Joining a server is not
//! started, because a session without a game-thread tick could not do anything correct.
//!
//! Vodka loads every `mods\*.dll` with `LoadLibraryW` before the title starts (Vodka
//! `apps/larp/src/mods.rs`), so `DllMain` runs under the loader lock: it only starts a thread.

pub mod log;

use std::time::{Duration, Instant};

use vicemp_game_api::GameApi;
use vicemp_vodka_adapter::{DetectError, VodkaAdapter};

/// How long to wait for the title image before giving up.
pub const IMAGE_WAIT: Duration = Duration::from_secs(600);

/// The plugin's main thread. Separate from `DllMain` so it can be exercised in tests.
pub fn plugin_main(log: &log::Log) {
    log.line(&format!("ViceMP client {} loaded", env!("CARGO_PKG_VERSION")));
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
    log.line("multiplayer session not started: no verified game-thread tick under Vodka yet (see COMPATIBILITY.md)");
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
