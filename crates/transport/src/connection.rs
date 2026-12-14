//! `Connection`: one end of a peer link, with no I/O and no clock of its own.
//!
//! Ported from ReVIvedMP `crates/revived-net/src/conn.rs` (GPL-3.0-or-later), commit
//! 60ea182faa435df8e221008595c40b3746dcb779. Changes from upstream:
//! - reliable events are opaque encoded bytes, so the transport does not depend on the set of
//!   gameplay events (upstream's priority list of gameplay events is gone: plain FIFO);
//! - the receive window is bounded to what the sender may have in flight, and the out-of-order
//!   buffer is capped, so a hostile peer cannot grow it;
//! - the outgoing queue is capped ([`MAX_QUEUED`]): overflowing it is reported to the caller,
//!   which drops the peer, instead of buffering without limit.

use std::collections::{BTreeMap, VecDeque};

use vicemp_protocol::{HEADER_LEN, Header, MAX_PACKET, MAX_RELIABLE_PER_PACKET, Message, Packet, reliable_wire_len};

use crate::seq::{seq_diff, seq_newer};

/// Sent packets remembered for acks; covers `ack_bits` (32) with slack.
const SENT_WINDOW: usize = 256;
/// Reliable events waiting to go out before [`Connection::send_event`] reports overflow.
pub const MAX_QUEUED: usize = 1024;
/// Largest distance ahead of the next expected `rseq` that is buffered. A well-behaved sender
/// never has more than [`MAX_RELIABLE_PER_PACKET`] in flight.
const RECV_WINDOW: i32 = MAX_RELIABLE_PER_PACKET as i32 * 4;

#[derive(Clone, Copy, Default)]
struct Sent {
    seq: u16,
    valid: bool,
    rseqs: [u16; MAX_RELIABLE_PER_PACKET],
    count: u8,
}

/// What an incoming packet turned into.
#[derive(Clone, Debug, PartialEq)]
pub struct Received {
    pub msg: Message,
    /// Encoded reliable events now deliverable, in order (possibly from earlier packets that were
    /// waiting on a gap). Decode with `vicemp_protocol::Event::decode`.
    pub events: Vec<Vec<u8>>,
    /// False if a newer packet already arrived: newest-wins messages should then be ignored or
    /// fed to something that orders by time.
    pub newest: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub sent: u64,
    pub received: u64,
    pub duplicates: u64,
    pub stale: u64,
    pub acked: u64,
    pub events_sent: u64,
    pub events_delivered: u64,
}

/// The reliable queue is full: the peer is not acking. Callers drop the connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueFull;

pub struct Connection {
    pub session: u32,
    next_seq: u16,
    sent: Box<[Sent; SENT_WINDOW]>,
    remote_seq: Option<u16>,
    recv_bits: u32,
    next_rseq: u16,
    in_flight: VecDeque<(u16, Vec<u8>)>,
    queued: VecDeque<Vec<u8>>,
    next_expected_rseq: u16,
    early: BTreeMap<u16, Vec<u8>>,
    /// Our packets the peer acknowledged since [`Connection::take_acked`] last ran, oldest first,
    /// at most [`SENT_WINDOW`] (older ones are forgotten).
    acked: VecDeque<u16>,
    pub stats: Stats,
}

impl Connection {
    pub fn new(session: u32) -> Self {
        Self {
            session,
            next_seq: 0,
            sent: Box::new([Sent::default(); SENT_WINDOW]),
            remote_seq: None,
            recv_bits: 0,
            next_rseq: 0,
            in_flight: VecDeque::new(),
            queued: VecDeque::new(),
            next_expected_rseq: 0,
            early: BTreeMap::new(),
            acked: VecDeque::new(),
            stats: Stats::default(),
        }
    }

    /// Queues an encoded reliable event. It rides in every packet until acked.
    pub fn send_event(&mut self, encoded: Vec<u8>) -> Result<(), QueueFull> {
        if self.queued.len() >= MAX_QUEUED {
            return Err(QueueFull);
        }
        self.queued.push_back(encoded);
        self.fill_in_flight();
        Ok(())
    }

    /// The sequence number the next [`Connection::build`] will give its packet, so a sender can
    /// refer to it inside the body (snapshot deltas name their baseline by packet distance).
    pub fn next_seq(&self) -> u16 {
        self.next_seq
    }

    /// Sequence numbers of our packets the peer acknowledged since the last call, each once,
    /// oldest acknowledgement first. Kept for at most the last 256 acknowledgements, so a caller
    /// that never asks loses nothing but memory it never grows.
    pub fn take_acked(&mut self) -> Vec<u16> {
        self.acked.drain(..).collect()
    }

    /// True once any packet from the peer has been taken in.
    pub fn heard_from_peer(&self) -> bool {
        self.remote_seq.is_some()
    }

