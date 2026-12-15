//! `vicemp_vise.dll`: starts the bundled VISE from ViceMP's portable mods folder.
//!
//! VISE's own installer puts an `xinput1_4.dll` proxy beside the runner (`vodka.exe`), which
//! would change the player's setup (ARCHITECTURE.md D9). ViceMP does not use it. Vodka loads
//! every DLL in `LARP_MODS_DIR` (`portable\mods`), so this one goes there; it loads
//! `portable\mods\vise\vise_core.dll` and calls `vise_core_bootstrap` with that folder as VISE's
//! root, the way VISE's proxy does (`adapters/xinput1_4/proxy.cpp` and
//! `core/include/vise/core_runtime.h` at VISE `e3be05e`). VISE then reads its `vise.ini`, profiles
//! and `plugins\*.asi` (`vicemp.asi`) from that folder and writes `vise.log` there.
//!
//! `DllMain` runs under the loader lock, so it only starts a thread. The thread refuses to start
//! a second VISE when one is already in the process (a player's own install). It installs no
//! hooks and calls no natives; VISE does both.

use std::path::{Path, PathBuf};

/// The folder beside this DLL that holds VISE.
pub const VISE_DIR: &str = "vise";
/// VISE's core library.
pub const VISE_CORE: &str = "vise_core.dll";
/// The log this loader writes beside itself.
pub const LOG_FILE: &str = "vicemp_vise.log";

/// What the loader does once it knows its own folder and whether VISE is already loaded.
#[derive(Debug, PartialEq, Eq)]
pub enum Plan {
    /// Load `core` and bootstrap it with `root`.
    Start { core: PathBuf, root: PathBuf },
    /// Do nothing, and say why.
    Refuse(String),
}

/// Decides what to do. `already_loaded` is whether a `vise_core.dll` is already in the process;
/// `core_exists` whether ours is on disk.
pub fn plan(mods_dir: &Path, already_loaded: bool, core_exists: bool) -> Plan {
    let root = mods_dir.join(VISE_DIR);
    let core = root.join(VISE_CORE);
    if already_loaded {
        return Plan::Refuse(format!(
            "a {VISE_CORE} is already loaded (VISE installed beside the runner?); not starting a second \
             one. ViceMP brings its own in {}; remove the other install from this copy of the runner",
            root.display()
        ));
    }
    if !core_exists {
        return Plan::Refuse(format!("{} not found; build it: scripts\\build-vise.cmd", core.display()));
    }
    Plan::Start { core, root }
}

#[cfg(windows)]
mod entry {
    use std::ffi::{OsStr, c_void};
    use std::io::Write;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use windows_sys::Win32::Foundation::{CloseHandle, HMODULE, TRUE};
    use windows_sys::Win32::System::LibraryLoader::{
        DisableThreadLibraryCalls, GetModuleFileNameW, GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
        LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows_sys::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
    use windows_sys::Win32::System::Threading::CreateThread;

    use super::{LOG_FILE, Plan, VISE_CORE, plan};

    static MODULE: AtomicUsize = AtomicUsize::new(0);

    /// `int VISE_CALL vise_core_bootstrap(const wchar_t* root_dir)` (`core_runtime.h`; VISE_CALL is
    /// the x64 C convention).
    type Bootstrap = unsafe extern "C" fn(root_dir: *const u16) -> i32;

    fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn module_dir() -> PathBuf {
        let mut buf = vec![0u16; 32768];
        // SAFETY: our buffer and its length; MODULE is this DLL's handle.
        let n =
            unsafe { GetModuleFileNameW(MODULE.load(Ordering::Relaxed) as HMODULE, buf.as_mut_ptr(), buf.len() as u32) } as usize;
        let path = PathBuf::from(String::from_utf16_lossy(&buf[..n]));
        path.parent().map(Path::to_path_buf).unwrap_or_default()
    }

    fn log(dir: &Path, line: &str) {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(LOG_FILE)) {
            let _ = writeln!(f, "{line}");
        }
    }

    fn start(dir: &Path) -> Result<String, String> {
        // SAFETY: a NUL-terminated module name.
        let loaded = !unsafe { GetModuleHandleW(wide(OsStr::new(VISE_CORE)).as_ptr()) }.is_null();
        let (core, root) = match plan(dir, loaded, dir.join(super::VISE_DIR).join(VISE_CORE).is_file()) {
            Plan::Start { core, root } => (core, root),
            Plan::Refuse(why) => return Err(why),
        };
        let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
        // SAFETY: a NUL-terminated absolute path; the flags limit where its imports come from.
        let module = unsafe { LoadLibraryExW(wide(core.as_os_str()).as_ptr(), std::ptr::null_mut(), flags) };
        if module.is_null() {
            return Err(format!("cannot load {}: {}", core.display(), std::io::Error::last_os_error()));
        }
        // SAFETY: a loaded module and a NUL-terminated export name.
        let Some(proc) = (unsafe { GetProcAddress(module, c"vise_core_bootstrap".as_ptr().cast()) }) else {
            return Err(format!("{} has no vise_core_bootstrap export", core.display()));
        };
        // SAFETY: the export has this signature (core_runtime.h); VISE keeps the module loaded.
        let bootstrap: Bootstrap = unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, Bootstrap>(proc) };
        // SAFETY: a NUL-terminated wide path that lives for the call; VISE copies it.
        let ok = unsafe { bootstrap(wide(root.as_os_str()).as_ptr()) };
        if ok == 1 {
            Ok(format!("started VISE from {} (its log: {})", root.display(), root.join("vise.log").display()))
        } else {
            Err(format!("vise_core_bootstrap({}) returned {ok}", root.display()))
        }
    }

    unsafe extern "system" fn main_thread(_: *mut c_void) -> u32 {
        let dir = module_dir();
        let line = match std::panic::catch_unwind(|| start(&dir)) {
            Ok(Ok(done)) => done,
            Ok(Err(why)) => format!("not started: {why}"),
            Err(_) => "internal error: the loader stopped".to_string(),
        };
        log(&dir, &line);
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
                unsafe { CloseHandle(thread) };
            }
        }
        TRUE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_vise_from_the_folder_beside_it() {
        let mods = Path::new(r"C:\vicemp\portable\mods");
        assert_eq!(
            plan(mods, false, true),
            Plan::Start { core: mods.join("vise").join("vise_core.dll"), root: mods.join("vise") }
        );
    }

    #[test]
    fn never_starts_a_second_vise() {
        let Plan::Refuse(why) = plan(Path::new("m"), true, true) else { panic!("started") };
        assert!(why.contains("already loaded"), "{why}");
    }

    #[test]
    fn says_how_to_build_a_missing_vise() {
        let Plan::Refuse(why) = plan(Path::new("m"), false, false) else { panic!("started") };
        assert!(why.contains("build-vise"), "{why}");
    }
}
