//! `GameApi` adapter for the Xbox Series game running under Vodka (a larp fork).
//!
//! **What is verified and implemented** (COMPATIBILITY.md has the evidence):
//! - [`Capability::DetectBuild`]: Vodka maps the title as `larp-image-<first 16 hex of the
//!   original exe's BLAKE3>.dll` (Vodka `crates/larp-loader/src/prepare.rs`
//!   `PreparedImage::file_name`), and its preparation leaves the PE `TimeDateStamp` and
//!   `SizeOfImage` untouched. The adapter finds that module, parses the name, reads the PE header
//!   and requires all three values to match a [`KNOWN_BUILDS`] entry.
//!
//! **Everything else returns [`GameError::Unsupported`].** Reading the player, creating peds,
//! writing transforms and the game-thread tick have candidate implementations in ReVIvedMP and
//! VIper, but none has been reproduced under Vodka by this project yet (ROADMAP.md Phase 2).

pub mod pe;

pub use pe::{PeIdentity, parse_image_name, parse_pe_identity};

use vicemp_game_api::{Capability, CapabilitySet, GameApi, GameBuild, GameResult, Readiness};
#[cfg(doc)]
use vicemp_game_api::{GameError, KNOWN_BUILDS};

/// Why detection did not produce an adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DetectError {
    /// Not running on Windows.
    UnsupportedPlatform,
    /// No `larp-image-*.dll` is mapped (yet).
    ImageNotMapped,
    /// The mapped image is not a known build.
    UnknownBuild { id_hex: String, pe: Option<PeIdentity> },
    /// The image name names a known build, but its PE header disagrees.
    HeaderMismatch { build: &'static str, pe: PeIdentity },
}

impl std::fmt::Display for DetectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DetectError::UnsupportedPlatform => write!(f, "the Vodka adapter only runs on Windows"),
            DetectError::ImageNotMapped => write!(f, "the game image is not mapped"),
            DetectError::UnknownBuild { id_hex, pe } => write!(f, "unsupported game build {id_hex} ({pe:?})"),
            DetectError::HeaderMismatch { build, pe } => write!(f, "image named as {build} but its PE header differs ({pe:?})"),
        }
    }
}

impl std::error::Error for DetectError {}

/// A mapped title image as found in this process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MappedImage {
    pub base: usize,
    pub module_name: String,
    pub pe: PeIdentity,
}

/// Matches a found image against the known builds.
pub fn identify(module_name: &str, pe: PeIdentity) -> Result<&'static GameBuild, DetectError> {
    let id_hex = parse_image_name(module_name).ok_or(DetectError::ImageNotMapped)?;
    let Some(build) = vicemp_game_api::find_build(&id_hex) else {
        return Err(DetectError::UnknownBuild { id_hex, pe: Some(pe) });
    };
    if build.pe_timestamp != pe.timestamp || build.size_of_image != pe.size_of_image {
        return Err(DetectError::HeaderMismatch { build: build.label, pe });
    }
    Ok(build)
}

/// The adapter. Construct with [`VodkaAdapter::detect`].
#[derive(Debug)]
pub struct VodkaAdapter {
    image: MappedImage,
    build: &'static GameBuild,
    host_exe: String,
}

impl VodkaAdapter {
    /// Looks for the mapped title image in this process and identifies its build.
    pub fn detect() -> Result<Self, DetectError> {
        let image = sys::find_title_image()?;
        let build = identify(&image.module_name, image.pe)?;
        Ok(Self { image, build, host_exe: sys::host_exe_name() })
    }

    pub fn image(&self) -> &MappedImage {
        &self.image
    }

    /// File name of the process executable (`vodka.exe` under Vodka).
    pub fn host_exe(&self) -> &str {
        &self.host_exe
    }
}

impl GameApi for VodkaAdapter {
    fn capabilities(&self) -> CapabilitySet {
        CapabilitySet::of(&[Capability::DetectBuild])
    }

    fn build(&self) -> GameResult<GameBuild> {
        Ok(*self.build)
    }

    fn readiness(&self) -> Readiness {
        // In-world detection is not verified under Vodka yet.
        Readiness::Unknown
    }
}

#[cfg(windows)]
mod sys {
    use super::*;
    use std::ffi::c_void;
    use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
    use windows_sys::Win32::System::ProcessStatus::{EnumProcessModules, GetModuleBaseNameW};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    pub fn find_title_image() -> Result<MappedImage, DetectError> {
        let mut handles = vec![std::ptr::null_mut::<c_void>(); 2048];
        let mut needed = 0u32;
        let bytes = (handles.len() * std::mem::size_of::<usize>()) as u32;
        // SAFETY: our buffer and its size in bytes; the pseudo-handle of this process.
        if unsafe { EnumProcessModules(GetCurrentProcess(), handles.as_mut_ptr(), bytes, &mut needed) } == 0 {
            return Err(DetectError::ImageNotMapped);
        }
        let count = (needed as usize / std::mem::size_of::<usize>()).min(handles.len());
        for &h in &handles[..count] {
            let mut name = [0u16; 260];
            // SAFETY: our buffer and its length in characters.
            let n = unsafe { GetModuleBaseNameW(GetCurrentProcess(), h, name.as_mut_ptr(), name.len() as u32) } as usize;
            let name = String::from_utf16_lossy(&name[..n]);
            if parse_image_name(&name).is_none() {
                continue;
            }
            // SAFETY: `h` is the base of a module the loader mapped in this process; its headers
            // (the first page) are mapped readable for the module's lifetime, and larp images
            // stay loaded for the life of the process.
            let header = unsafe { std::slice::from_raw_parts(h as *const u8, 4096) };
            let pe = parse_pe_identity(header).ok_or(DetectError::ImageNotMapped)?;
            return Ok(MappedImage { base: h as usize, module_name: name, pe });
        }
        Err(DetectError::ImageNotMapped)
    }

    pub fn host_exe_name() -> String {
        let mut buf = [0u16; 1024];
        // SAFETY: our buffer and its length; null module = the process executable.
        let n = unsafe { GetModuleFileNameW(std::ptr::null_mut(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
        let path = String::from_utf16_lossy(&buf[..n]);
        path.rsplit(['\\', '/']).next().unwrap_or_default().to_owned()
    }
}

#[cfg(not(windows))]
mod sys {
    use super::*;

    pub fn find_title_image() -> Result<MappedImage, DetectError> {
        Err(DetectError::UnsupportedPlatform)
    }

    pub fn host_exe_name() -> String {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: PeIdentity = PeIdentity { timestamp: 0x6AF7_83D4, size_of_image: 0x0B06_D000 };

    #[test]
    fn identifies_known_build() {
        let b = identify("larp-image-b99f876b74d4a77f.dll", GOOD).unwrap();
        assert_eq!(b.label, "Xbox Series 1.0.2.1");
    }

    #[test]
    fn rejects_unknown_and_mismatched() {
        assert!(matches!(identify("larp-image-0123456789abcdef.dll", GOOD), Err(DetectError::UnknownBuild { .. })));
        let other = PeIdentity { timestamp: 1, ..GOOD };
        assert!(matches!(identify("larp-image-b99f876b74d4a77f.dll", other), Err(DetectError::HeaderMismatch { .. })));
        assert_eq!(identify("game_scarlett_master.exe", GOOD), Err(DetectError::ImageNotMapped));
    }

    #[cfg(not(windows))]
    #[test]
    fn detect_is_unsupported_off_windows() {
        assert_eq!(VodkaAdapter::detect().unwrap_err(), DetectError::UnsupportedPlatform);
    }
}