    /// Reliable events not yet acked, in flight or queued.
    pub fn unacked_events(&self) -> usize {
        self.in_flight.len() + self.queued.len()
    }

    /// True if a packet should go out even with nothing else to say (events waiting).
    pub fn has_pending_events(&self) -> bool {
        !self.in_flight.is_empty()
    }

    fn fill_in_flight(&mut self) {
        while self.in_flight.len() < MAX_RELIABLE_PER_PACKET {
            let Some(ev) = self.queued.pop_front() else { break };
            self.in_flight.push_back((self.next_rseq, ev));
            self.next_rseq = self.next_rseq.wrapping_add(1);
            self.stats.events_sent += 1;
        }
    }

    fn header(&self, seq: u16) -> Header {
        Header {
            session: self.session,
            seq,
            ack: self.remote_seq.unwrap_or(u16::MAX),
            ack_bits: if self.remote_seq.is_some() { self.recv_bits } else { 0 },
        }
    }

    /// Builds the next outgoing packet around `msg`, with acks and every in-flight event that
    /// fits beside the body.
    pub fn build(&mut self, msg: Message) -> Packet {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        let mut p = Packet { header: self.header(seq), reliable: Vec::new(), msg };
        let base = p.encode().map(|b| b.len()).unwrap_or(MAX_PACKET);
        // +1: the reliable part's count byte.
        let mut room = MAX_PACKET.saturating_sub(base.max(HEADER_LEN) + 1);
        let mut rec = Sent { seq, valid: true, ..Default::default() };
        for (rseq, ev) in &self.in_flight {
            let n = reliable_wire_len(ev.len());
            if n > room {
                break;
            }
            room -= n;
            rec.rseqs[rec.count as usize] = *rseq;
            rec.count += 1;
            p.reliable.push((*rseq, ev.clone()));
        }
        self.sent[seq as usize % SENT_WINDOW] = rec;
        self.stats.sent += 1;
        p
    }

    /// A packet numbered `ahead` past the next one, built without touching any state: for a
    /// parting Bye sent while the connection is being torn down.
    pub fn build_detached(&self, msg: Message, ahead: u16) -> Packet {
        Packet { header: self.header(self.next_seq.wrapping_add(ahead)), reliable: Vec::new(), msg }
    }

    /// Takes in a packet from the peer. `None` for a duplicate or a packet too old to place.
    pub fn receive(&mut self, p: Packet) -> Option<Received> {
        self.stats.received += 1;
        self.process_acks(p.header.ack, p.header.ack_bits);

        let seq = p.header.seq;
        let newest = match self.remote_seq {
            None => {
                self.remote_seq = Some(seq);
                self.recv_bits = 0;
                true
            }
            Some(r) if seq_newer(seq, r) => {
                let d = seq_diff(seq, r) as u32;
                self.recv_bits = if d > 32 { 0 } else { (((self.recv_bits as u64) << d) | (1u64 << (d - 1))) as u32 };
                self.remote_seq = Some(seq);
                true
            }
            Some(r) if seq == r => {
                self.stats.duplicates += 1;
                return None;
            }
            Some(r) => {
                let d = seq_diff(r, seq) as u32;
                if d > 32 {
                    self.stats.stale += 1;
                    return None;
                }
                let bit = 1u32 << (d - 1);
                if self.recv_bits & bit != 0 {
                    self.stats.duplicates += 1;
                    return None;
                }
                self.recv_bits |= bit;
                false
            }
        };

        for (rseq, ev) in p.reliable {
            let ahead = seq_diff(rseq, self.next_expected_rseq);
            if (0..RECV_WINDOW).contains(&ahead) {
                self.early.entry(rseq).or_insert(ev);
            }
        }
        let mut events = Vec::new();
        while let Some(ev) = self.early.remove(&self.next_expected_rseq) {
            events.push(ev);
            self.next_expected_rseq = self.next_expected_rseq.wrapping_add(1);
        }
        self.stats.events_delivered += events.len() as u64;
        Some(Received { msg: p.msg, events, newest })
    }

