//! Snapshot delta baselines: the quantised entity states each end holds, so the server can send
//! a [`vicemp_protocol::QDelta`] instead of a full state (wire spec, "Snapshot entries").
//!
//! - The server keeps a [`Baselines`] per client. It remembers the states each snapshot packet
//!   carried until the client acknowledges that packet (`ack`/`ack_bits`); the newest
//!   acknowledged state of an entity is its baseline. A delta names its baseline by the distance
//!   in packet sequence numbers, at most [`MAX_BASELINE_AGE`].
//! - The client keeps a [`SnapshotHistory`]: every state it resolved, by entity and packet, for
//!   long enough that any baseline the server may still use is there.
//!
//! The history is kept by entity id whether or not the entity is currently spawned, and the
//! server takes a baseline only from a packet the client acknowledged, that is one the client's
//! [`crate::Connection`] accepted. Every entry of such a packet was resolved (a full state
//! always is, a delta is when its own baseline was there), so by induction the baseline of every
//! delta the server sends is in the client's history. [`HistoryStats::missing`] counts the
//! exceptions, which the tests require to be zero.

use std::collections::{HashMap, VecDeque};

use vicemp_protocol::{EntryBody, MAX_BASELINE_AGE, NetId, QTransform, SnapshotEntry, TransformState};

use crate::seq::{seq_diff, seq_newer};

/// How many packets back the client keeps states. A delta reaches back at most
/// [`MAX_BASELINE_AGE`] from its own packet, and the connection accepts a packet at most 32
/// behind the newest, so 64 more than the limit leaves room to spare.
const KEEP: i32 = MAX_BASELINE_AGE as i32 + 64;
/// The client drops the history of entities it has not heard about this often (in packets).
const SWEEP_EVERY: u16 = 64;

/// Server side: one per client.
#[derive(Debug, Default)]
pub struct Baselines {
    /// Snapshot packets sent and not acknowledged yet, oldest first: `(seq, states)`.
    pending: VecDeque<(u16, Vec<(NetId, QTransform)>)>,
    /// Each entity's newest acknowledged state: `(seq, state)`.
    acked: HashMap<NetId, (u16, QTransform)>,
}

impl Baselines {
    pub fn new() -> Self {
        Self::default()
    }

    /// The entry for `state` in the packet that will be numbered `seq`: a delta when the client
    /// acknowledged a recent enough state of the entity and the delta is smaller, else the full
    /// state. Also returns the quantised state, to hand to [`Baselines::sent`] once the packet
    /// is really sent.
    pub fn entry(&self, seq: u16, id: NetId, age_ms: u16, state: &TransformState) -> (SnapshotEntry, QTransform) {
        let q = QTransform::quantise(state);
        let baseline = self
            .acked
            .get(&id)
            .map(|(s, b)| (seq_diff(seq, *s), b))
            .filter(|(d, _)| (1..=MAX_BASELINE_AGE as i32).contains(d))
            .map(|(d, b)| (d as u16, b));
        (SnapshotEntry { id, age_ms, body: EntryBody::best(&q, baseline) }, q)
    }

    /// Records the states a snapshot packet carried, once it is sent. Forgets what has become
    /// too old to serve as a baseline for any later packet.
    pub fn sent(&mut self, seq: u16, states: Vec<(NetId, QTransform)>) {
        let usable = |s: u16| (0..MAX_BASELINE_AGE as i32).contains(&seq_diff(seq, s));
        while self.pending.front().is_some_and(|(s, _)| !usable(*s)) {
            self.pending.pop_front();
        }
        self.acked.retain(|_, (s, _)| usable(*s));
        self.pending.push_back((seq, states));
    }

    /// The client acknowledged our packet `seq` (from `Connection::take_acked`). Packets that
    /// carried no snapshot are ignored.
    pub fn acked(&mut self, seq: u16) {
        let Some(i) = self.pending.iter().position(|(s, _)| *s == seq) else { return };
        let Some((_, states)) = self.pending.remove(i) else { return };
        for (id, q) in states {
            match self.acked.get(&id) {
                Some((s, _)) if !seq_newer(seq, *s) => {}
                _ => {
                    self.acked.insert(id, (seq, q));
                }
            }
        }
    }

    /// Keeps baselines only for entities `keep` accepts (the ones still in view). Dropping one
    /// is always safe: the entity is then sent in full.
    pub fn retain(&mut self, keep: impl Fn(&NetId) -> bool) {
        self.acked.retain(|id, _| keep(id));
    }

