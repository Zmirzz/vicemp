//! Handing values read on the game thread to another thread without a lock.
//!
//! [`PlayerSlot`] is a sequence lock: the tick ([`PlayerSlot::publish`], one writer) bumps the
//! sequence to odd, stores, bumps it to even; a reader ([`PlayerSlot::read`]) retries until it
//! sees the same even sequence before and after. The writer never waits.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PlayerSample {
    pub pos: [f32; 3],
    pub rot: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PlayerReading {
    /// The latest sample, `None` before the first.
    pub sample: Option<PlayerSample>,
    /// Successful reads so far.
    pub reads: u64,
    /// Reads where the game returned no player (null reference).
    pub misses: u64,
}

#[derive(Default)]
pub struct PlayerSlot {
    seq: AtomicU64,
    vals: [AtomicU32; 6],
    reads: AtomicU64,
    misses: AtomicU64,
}

impl PlayerSlot {
    pub const fn new() -> Self {
        Self {
            seq: AtomicU64::new(0),
            vals: [const { AtomicU32::new(0) }; 6],
            reads: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        }
    }

    /// One writer only (the tick).
    pub fn publish(&self, s: &PlayerSample) {
        let seq = self.seq.load(Ordering::Relaxed);
        self.seq.store(seq.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        for (slot, v) in self.vals.iter().zip(s.pos.iter().chain(s.rot.iter())) {
            slot.store(v.to_bits(), Ordering::Relaxed);
        }
        self.seq.store(seq.wrapping_add(2), Ordering::Release);
        self.reads.fetch_add(1, Ordering::Relaxed);
    }

    pub fn miss(&self) {
        self.misses.fetch_add(1, Ordering::Relaxed);
    }

    pub fn read(&self) -> PlayerReading {
        let reads = self.reads.load(Ordering::Relaxed);
        let misses = self.misses.load(Ordering::Relaxed);
        loop {
            let before = self.seq.load(Ordering::Acquire);
            if before == 0 {
                return PlayerReading { sample: None, reads, misses };
            }
            if before % 2 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let v: [f32; 6] = std::array::from_fn(|i| f32::from_bits(self.vals[i].load(Ordering::Relaxed)));
            fence(Ordering::Acquire);
            if self.seq.load(Ordering::Relaxed) == before {
                let sample = PlayerSample { pos: [v[0], v[1], v[2]], rot: [v[3], v[4], v[5]] };
                return PlayerReading { sample: Some(sample), reads, misses };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_then_latest() {
        let s = PlayerSlot::new();
        assert_eq!(s.read(), PlayerReading::default());
        s.miss();
        let a = PlayerSample { pos: [1.0, 2.0, 3.0], rot: [4.0, 5.0, 6.0] };
        s.publish(&a);
        assert_eq!(s.read(), PlayerReading { sample: Some(a), reads: 1, misses: 1 });
    }

    #[test]
    fn a_reader_never_sees_a_torn_sample() {
        static S: PlayerSlot = PlayerSlot::new();
        let writer = std::thread::spawn(|| {
            for i in 1..=100_000u32 {
                let v = i as f32;
                S.publish(&PlayerSample { pos: [v; 3], rot: [v; 3] });
            }
        });
        for _ in 0..100_000 {
            if let Some(s) = S.read().sample {
                assert!(s.pos.iter().chain(s.rot.iter()).all(|&x| x == s.pos[0]), "torn: {s:?}");
            }
        }
        writer.join().unwrap();
        assert_eq!(S.read().sample.unwrap().pos, [100_000.0; 3]);
    }
}