    fn process_acks(&mut self, ack: u16, bits: u32) {
        let mut ack_one = |s: u16| {
            let slot = &mut self.sent[s as usize % SENT_WINDOW];
            if slot.valid && slot.seq == s {
                slot.valid = false;
                self.stats.acked += 1;
                if self.acked.len() == SENT_WINDOW {
                    self.acked.pop_front();
                }
                self.acked.push_back(s);
                let acked = &slot.rseqs[..slot.count as usize];
                self.in_flight.retain(|(r, _)| !acked.contains(r));
            }
        };
        ack_one(ack);
        for i in 0..32 {
            if bits & (1 << i) != 0 {
                ack_one(ack.wrapping_sub(i + 1));
            }
        }
        self.fill_in_flight();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vicemp_protocol::{Event, PlayerId};

    fn ping(c: &mut Connection) -> Packet {
        c.build(Message::Ping { t0: 0 })
    }

    fn leave(id: u16) -> Vec<u8> {
        Event::PlayerLeft { id: PlayerId(id), reason: 1 }.encode().unwrap()
    }

    #[test]
    fn acks_and_bits_track_what_arrived() {
        let (mut a, mut b) = (Connection::new(9), Connection::new(9));
        let p0 = ping(&mut a);
        let _lost = ping(&mut a);
        let p2 = ping(&mut a);
        assert!(b.receive(p0).unwrap().newest);
        assert!(b.receive(p2).unwrap().newest);
        let reply = ping(&mut b);
        assert_eq!(reply.header.ack, 2);
        assert_eq!(reply.header.ack_bits, 0b10, "seq 0 arrived, seq 1 didn't");
        a.receive(reply);
        assert_eq!(a.stats.acked, 2);
    }

    #[test]
    fn acknowledged_packets_are_reported_once() {
        let (mut a, mut b) = (Connection::new(0), Connection::new(0));
        assert_eq!(a.next_seq(), 0);
        let p0 = ping(&mut a);
        let _lost = ping(&mut a);
        let p2 = ping(&mut a);
        assert_eq!(a.next_seq(), 3);
        b.receive(p0);
        b.receive(p2);
        let reply = ping(&mut b);
        a.receive(reply.clone());
        assert_eq!(a.take_acked(), vec![2, 0]);
        a.receive(Packet { header: Header { seq: 1, ..reply.header }, ..reply });
        assert!(a.take_acked().is_empty(), "acknowledged before: not reported again");
        // A caller that never asks keeps a bounded log.
        for _ in 0..600 {
            let p = ping(&mut a);
            b.receive(p);
            a.receive(ping(&mut b));
        }
        assert_eq!(a.take_acked().len(), SENT_WINDOW);
    }

    #[test]
    fn duplicates_and_late_packets() {
        let (mut a, mut b) = (Connection::new(0), Connection::new(0));
        let p: Vec<_> = (0..40).map(|_| ping(&mut a)).collect();
        assert!(b.receive(p[5].clone()).unwrap().newest);
        assert!(b.receive(p[5].clone()).is_none());
        assert!(!b.receive(p[4].clone()).unwrap().newest);
        b.receive(p[39].clone()).unwrap();
        assert!(b.receive(p[6].clone()).is_none(), "33 behind: too old to place");
    }

    #[test]
    fn events_resend_until_acked_then_stop() {
        let (mut a, mut b) = (Connection::new(0), Connection::new(0));
        a.send_event(leave(3)).unwrap();
        let lost = ping(&mut a);
        let p = ping(&mut a);
        assert_eq!(p.reliable, lost.reliable, "resent while unacked");
        assert_eq!(b.receive(p).unwrap().events, vec![leave(3)]);
        assert!(b.receive(lost).unwrap().events.is_empty(), "late copy not delivered twice");
        a.receive(ping(&mut b));
        assert_eq!(a.unacked_events(), 0);
        assert!(ping(&mut a).reliable.is_empty());
    }

    #[test]
    fn in_order_delivery_across_a_gap() {
        let (mut a, mut b) = (Connection::new(0), Connection::new(0));
        for i in 1..=12 {
            a.send_event(leave(i)).unwrap();
        }
        // First packet carries 8 events and is lost; acks for the next ones never come back, so
        // every packet keeps carrying the same 8 until the receiver acks.
        let _lost = ping(&mut a);
        let p = ping(&mut a);
        let got = b.receive(p).unwrap().events;
        assert_eq!(got.len(), 8);
        a.receive(ping(&mut b));
        let got2 = b.receive(ping(&mut a)).unwrap().events;
        assert_eq!(got2, (9..=12).map(leave).collect::<Vec<_>>());
    }

    #[test]
    fn far_ahead_events_are_not_buffered() {
        let mut b = Connection::new(0);
        let p = Packet { header: Header::default(), reliable: vec![(5000, leave(1))], msg: Message::Events };
        assert!(b.receive(p).unwrap().events.is_empty());
        assert!(b.early.is_empty());
    }

    #[test]
    fn queue_overflow_is_reported() {
        let mut a = Connection::new(0);
        for _ in 0..(MAX_QUEUED + MAX_RELIABLE_PER_PACKET) {
            a.send_event(leave(1)).unwrap();
        }
        assert_eq!(a.send_event(leave(1)), Err(QueueFull));
    }

    #[test]
    fn packet_never_exceeds_limit() {
        let mut a = Connection::new(0);
        for _ in 0..20 {
            a.send_event(vec![0u8; vicemp_protocol::MAX_EVENT_LEN]).unwrap();
        }
        let p = ping(&mut a);
        assert_eq!(p.reliable.len(), 1);
        assert!(p.encode().unwrap().len() <= MAX_PACKET);
    }
}
