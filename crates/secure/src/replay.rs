//! A sliding replay window over 64-bit datagram counters, in the manner of RFC 6479: a ring of
//! 64-bit blocks, one bit per counter, where moving forward clears whole blocks. Datagrams may
//! arrive late or out of order (UDP), so any counter within [`REPLAY_WINDOW`] of the newest one
//! seen is accepted once; older ones, and any counter seen before, are refused.

const BLOCKS: usize = 16;
/// How far behind the newest counter a datagram may still arrive and be accepted. One block of
/// the ring is kept spare so that clearing for a new counter never clears one still in the window.
pub const REPLAY_WINDOW: u64 = (BLOCKS as u64 - 1) * 64;

#[derive(Clone, Debug, Default)]
pub struct ReplayWindow {
    /// The newest counter accepted, plus one; 0 before any.
    next: u64,
    bits: [u64; BLOCKS],
}

impl ReplayWindow {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether `n` may be accepted: newer than any seen, or within the window and not seen.
    /// Check before decrypting (cheap), and [`Self::mark`] only after the datagram authenticated,
    /// so forged datagrams never move the window.
    pub fn check(&self, n: u64) -> bool {
        if n == u64::MAX {
            return false;
        }
        if n >= self.next {
            return true;
        }
        if self.next - 1 - n >= REPLAY_WINDOW {
            return false;
        }
        self.bits[block(n)] & bit(n) == 0
    }

    /// Records `n` as seen. Call only after [`Self::check`] passed and the datagram authenticated.
    pub fn mark(&mut self, n: u64) {
        if n == u64::MAX {
            return;
        }
        if n >= self.next {
            let new_block = n / 64;
            if self.next == 0 || new_block - (self.next - 1) / 64 >= BLOCKS as u64 {
                self.bits = [0; BLOCKS];
            } else {
                let old_block = (self.next - 1) / 64;
                for b in old_block + 1..=new_block {
                    self.bits[(b % BLOCKS as u64) as usize] = 0;
                }
            }
            self.next = n + 1;
        }
        self.bits[block(n)] |= bit(n);
    }

    /// Checks `n` and marks it in one step (for callers that authenticated already).
    pub fn accept(&mut self, n: u64) -> bool {
        let ok = self.check(n);
        if ok {
            self.mark(n);
        }
        ok
    }
}

fn block(n: u64) -> usize {
    ((n / 64) % BLOCKS as u64) as usize
}

fn bit(n: u64) -> u64 {
    1 << (n % 64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_order_and_duplicates() {
        let mut w = ReplayWindow::new();
        for n in 0..5000 {
            assert!(w.accept(n), "{n}");
            assert!(!w.accept(n), "{n} twice");
        }
    }

    #[test]
    fn out_of_order_within_the_window_once() {
        let mut w = ReplayWindow::new();
        assert!(w.accept(100));
        assert!(w.accept(5));
        assert!(w.accept(99));
        assert!(!w.accept(5));
        assert!(!w.accept(99));
        assert!(w.accept(0));
        assert!(w.accept(101));
    }

    #[test]
    fn too_old_is_refused_and_big_jumps_clear_the_ring() {
        let mut w = ReplayWindow::new();
        assert!(w.accept(10_000));
        assert!(!w.accept(10_000 - REPLAY_WINDOW - 1));
        assert!(!w.accept(10_000 - REPLAY_WINDOW));
        assert!(w.accept(10_000 - REPLAY_WINDOW + 1), "the oldest counter still in the window");
        // A jump of more than the ring leaves nothing marked from before.
        assert!(w.accept(1_000_000));
        assert!(w.accept(1_000_000 - 1));
        assert!(!w.accept(10_000));
        assert!(!w.check(u64::MAX));
    }

    /// Against a set of everything ever accepted: the window never accepts a counter twice, and
    /// accepts every new counter within REPLAY_WINDOW of the newest.
    #[test]
    fn matches_a_model_on_shuffled_input() {
        let mut w = ReplayWindow::new();
        let mut seen = std::collections::HashSet::new();
        let mut newest: Option<u64> = None;
        let mut seed = 0x1234_5678_9abc_def0u64;
        for i in 0..200_000u64 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            // Mostly forward with jitter, sometimes far back, sometimes a big jump.
            let base = i * 2;
            let n = match seed % 10 {
                0 => base.saturating_sub(seed >> 54),
                1 => base + (seed >> 52),
                _ => base.saturating_sub((seed >> 56) % 64) + (seed >> 60),
            };
            let fresh = !seen.contains(&n);
            let in_window = newest.is_none_or(|m| n > m || m - n < REPLAY_WINDOW);
            let ok = w.accept(n);
            if ok {
                assert!(fresh, "{n} accepted twice");
                seen.insert(n);
                newest = Some(newest.map_or(n, |m| m.max(n)));
            } else {
                assert!(!fresh || !in_window, "{n} refused but new and within the window (newest {newest:?})");
            }
        }
    }
}