    /// Entities with an acknowledged baseline.
    pub fn len(&self) -> usize {
        self.acked.len()
    }

    pub fn is_empty(&self) -> bool {
        self.acked.is_empty()
    }
}

/// Counts of snapshot entries a client resolved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HistoryStats {
    pub full: u64,
    pub delta: u64,
    /// Deltas whose baseline was not in the history (or that left the bounds when applied):
    /// dropped. Zero unless the server breaks the protocol.
    pub missing: u64,
}

/// Client side: the states the server's deltas may refer to.
#[derive(Debug, Default)]
pub struct SnapshotHistory {
    states: HashMap<NetId, VecDeque<(u16, QTransform)>>,
    newest: Option<u16>,
    since_sweep: u16,
    pub stats: HistoryStats,
}

impl SnapshotHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves the entries of the snapshot packet numbered `seq` into `(id, age_ms, state)` and
    /// remembers each state as a possible baseline. Call it for every snapshot packet the
    /// connection accepts, in or out of order. An entry whose baseline is unknown is left out
    /// and counted in [`HistoryStats::missing`].
    pub fn resolve(&mut self, seq: u16, entries: &[SnapshotEntry]) -> Vec<(NetId, u16, TransformState)> {
        let newest = match self.newest {
            Some(n) if !seq_newer(seq, n) => n,
            _ => seq,
        };
        self.newest = Some(newest);
        let in_window = move |s: u16| (0..=KEEP).contains(&seq_diff(newest, s));
        let mut out = Vec::with_capacity(entries.len());
        for e in entries {
            let q = match e.body {
                EntryBody::Full(q) => {
                    self.stats.full += 1;
                    Some(q)
                }
                EntryBody::Delta { base, delta } => {
                    let at = seq.wrapping_sub(base as u16);
                    let found = self.states.get(&e.id).and_then(|h| h.iter().find(|(s, _)| *s == at));
                    let q = found.and_then(|(_, b)| delta.apply(b).ok());
                    if q.is_some() {
                        self.stats.delta += 1;
                    }
                    q
                }
            };
            let Some(q) = q else {
                self.stats.missing += 1;
                continue;
            };
            out.push((e.id, e.age_ms, q.to_state()));
            if in_window(seq) {
                let h = self.states.entry(e.id).or_default();
                h.retain(|(s, _)| *s != seq && in_window(*s));
                h.push_back((seq, q));
            }
        }
        self.since_sweep += 1;
        if self.since_sweep >= SWEEP_EVERY {
            self.since_sweep = 0;
            self.states.retain(|_, h| {
                h.retain(|(s, _)| in_window(*s));
                !h.is_empty()
            });
        }
        out
    }

    /// Entities with states kept.
    pub fn len(&self) -> usize {
        self.states.len()
    }

    pub fn is_empty(&self) -> bool {
        self.states.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn chance(&mut self, p: f64) -> bool {
            (self.next() >> 11) as f64 / (1u64 << 53) as f64 <= p
        }
    }

    fn walker(i: u32, t: f64) -> TransformState {
        let a = t * 0.3 + i as f64;
        TransformState::with_yaw(
            [100.0 * a.cos() + i as f64, 100.0 * a.sin(), 10.0],
            a as f32,
            [(-30.0 * a.sin()) as f32, (30.0 * a.cos()) as f32, 0.0],
        )
    }

    /// Server and client stores over a link that loses, reorders and delays packets and acks:
    /// every resolved state equals what the server quantised, no delta misses its baseline, and
    /// most entries are deltas.
    #[test]
    fn deltas_resolve_exactly_over_a_lossy_reordering_link() {
        let mut rng = Rng(0xfeed_beef_1234_5678);
        let (mut server, mut client) = (Baselines::new(), SnapshotHistory::new());
        // (due tick, seq, entries, the states the server recorded for them)
        type Datagram = (u32, u16, Vec<SnapshotEntry>, Vec<(NetId, QTransform)>);
        let mut in_flight: Vec<Datagram> = Vec::new();
        let mut acks: Vec<(u32, u16)> = Vec::new();
        let mut seq: u16 = 65_000; // wraps during the run
        let ids: Vec<NetId> = (1..=24).map(NetId).collect();
        let mut checked = 0;
        for tick in 0..3_000u32 {
            let t = tick as f64 * 0.05;
            // Each tick a varying subset goes out, split over packets of at most 8.
            let send: Vec<NetId> = ids.iter().copied().filter(|_| rng.chance(0.7)).collect();
            for chunk in send.chunks(8) {
                let mut entries = Vec::new();
                let mut states = Vec::new();
                for id in chunk {
                    let (e, q) = server.entry(seq, *id, 0, &walker(id.0, t));
                    entries.push(e);
                    states.push((*id, q));
                }
                server.sent(seq, states.clone());
                if !rng.chance(0.2) {
                    let delay = 1 + (rng.next() % 4) as u32; // 1-4 ticks: reordering
                    in_flight.push((tick + delay, seq, entries, states));
                }
                seq = seq.wrapping_add(1);
            }
            // Deliver what is due; the client acks what it accepted (the acks may be lost).
            let (due, later): (Vec<_>, Vec<_>) = in_flight.drain(..).partition(|p| p.0 <= tick);
            in_flight = later;
            for (_, s, entries, states) in due {
                let got = client.resolve(s, &entries);
                assert_eq!(got.len(), entries.len(), "every entry resolves");
                for ((id, _, st), (sid, q)) in got.iter().zip(&states) {
                    assert_eq!(id, sid);
                    assert_eq!(*st, q.to_state(), "bit-exact with what the server quantised");
                    checked += 1;
                }
                if !rng.chance(0.2) {
                    acks.push((tick + 1 + (rng.next() % 3) as u32, s));
                }
            }
            let (due, later): (Vec<_>, Vec<_>) = acks.drain(..).partition(|a| a.0 <= tick);
            acks = later;
            for (_, s) in due {
                server.acked(s);
            }
        }
        assert!(checked > 30_000, "{checked}");
        assert_eq!(client.stats.missing, 0);
        assert!(client.stats.delta > client.stats.full * 5, "{:?}", client.stats);
        assert!(server.len() <= ids.len());
        assert!(client.len() <= ids.len());
    }

    #[test]
    fn no_baseline_means_full_and_old_baselines_are_not_used() {
        let mut server = Baselines::new();
        let s = walker(1, 0.0);
        let (e, q) = server.entry(10, NetId(1), 0, &s);
        assert!(matches!(e.body, EntryBody::Full(_)));
        server.sent(10, vec![(NetId(1), q)]);
        server.acked(10);
        server.acked(10); // twice: harmless
        let (e, _) = server.entry(11, NetId(1), 0, &walker(1, 0.05));
        assert!(matches!(e.body, EntryBody::Delta { base: 1, .. }));
        let (e, _) = server.entry(10 + MAX_BASELINE_AGE + 1, NetId(1), 0, &walker(1, 0.05));
        assert!(matches!(e.body, EntryBody::Full(_)), "too old");
        server.sent(10 + MAX_BASELINE_AGE, vec![]);
        assert!(server.is_empty(), "forgotten once unusable");
        server.acked(10);
        assert!(server.is_empty());
    }

    #[test]
    fn a_delta_without_its_baseline_is_dropped_and_counted() {
        let mut server = Baselines::new();
        let mut client = SnapshotHistory::new();
        let (e, q) = server.entry(1, NetId(7), 0, &walker(7, 0.0));
        server.sent(1, vec![(NetId(7), q)]);
        server.acked(1); // a server that believes an ack the client never sent
        let (e2, _) = server.entry(2, NetId(7), 0, &walker(7, 0.05));
        assert!(client.resolve(2, &[e2]).is_empty());
        assert_eq!(client.stats.missing, 1);
        assert_eq!(client.resolve(1, &[e]).len(), 1, "the full state still resolves");
    }

    #[test]
    fn history_is_bounded() {
        let mut client = SnapshotHistory::new();
        for seq in 0..2_000u16 {
            let id = NetId(1 + (seq / 100) as u32); // a new entity every 100 packets
            let e = SnapshotEntry::full(id, 0, &walker(id.0, seq as f64));
            client.resolve(seq, &[e]);
            let kept: usize = client.states.values().map(|h| h.len()).sum();
            assert!(kept <= (KEEP as usize + 1) + SWEEP_EVERY as usize, "{kept}");
        }
        assert!(client.len() <= 3, "entities not heard of are swept: {}", client.len());
    }
}
