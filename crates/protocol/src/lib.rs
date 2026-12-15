//! ViceMP wire protocol, version 4. Specification: `docs/protocol/wire.md`.
//!
//! Every function here is pure: encode to bytes, decode from bytes. Decoding treats every byte
//! as untrusted and returns an [`Error`] for anything malformed, out of range or unknown; it never
//! panics. Sequencing, acknowledgement and reliable delivery live in `vicemp-transport`.

pub mod codec;
pub mod event;
pub mod packet;
pub mod secure;
pub mod snapshot;
pub mod types;

pub use codec::{Error, Result};
pub use event::{Event, MAX_CHAT, MAX_EVENT_LEN, MAX_HEALTH, MAX_PING_ENTRIES, MAX_SAY, MAX_WEAPON_AMOUNT, Vitals, leave_reason};
pub use packet::{
    HEADER_LEN, Header, MAX_RELIABLE_PER_PACKET, MAX_SERVER_NAME, MAX_SNAPSHOT_ENTRIES, MAX_STATE_ENTRIES, Message, Packet,
    QUERY_LEN, RefuseReason, ServerInfo, decode_info_any_version, decode_query_any_version, decode_refuse_any_version,
    peek_protocol, reliable_wire_len,
};
pub use snapshot::{EntryBody, MAX_BASELINE_AGE, QDelta, QTransform, SnapshotEntry, UNCOMPRESSED_ENTRY_LEN};
pub use types::{EntityKind, MAX_COORD, MAX_SPEED, NetId, Owner, PlayerId, TransformState, WorldId, state_flags};

/// `'VMP1'` little-endian.
pub const MAGIC: u32 = u32::from_le_bytes(*b"VMP1");
/// Bumped on any change older peers cannot read. Client and server refuse another version.
pub const PROTOCOL_VERSION: u16 = 5;
/// Largest datagram, bytes. Below common path MTUs once IP/UDP headers are added.
pub const MAX_DATAGRAM: usize = 1200;
/// Largest packet (header, reliable part and message), bytes: what still fits in one datagram
/// once the secure channel has sealed it ([`secure::SEAL_OVERHEAD`]).
pub const MAX_PACKET: usize = MAX_DATAGRAM - secure::SEAL_OVERHEAD;
pub const MAX_NAME: usize = 32;
pub const MAX_REFUSE_TEXT: usize = 200;

/// `SHA-256(password ‖ salt)`: the proof a client sends for a password-protected server. The
/// server never sends the password and each Challenge salt is fresh, so a captured proof cannot be
/// replayed for a later join. It travels inside the secure channel, so only the server sees it;
/// the server can still try passwords against it offline (see SECURITY.md).
pub fn password_proof(password: &str, salt: &[u8; 16]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(password.as_bytes());
    h.update(salt);
    h.finalize().into()
}

/// Parses the 16 hex digits used to name a game build (the BLAKE3 prefix of the original
/// executable) into the 8 bytes sent in Hello.
pub fn parse_build_id(hex: &str) -> Option<[u8; 8]> {
    if hex.len() != 16 {
        return None;
    }
    let mut out = [0u8; 8];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

pub fn format_build_id(id: &[u8; 8]) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_id_round_trip() {
        let id = parse_build_id("b99f876b74d4a77f").unwrap();
        assert_eq!(id, [0xb9, 0x9f, 0x87, 0x6b, 0x74, 0xd4, 0xa7, 0x7f]);
        assert_eq!(format_build_id(&id), "b99f876b74d4a77f");
        assert!(parse_build_id("xyz").is_none());
        assert!(parse_build_id("b99f876b74d4a77g").is_none());
    }

    #[test]
    fn password_proof_depends_on_salt() {
        assert_ne!(password_proof("pw", &[0; 16]), password_proof("pw", &[1; 16]));
        assert_eq!(password_proof("pw", &[1; 16]), password_proof("pw", &[1; 16]));
    }
}
