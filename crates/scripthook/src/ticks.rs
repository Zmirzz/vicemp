//! Counting ticks without blocking the game thread.
//!
//! The tick side only does atomic stores ([`TickCounter::record`]); another thread reads
//! [`TickCounter::snapshot`] and turns two snapshots into a report ([`TickSnapshot::since`]).
//! Nothing here allocates, locks or panics on the tick side.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

#[derive(Default)]
pub struct TickCounter {
    count: AtomicU64,
    thread: AtomicU32,
    moves: AtomicU64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TickSnapshot {
    /// Ticks since the plugin registered.
    pub count: u64,
    /// The OS thread id of the latest tick (0 before the first).
    pub thread: u32,
    /// How many times the tick arrived on a different thread than the one before.
    pub moves: u64,
}

impl TickCounter {
    pub const fn new() -> Self {
        Self { count: AtomicU64::new(0), thread: AtomicU32::new(0), moves: AtomicU64::new(0) }
    }

    /// Called from the tick. Ticks never run concurrently (the host runs one at a time), so
    /// plain swaps are enough.
    pub fn record(&self, thread: u32) {
        let previous = self.thread.swap(thread, Ordering::Relaxed);
        if previous != 0 && previous != thread {
            self.moves.fetch_add(1, Ordering::Relaxed);
        }
        self.count.fetch_add(1, Ordering::Release);
    }

    pub fn snapshot(&self) -> TickSnapshot {
        let count = self.count.load(Ordering::Acquire);
        TickSnapshot { count, thread: self.thread.load(Ordering::Relaxed), moves: self.moves.load(Ordering::Relaxed) }
    }
}

/// Ticks between two snapshots.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TickReport {
    pub ticks: u64,
    pub per_second: f64,
    pub thread: u32,
    pub moves: u64,
}

impl TickSnapshot {
    /// The report for the `elapsed` time from `earlier` to `self`.
    pub fn since(&self, earlier: &TickSnapshot, elapsed: Duration) -> TickReport {
        let ticks = self.count.saturating_sub(earlier.count);
        let secs = elapsed.as_secs_f64();
        TickReport {
            ticks,
            per_second: if secs > 0.0 { ticks as f64 / secs } else { 0.0 },
            thread: self.thread,
            moves: self.moves.saturating_sub(earlier.moves),
        }
    }
}

impl std::fmt::Display for TickReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ticks ({:.1}/s), thread {}, moved {} time(s)", self.ticks, self.per_second, self.thread, self.moves)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_ticks_and_thread_moves() {
        let c = TickCounter::new();
        assert_eq!(c.snapshot(), TickSnapshot::default());
        c.record(10);
        c.record(10);
        c.record(20);
        c.record(20);
        c.record(10);
        assert_eq!(c.snapshot(), TickSnapshot { count: 5, thread: 10, moves: 2 });
    }

    #[test]
    fn reports_between_snapshots() {
        let c = TickCounter::new();
        c.record(1);
        let a = c.snapshot();
        for _ in 0..299 {
            c.record(1);
        }
        c.record(2);
        let r = c.snapshot().since(&a, Duration::from_secs(10));
        assert_eq!(r.ticks, 300);
        assert!((r.per_second - 30.0).abs() < 1e-9);
        assert_eq!((r.thread, r.moves), (2, 1));
        assert_eq!(r.to_string(), "300 ticks (30.0/s), thread 2, moved 1 time(s)");
        assert_eq!(a.since(&a, Duration::ZERO).per_second, 0.0);
    }

    #[test]
    fn records_from_another_thread() {
        static C: TickCounter = TickCounter::new();
        std::thread::spawn(|| {
            for _ in 0..1000 {
                C.record(7);
            }
        })
        .join()
        .unwrap();
        assert_eq!(C.snapshot().count, 1000);
    }
}
