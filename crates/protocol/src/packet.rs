//! Packet framing and the unreliable messages that form a packet's body.
//!
//! Framing (header with `seq`/`ack`/`ack_bits` and a piggy-backed reliable part) is adapted from
//! ReVIvedMP `crates/revived-proto/src/packet.rs` (GPL-3.0-or-later), commit
//! 60ea182faa435df8e221008595c40b3746dcb779, and documented in `docs/protocol/wire.md`.

use crate::codec::{Error, Reader, Result, Writer};
use crate::event::{MAX_EVENT_LEN, net_id};
use crate::types::{NetId, PlayerId, TransformState};
use crate::{MAGIC, MAX_NAME, MAX_PACKET, MAX_REFUSE_TEXT, PROTOCOL_VERSION};

pub const HEADER_LEN: usize = 20;
/// Header flag: a reliable part follows the header.
pub const FLAG_RELIABLE: u8 = 1;
/// Most reliable events carried by one packet (and in flight per connection).
pub const MAX_RELIABLE_PER_PACKET: usize = 8;
/// Most entries in one Snapshot message; larger sets are split over several packets.
pub const MAX_SNAPSHOT_ENTRIES: usize = 16;
/// Most entity states in one StateUpdate.
pub const MAX_STATE_ENTRIES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Header {
    /// 0 before Welcome, then the server's session id.
    pub session: u32,
    pub seq: u16,
    /// Newest `seq` received from the peer.
    pub ack: u16,
    /// Which of the 32 packets before `ack` were received (bit 0 = `ack - 1`).
    pub ack_bits: u32,
}

/// Why the server refused a join.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RefuseReason {
    ProtocolMismatch = 1,
    GameBuildMismatch = 2,
    ClientVersion = 3,
    BadPassword = 4,
    ServerFull = 5,
    NameTaken = 6,
    BadName = 7,
    /// The player's name or address is on the server's ban list.
    Banned = 8,
    /// A server script turned the player away (the text says why).
    Refused = 9,
}

