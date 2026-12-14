//! The server's static X25519 key and the hex text it is written and pinned as.

use std::fmt;

use curve25519_dalek::montgomery::MontgomeryPoint;

/// A server's long-lived identity. The public half is what clients pin and remember; the private
/// half never leaves the server's key file.
#[derive(Clone)]
pub struct ServerKey {
    private: [u8; 32],
    public: [u8; 32],
}

impl fmt::Debug for ServerKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never print the private key, even in a debug log.
        f.debug_struct("ServerKey").field("public", &key_hex(&self.public)).finish_non_exhaustive()
    }
}

impl ServerKey {
    /// A new key from the operating system's randomness.
    pub fn generate() -> Result<Self, String> {
        let mut private = [0u8; 32];
        getrandom::fill(&mut private).map_err(|e| format!("no randomness for a server key: {e}"))?;
        Ok(Self::from_private(private))
    }

    /// The key with this private half. The public half is the X25519 base-point product, as
    /// Noise computes it (snow `resolvers/default.rs`, `Dh25519::derive_pubkey`).
    pub fn from_private(private: [u8; 32]) -> Self {
        let public = MontgomeryPoint::mul_base_clamped(private).to_bytes();
        Self { private, public }
    }

    pub fn public(&self) -> [u8; 32] {
        self.public
    }

    pub(crate) fn private(&self) -> &[u8; 32] {
        &self.private
    }

    /// The key file's text: comment lines, then the private key as 64 hex digits.
    pub fn to_file_text(&self) -> String {
        format!(
            "# ViceMP server key. Keep this file secret: anyone who has it can pose as this server.\n\
             # Deleting it makes a new key on the next start, and every client that remembered the\n\
             # old one will refuse to join until its player trusts the new one.\n\
             # public {}\n{}\n",
            key_hex(&self.public),
            key_hex(&self.private)
        )
    }

    /// Reads [`Self::to_file_text`]: the first line that is not blank or a `#` comment.
    pub fn from_file_text(text: &str) -> Result<Self, String> {
        let line =
            text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).ok_or("the key file holds no key")?;
        let private = parse_key_hex(line).ok_or("the key is not 64 hex digits")?;
        Ok(Self::from_private(private))
    }
}

/// A key as 64 lowercase hex digits.
pub fn key_hex(key: &[u8; 32]) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}

/// 64 hex digits (either case, surrounding spaces ignored) as a key.
pub fn parse_key_hex(text: &str) -> Option<[u8; 32]> {
    let t = text.trim();
    if t.len() != 64 || !t.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&t[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_file_round_trip_and_public_matches_noise() {
        let k = ServerKey::generate().unwrap();
        let back = ServerKey::from_file_text(&k.to_file_text()).unwrap();
        assert_eq!(back.public(), k.public());
        assert_eq!(back.private(), k.private());
        // snow derives the same public key from the private one.
        let builder = snow::Builder::new(crate::params());
        let kp = builder.generate_keypair().unwrap();
        let mut private = [0u8; 32];
        private.copy_from_slice(&kp.private);
        assert_eq!(ServerKey::from_private(private).public().to_vec(), kp.public);
        assert!(!format!("{k:?}").contains(&key_hex(k.private())), "Debug never shows the private key");
    }

    #[test]
    fn hex_parsing() {
        let k = [0xabu8; 32];
        assert_eq!(parse_key_hex(&key_hex(&k)), Some(k));
        assert_eq!(parse_key_hex(&format!("  {}  ", key_hex(&k).to_uppercase())), Some(k));
        assert_eq!(parse_key_hex("abc"), None);
        assert_eq!(parse_key_hex(&"g".repeat(64)), None);
        assert_eq!(parse_key_hex(&"é".repeat(32)), None);
        assert!(ServerKey::from_file_text("# only a comment\n").is_err());
        assert!(ServerKey::from_file_text("nonsense").is_err());
    }
}
