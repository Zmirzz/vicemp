//! NTP-style clock sync from Ping/Pong: the lowest round trip of the last 8 samples wins.
//! From ReVIvedMP `crates/revived-net/src/clock.rs` (GPL-3.0-or-later), commit 60ea182f.

use std::collections::VecDeque;

const SAMPLES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    pub rtt_us: u64,
    /// Server clock minus local clock, µs.
    pub offset_us: i64,
}

#[derive(Default, Debug, Clone)]
pub struct ClockSync {
    samples: VecDeque<Sample>,
}

impl ClockSync {
    pub fn new() -> Self {
        Self::default()
    }

    /// `t0` local time the Ping left, `t1` server time in the Pong, `t3` local time the Pong
    /// arrived. A Pong from before a local clock jump (`t3 < t0`) is ignored.
    pub fn add(&mut self, t0: u64, t1: u64, t3: u64) {
        if t3 < t0 {
            return;
        }
        let rtt_us = t3 - t0;
        let mid = t0 as i128 + rtt_us as i128 / 2;
        let offset_us = (t1 as i128 - mid).clamp(i64::MIN as i128, i64::MAX as i128) as i64;
        if self.samples.len() == SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back(Sample { rtt_us, offset_us });
    }

    pub fn best(&self) -> Option<Sample> {
        self.samples.iter().copied().min_by_key(|s| s.rtt_us)
    }

    /// The server's clock now, given the local clock. `None` before the first Pong.
    pub fn server_time(&self, local_us: u64) -> Option<u64> {
        let s = self.best()?;
        Some((local_us as i64).saturating_add(s.offset_us).max(0) as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symmetric_path_gives_exact_offset() {
        let mut c = ClockSync::new();
        assert!(c.server_time(0).is_none());
        c.add(1_000_000, 1_000_000 + 5_000_000 + 40_000, 1_080_000);
        assert_eq!(c.best().unwrap(), Sample { rtt_us: 80_000, offset_us: 5_000_000 });
        assert_eq!(c.server_time(2_000_000), Some(7_000_000));
    }

    #[test]
    fn lowest_rtt_wins_and_backwards_clock_ignored() {
        let mut c = ClockSync::new();
        c.add(0, 5_010_000, 20_000);
        for i in 1..=7u64 {
            let t0 = i * 1_000_000;
            c.add(t0, t0 + 5_010_000, t0 + 200_000);
        }
        assert_eq!(c.best().unwrap().offset_us, 5_000_000);
        c.add(10, 0, 5);
        assert_eq!(c.best().unwrap().offset_us, 5_000_000);
    }
}