impl RefuseReason {
    fn from_wire(v: u8) -> Result<Self> {
        Ok(match v {
            1 => Self::ProtocolMismatch,
            2 => Self::GameBuildMismatch,
            3 => Self::ClientVersion,
            4 => Self::BadPassword,
            5 => Self::ServerFull,
            6 => Self::NameTaken,
            7 => Self::BadName,
            8 => Self::Banned,
            9 => Self::Refused,
            _ => return Err(Error::BadValue("refuse reason")),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapshotEntry {
    pub id: NetId,
    /// Milliseconds between the server receiving this state and the snapshot's `server_time_us`.
    pub age_ms: u16,
    pub state: TransformState,
}

/// The body of a packet. Kinds are listed in `docs/protocol/wire.md`.
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    /// c→s: ask to join.
    Hello {
        client_version: [u16; 3],
        name: String,
        /// First 8 bytes of the BLAKE3 of the original game executable (all zero: unknown).
        game_build: [u8; 8],
        /// `SHA-256(password ‖ salt)` once a Challenge gave a salt, else zero.
        password_proof: [u8; 32],
    },
    /// s→c: prove the password with this salt.
    Challenge { salt: [u8; 16] },
    /// s→c: joined. The header carries the session id from here on.
    Welcome { player: PlayerId, tick_rate: u8, server_time_us: u64, max_players: u16 },
    /// s→c: join refused.
    Refuse { reason: RefuseReason, text: String },
    /// c→s: states of entities this client owns.
    StateUpdate { client_time_us: u64, entries: Vec<(NetId, TransformState)> },
    /// s→c: newest states of entities in this client's interest.
    Snapshot { server_time_us: u64, entries: Vec<SnapshotEntry> },
    /// c→s: clock sync request (`t0` = client time at send).
    Ping { t0: u64 },
    /// s→c: `t0` echoed, `t1` = server time at reply.
    Pong { t0: u64, t1: u64 },
    /// Either way: no body, carries only the reliable part.
    Events,
    /// Either way: leaving.
    Bye { reason: u8 },
}

const K_HELLO: u8 = 1;
const K_CHALLENGE: u8 = 2;
const K_WELCOME: u8 = 3;
const K_REFUSE: u8 = 4;
const K_STATE: u8 = 5;
const K_SNAPSHOT: u8 = 6;
const K_PING: u8 = 7;
const K_PONG: u8 = 8;
const K_EVENTS: u8 = 9;
const K_BYE: u8 = 10;

impl Message {
    fn kind(&self) -> u8 {
        match self {
            Message::Hello { .. } => K_HELLO,
            Message::Challenge { .. } => K_CHALLENGE,
            Message::Welcome { .. } => K_WELCOME,
            Message::Refuse { .. } => K_REFUSE,
            Message::StateUpdate { .. } => K_STATE,
            Message::Snapshot { .. } => K_SNAPSHOT,
            Message::Ping { .. } => K_PING,
            Message::Pong { .. } => K_PONG,
            Message::Events => K_EVENTS,
            Message::Bye { .. } => K_BYE,
        }
    }

    fn encode_body(&self, w: &mut Writer) -> Result<()> {
        match self {
            Message::Hello { client_version, name, game_build, password_proof } => {
                client_version.iter().for_each(|v| w.u16(*v));
                w.str(name, MAX_NAME);
                w.bytes(game_build);
                w.bytes(password_proof);
            }
            Message::Challenge { salt } => w.bytes(salt),
            Message::Welcome { player, tick_rate, server_time_us, max_players } => {
                w.u16(player.0);
                w.u8(*tick_rate);
                w.u64(*server_time_us);
                w.u16(*max_players);
            }
            Message::Refuse { reason, text } => {
                w.u8(*reason as u8);
                w.str(text, MAX_REFUSE_TEXT);
            }
            Message::StateUpdate { client_time_us, entries } => {
                if entries.len() > MAX_STATE_ENTRIES {
                    return Err(Error::TooBig(entries.len()));
                }
                w.u64(*client_time_us);
                w.u8(entries.len() as u8);
                for (id, s) in entries {
                    w.u32(id.0);
                    s.encode(w);
                }
            }
            Message::Snapshot { server_time_us, entries } => {
                if entries.len() > MAX_SNAPSHOT_ENTRIES {
                    return Err(Error::TooBig(entries.len()));
                }
                w.u64(*server_time_us);
                w.u8(entries.len() as u8);
                for e in entries {
                    w.u32(e.id.0);
                    w.u16(e.age_ms);
                    e.state.encode(w);
                }
            }
            Message::Ping { t0 } => w.u64(*t0),
            Message::Pong { t0, t1 } => {
                w.u64(*t0);
                w.u64(*t1);
            }
            Message::Events => {}
            Message::Bye { reason } => w.u8(*reason),
        }
        Ok(())
    }

    fn decode_body(kind: u8, r: &mut Reader) -> Result<Self> {
        Ok(match kind {
            K_HELLO => Message::Hello {
                client_version: [r.u16()?, r.u16()?, r.u16()?],
                name: r.str(MAX_NAME)?,
                game_build: r.array()?,
                password_proof: r.array()?,
            },
            K_CHALLENGE => Message::Challenge { salt: r.array()? },
            K_WELCOME => {
                let player = match r.u16()? {
                    0 => return Err(Error::BadValue("player id 0")),
                    v => PlayerId(v),
                };
                let tick_rate = r.u8()?;
                if tick_rate == 0 {
                    return Err(Error::BadValue("tick rate 0"));
                }
                Message::Welcome { player, tick_rate, server_time_us: r.u64()?, max_players: r.u16()? }
            }
            K_REFUSE => Message::Refuse { reason: RefuseReason::from_wire(r.u8()?)?, text: r.str(MAX_REFUSE_TEXT)? },
            K_STATE => {
                let client_time_us = r.u64()?;
                let n = r.u8()? as usize;
                if n > MAX_STATE_ENTRIES {
                    return Err(Error::BadValue("too many state entries"));
                }
                let mut entries = Vec::with_capacity(n);
                for _ in 0..n {
                    entries.push((net_id(r)?, TransformState::decode(r)?));
                }
                Message::StateUpdate { client_time_us, entries }
            }
            K_SNAPSHOT => {
                let server_time_us = r.u64()?;
                let n = r.u8()? as usize;
                if n > MAX_SNAPSHOT_ENTRIES {
                    return Err(Error::BadValue("too many snapshot entries"));
                }
                let mut entries = Vec::with_capacity(n);
                for _ in 0..n {
                    entries.push(SnapshotEntry { id: net_id(r)?, age_ms: r.u16()?, state: TransformState::decode(r)? });
                }
                Message::Snapshot { server_time_us, entries }
            }
            K_PING => Message::Ping { t0: r.u64()? },
            K_PONG => Message::Pong { t0: r.u64()?, t1: r.u64()? },
            K_EVENTS => Message::Events,
            K_BYE => Message::Bye { reason: r.u8()? },
            k => return Err(Error::UnknownKind(k)),
        })
    }
}

/// One datagram: header, encoded reliable events with their sequence numbers, body.
#[derive(Clone, Debug, PartialEq)]
pub struct Packet {
    pub header: Header,
    /// `(rseq, encoded event)`; decode each with [`crate::Event::decode`] once delivered.
    pub reliable: Vec<(u16, Vec<u8>)>,
    pub msg: Message,
}

/// Bytes a reliable event adds to a packet (`rseq` + length + payload).
pub fn reliable_wire_len(event_len: usize) -> usize {
    4 + event_len
}

impl Packet {
    pub fn new(msg: Message) -> Self {
        Self { header: Header::default(), reliable: Vec::new(), msg }
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut w = Writer::new();
        w.u32(MAGIC);
        w.u16(PROTOCOL_VERSION);
        w.u8(self.msg.kind());
        w.u8(if self.reliable.is_empty() { 0 } else { FLAG_RELIABLE });
        w.u32(self.header.session);
        w.u16(self.header.seq);
        w.u16(self.header.ack);
        w.u32(self.header.ack_bits);
        if !self.reliable.is_empty() {
            if self.reliable.len() > MAX_RELIABLE_PER_PACKET {
                return Err(Error::TooBig(self.reliable.len()));
            }
            w.u8(self.reliable.len() as u8);
            for (rseq, ev) in &self.reliable {
                if ev.len() > MAX_EVENT_LEN {
                    return Err(Error::TooBig(ev.len()));
                }
                w.u16(*rseq);
                w.blob(ev);
            }
        }
        self.msg.encode_body(&mut w)?;
        if w.buf.len() > MAX_PACKET {
            return Err(Error::TooBig(w.buf.len()));
        }
        Ok(w.buf)
    }

    /// Decodes a datagram. Never panics; any malformed input is an [`Error`].
    pub fn decode(buf: &[u8]) -> Result<Self> {
        if buf.len() > MAX_PACKET {
            return Err(Error::TooBig(buf.len()));
        }
        let (kind, flags) = {
            let mut r = Reader::new(buf);
            if r.u32()? != MAGIC {
                return Err(Error::BadMagic);
            }
            let proto = r.u16()?;
            if proto != PROTOCOL_VERSION {
                return Err(Error::BadProtocol(proto));
            }
            (r.u8()?, r.u8()?)
        };
        let mut r = Reader::new(&buf[8..]);
        let header = Header { session: r.u32()?, seq: r.u16()?, ack: r.u16()?, ack_bits: r.u32()? };
        if flags & !FLAG_RELIABLE != 0 {
            return Err(Error::BadValue("header flags"));
        }
        let mut reliable = Vec::new();
        if flags & FLAG_RELIABLE != 0 {
            let n = r.u8()? as usize;
            if n == 0 || n > MAX_RELIABLE_PER_PACKET {
                return Err(Error::BadValue("reliable count"));
            }
            for _ in 0..n {
                let rseq = r.u16()?;
                reliable.push((rseq, r.blob(MAX_EVENT_LEN)?));
            }
        }
        let msg = Message::decode_body(kind, &mut r)?;
        r.finish()?;
        Ok(Packet { header, reliable, msg })
    }
}

/// Reads only the protocol version of a datagram that starts with our magic, so a server can
/// refuse a client on another version with a readable reason instead of silence.
pub fn peek_protocol(buf: &[u8]) -> Option<u16> {
    let mut r = Reader::new(buf);
    (r.u32().ok()? == MAGIC).then(|| r.u16().ok()).flatten()
}

/// Decodes a Refuse from **any** protocol version. The Refuse frame (20-byte header without a
/// reliable part, kind 4, reason `u8`, text `u8 len + utf8`) is frozen across versions so that a
/// client on another version learns why it was refused. Returns the sender's version, the raw
/// reason byte and the text.
pub fn decode_refuse_any_version(buf: &[u8]) -> Option<(u16, u8, String)> {
    let mut r = Reader::new(buf);
    if r.u32().ok()? != MAGIC {
        return None;
    }
    let proto = r.u16().ok()?;
    if r.u8().ok()? != K_REFUSE || r.u8().ok()? != 0 {
        return None;
    }
    r.take(12).ok()?;
    let reason = r.u8().ok()?;
    let text = r.str(MAX_REFUSE_TEXT).ok()?;
    Some((proto, reason, text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Event;

    fn samples() -> Vec<Message> {
        let s = TransformState::with_yaw([10.0, -20.0, 30.0], 1.0, [1.0, 2.0, 0.0]);
        vec![
            Message::Hello { client_version: [0, 1, 0], name: "a".into(), game_build: [1; 8], password_proof: [2; 32] },
            Message::Challenge { salt: [3; 16] },
            Message::Welcome { player: PlayerId(1), tick_rate: 20, server_time_us: 99, max_players: 32 },
            Message::Refuse { reason: RefuseReason::ServerFull, text: "full".into() },
            Message::StateUpdate { client_time_us: 5, entries: vec![(NetId(1), s)] },
            Message::Snapshot {
                server_time_us: 7,
                entries: (1..=MAX_SNAPSHOT_ENTRIES as u32).map(|i| SnapshotEntry { id: NetId(i), age_ms: 3, state: s }).collect(),
            },
            Message::Ping { t0: 1 },
            Message::Pong { t0: 1, t1: 2 },
            Message::Events,
            Message::Bye { reason: 1 },
        ]
    }

    #[test]
    fn round_trip_with_and_without_reliable_part() {
        let ev = Event::WorldTime { minutes: 1, ms_per_minute: 2 }.encode().unwrap();
        for msg in samples() {
            for reliable in [vec![], vec![(9u16, ev.clone()), (10, ev.clone())]] {
                let p = Packet { header: Header { session: 4, seq: 5, ack: 6, ack_bits: 7 }, reliable, msg: msg.clone() };
                let bytes = p.encode().unwrap();
                assert!(bytes.len() <= MAX_PACKET);
                assert_eq!(Packet::decode(&bytes).unwrap(), p);
            }
        }
    }

    #[test]
    fn largest_event_fits_in_an_events_packet() {
        let p = Packet { header: Header::default(), reliable: vec![(0, vec![0u8; MAX_EVENT_LEN])], msg: Message::Events };
        assert!(p.encode().is_ok());
    }

    #[test]
    fn decode_never_panics_on_truncations_and_flips() {
        let ev = Event::Weather { kind: 1 }.encode().unwrap();
        for msg in samples() {
            let p = Packet { header: Header::default(), reliable: vec![(1, ev.clone())], msg };
            let bytes = p.encode().unwrap();
            for n in 0..bytes.len() {
                let _ = Packet::decode(&bytes[..n]);
            }
            for i in 0..bytes.len() {
                for bit in 0..8 {
                    let mut b = bytes.clone();
                    b[i] ^= 1 << bit;
                    let _ = Packet::decode(&b);
                }
            }
        }
    }

    #[test]
    fn other_protocol_is_reported() {
        let mut bytes = Packet::new(Message::Events).encode().unwrap();
        bytes[4] = 99;
        assert_eq!(peek_protocol(&bytes), Some(99));
        assert_eq!(Packet::decode(&bytes), Err(Error::BadProtocol(99)));
        assert_eq!(peek_protocol(b"nope"), None);
    }

    #[test]
    fn refuse_is_readable_from_any_version() {
        let mut bytes =
            Packet::new(Message::Refuse { reason: RefuseReason::ProtocolMismatch, text: "update".into() }).encode().unwrap();
        bytes[4] = 7; // pretend it came from protocol 7
        assert_eq!(decode_refuse_any_version(&bytes), Some((7, 1, "update".into())));
        assert_eq!(decode_refuse_any_version(&Packet::new(Message::Events).encode().unwrap()), None);
    }
}
