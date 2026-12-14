//! Frames of the secure channel (message kinds 13, 14 and 15): the Noise handshake and the
//! encrypted datagrams that carry every other message. Only the byte layout lives here; the
//! cryptography and the session state are in `vicemp-secure`. Specification:
//! `docs/protocol/wire.md`, "Secure channel".
//!
//! Each frame starts like every ViceMP datagram, `magic u32`, `protocol u16`, `kind u8`,
//! `flags u8` (always 0 here), so [`crate::peek_protocol`] reads its version and a server can
//! still refuse a client on another version with the frozen Refuse frame.

use crate::codec::{Error, Reader, Result, Writer};
use crate::{MAGIC, PROTOCOL_VERSION};

/// c→s: the first Noise handshake message, padded to [`INIT_LEN`].
pub const K_HANDSHAKE_INIT: u8 = 13;
/// s→c: the second Noise handshake message and the session index.
pub const K_HANDSHAKE_REPLY: u8 = 14;
/// Either way: one encrypted, authenticated ViceMP packet.
pub const K_SEALED: u8 = 15;

/// `magic`, `protocol`, `kind`, `flags`.
pub const FRAME_PREFIX_LEN: usize = 8;
/// Bytes of the first Noise message of `Noise_NX_25519_ChaChaPoly_BLAKE2s` with an empty payload:
/// the client's ephemeral public key.
pub const NOISE_INIT_LEN: usize = 32;
/// Bytes of the second Noise message with an empty payload: the server's ephemeral public key
/// (32), its static public key encrypted (32 + 16 tag) and the empty payload's tag (16).
pub const NOISE_REPLY_LEN: usize = 96;
/// Exact size of a HandshakeInit datagram. The rest after the Noise message is zero padding, so
/// the reply ([`REPLY_LEN`]) is never larger than the request: no amplification.
pub const INIT_LEN: usize = 128;
/// Exact size of a HandshakeReply datagram.
pub const REPLY_LEN: usize = FRAME_PREFIX_LEN + 4 + 4 + NOISE_REPLY_LEN;
/// Header of a Sealed datagram: prefix, `u32 index`, `u64 nonce`.
pub const SEALED_HEADER_LEN: usize = FRAME_PREFIX_LEN + 4 + 8;
/// The authentication tag ChaCha20-Poly1305 adds.
pub const TAG_LEN: usize = 16;
/// What sealing adds to a packet: [`SEALED_HEADER_LEN`] + [`TAG_LEN`].
pub const SEAL_OVERHEAD: usize = SEALED_HEADER_LEN + TAG_LEN;

const _: () = assert!(REPLY_LEN <= INIT_LEN);
const INIT_PAD: usize = INIT_LEN - FRAME_PREFIX_LEN - 4 - NOISE_INIT_LEN;

/// Kind 13, c→s. `token` is the client's random tag for this attempt; the reply echoes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandshakeInit {
    pub token: u32,
    pub noise: [u8; NOISE_INIT_LEN],
}

/// Kind 14, s→c. `index` names the session in every Sealed datagram, both ways.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandshakeReply {
    pub token: u32,
    pub index: u32,
    pub noise: [u8; NOISE_REPLY_LEN],
}

/// The clear part of a Sealed datagram (kind 15).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SealedHeader {
    /// The session, as the server's HandshakeReply named it (never 0).
    pub index: u32,
    /// The sender's datagram counter: the AEAD nonce, and the replay window's sequence number.
    /// Never `u64::MAX`.
    pub nonce: u64,
}

fn prefix(w: &mut Writer, kind: u8) {
    w.u32(MAGIC);
    w.u16(PROTOCOL_VERSION);
    w.u8(kind);
    w.u8(0);
}

fn read_prefix(r: &mut Reader, kind: u8) -> Result<()> {
    if r.u32()? != MAGIC {
        return Err(Error::BadMagic);
    }
    let proto = r.u16()?;
    if proto != PROTOCOL_VERSION {
        return Err(Error::BadProtocol(proto));
    }
    let k = r.u8()?;
    if k != kind {
        return Err(Error::UnknownKind(k));
    }
    if r.u8()? != 0 {
        return Err(Error::BadValue("header flags"));
    }
    Ok(())
}

/// The protocol version and kind of any datagram that starts with the ViceMP magic.
pub fn frame_kind(buf: &[u8]) -> Option<(u16, u8)> {
    let mut r = Reader::new(buf);
    if r.u32().ok()? != MAGIC {
        return None;
    }
    Some((r.u16().ok()?, r.u8().ok()?))
}

impl HandshakeInit {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::new();
        prefix(&mut w, K_HANDSHAKE_INIT);
        w.u32(self.token);
        w.bytes(&self.noise);
        w.bytes(&[0; INIT_PAD]);
        debug_assert_eq!(w.buf.len(), INIT_LEN);
        w.buf
    }

    /// Exactly [`INIT_LEN`] bytes with zero padding; anything else is an error.
    pub fn decode(buf: &[u8]) -> Result<Self> {
        if buf.len() != INIT_LEN {
            return Err(Error::BadValue("handshake init length"));
        }
        let mut r = Reader::new(buf);
        read_prefix(&mut r, K_HANDSHAKE_INIT)?;
        let token = r.u32()?;
        let noise = r.array()?;
        if r.take(INIT_PAD)?.iter().any(|b| *b != 0) {
            return Err(Error::BadValue("handshake init padding"));
        }
        r.finish()?;
        Ok(Self { token, noise })
    }
}

