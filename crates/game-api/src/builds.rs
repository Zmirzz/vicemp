//! Game builds the platform knows, with the evidence for each identifying value.

/// One build of the game executable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameBuild {
    pub label: &'static str,
    /// BLAKE3 of the original (unmodified) executable, hex.
    pub blake3: &'static str,
    /// PE `TimeDateStamp` of the executable.
    pub pe_timestamp: u32,
    /// PE `SizeOfImage`.
    pub size_of_image: u32,
}

impl GameBuild {
    /// The first 16 hex digits of the BLAKE3: what Vodka/larp put in the mapped image's file
    /// name, and what clients send in Hello.
    pub fn build_id_hex(&self) -> &'static str {
        &self.blake3[..16]
    }
}

/// Builds with verified identifying values. Sources (UPSTREAM.md has the commits):
/// - BLAKE3: Vodka `crates/larp-game/src/lib.rs` `KNOWN_BUILDS` ("Series X 1.0.2.1") and
///   `crates/larp-hle/src/mouselook.rs` `BUILD`; ReVIvedMP `docs/game-facts.md`.
/// - PE timestamp and size: VIper `crates/viper-layout/src/game.rs` `TIMESTAMP` 0x6AF7_83D4 and
///   `SIZE_OF_IMAGE` 0x0B06_D000; the timestamp also appears as 1794606036 in 4PlayersCoop's
///   README and `patches/larp-v1.2.4-coop.patch` (`SUPPORTED_TIMESTAMP`).
pub const KNOWN_BUILDS: &[GameBuild] = &[GameBuild {
    label: "Xbox Series 1.0.2.1",
    blake3: "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93",
    pe_timestamp: 0x6AF7_83D4,
    size_of_image: 0x0B06_D000,
}];

/// The known build whose BLAKE3 starts with `id_hex` (16 hex digits, case ignored).
pub fn find_build(id_hex: &str) -> Option<&'static GameBuild> {
    KNOWN_BUILDS.iter().find(|b| b.build_id_hex().eq_ignore_ascii_case(id_hex))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_and_consistency() {
        let b = find_build("B99F876B74D4A77F").unwrap();
        assert_eq!(b.pe_timestamp, 1_794_606_036);
        assert!(find_build("0000000000000000").is_none());
        for b in KNOWN_BUILDS {
            assert_eq!(b.blake3.len(), 64);
            assert!(vicemp_protocol::parse_build_id(b.build_id_hex()).is_some());
        }
    }
}