impl HandshakeReply {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::new();
        prefix(&mut w, K_HANDSHAKE_REPLY);
        w.u32(self.token);
        w.u32(self.index);
        w.bytes(&self.noise);
        w.buf
    }

    pub fn decode(buf: &[u8]) -> Result<Self> {
        if buf.len() != REPLY_LEN {
            return Err(Error::BadValue("handshake reply length"));
        }
        let mut r = Reader::new(buf);
        read_prefix(&mut r, K_HANDSHAKE_REPLY)?;
        let token = r.u32()?;
        let index = r.u32()?;
        if index == 0 {
            return Err(Error::BadValue("session index 0"));
        }
        let noise = r.array()?;
        r.finish()?;
        Ok(Self { token, index, noise })
    }
}

impl SealedHeader {
    /// The [`SEALED_HEADER_LEN`] bytes that precede the ciphertext.
    pub fn encode(&self) -> [u8; SEALED_HEADER_LEN] {
        let mut w = Writer::new();
        prefix(&mut w, K_SEALED);
        w.u32(self.index);
        w.u64(self.nonce);
        let mut out = [0u8; SEALED_HEADER_LEN];
        out.copy_from_slice(&w.buf);
        out
    }

    /// Splits a Sealed datagram into its header and ciphertext (at least [`TAG_LEN`] bytes).
    pub fn decode(buf: &[u8]) -> Result<(Self, &[u8])> {
        if buf.len() > crate::MAX_DATAGRAM {
            return Err(Error::TooBig(buf.len()));
        }
        let mut r = Reader::new(buf);
        read_prefix(&mut r, K_SEALED)?;
        let index = r.u32()?;
        if index == 0 {
            return Err(Error::BadValue("session index 0"));
        }
        let nonce = r.u64()?;
        if nonce == u64::MAX {
            return Err(Error::BadValue("nonce"));
        }
        let ct = &buf[SEALED_HEADER_LEN..];
        if ct.len() < TAG_LEN {
            return Err(Error::Short);
        }
        Ok((Self { index, nonce }, ct))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_and_reply_is_not_larger_than_init() {
        let init = HandshakeInit { token: 7, noise: [3; NOISE_INIT_LEN] };
        let b = init.encode();
        assert_eq!(b.len(), INIT_LEN);
        assert_eq!(HandshakeInit::decode(&b).unwrap(), init);
        assert_eq!(frame_kind(&b), Some((PROTOCOL_VERSION, K_HANDSHAKE_INIT)));
        assert_eq!(crate::peek_protocol(&b), Some(PROTOCOL_VERSION));

        let reply = HandshakeReply { token: 7, index: 9, noise: [4; NOISE_REPLY_LEN] };
        let r = reply.encode();
        assert_eq!(r.len(), REPLY_LEN);
        assert!(r.len() <= b.len());
        assert_eq!(HandshakeReply::decode(&r).unwrap(), reply);

        let h = SealedHeader { index: 5, nonce: 1 << 40 };
        let mut s = h.encode().to_vec();
        s.extend_from_slice(&[1; TAG_LEN + 3]);
        let (back, ct) = SealedHeader::decode(&s).unwrap();
        assert_eq!((back, ct.len()), (h, TAG_LEN + 3));
    }

    #[test]
    fn bad_frames_are_errors() {
        let b = HandshakeInit { token: 1, noise: [0; NOISE_INIT_LEN] }.encode();
        let mut dirty = b.clone();
        dirty[INIT_LEN - 1] = 1;
        assert!(HandshakeInit::decode(&dirty).is_err(), "padding must be zero");
        assert!(HandshakeInit::decode(&b[..INIT_LEN - 1]).is_err(), "exact length");
        let mut flags = b.clone();
        flags[7] = 1;
        assert!(HandshakeInit::decode(&flags).is_err());
        let mut other = b.clone();
        other[4] = 99;
        assert_eq!(HandshakeInit::decode(&other), Err(Error::BadProtocol(99)));

        let mut s = SealedHeader { index: 1, nonce: u64::MAX }.encode().to_vec();
        s.extend_from_slice(&[0; TAG_LEN]);
        assert!(SealedHeader::decode(&s).is_err(), "nonce u64::MAX is never used");
        let mut s = SealedHeader { index: 0, nonce: 0 }.encode().to_vec();
        s.extend_from_slice(&[0; TAG_LEN]);
        assert!(SealedHeader::decode(&s).is_err(), "index 0 is never used");
        let s = SealedHeader { index: 1, nonce: 0 }.encode();
        assert_eq!(SealedHeader::decode(&s), Err(Error::Short), "no room for a tag");
    }
}
