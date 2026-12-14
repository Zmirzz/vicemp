//! Token-bucket rate limiter, driven by caller-supplied time (µs).

#[derive(Clone, Debug)]
pub struct TokenBucket {
    /// Tokens added per second.
    pub rate: f64,
    /// Most tokens held.
    pub burst: f64,
    tokens: f64,
    last_us: Option<u64>,
}

impl TokenBucket {
    /// A full bucket.
    pub fn new(rate: f64, burst: f64) -> Self {
        Self { rate, burst, tokens: burst, last_us: None }
    }

    fn refill(&mut self, now_us: u64) {
        if let Some(last) = self.last_us {
            let dt = now_us.saturating_sub(last) as f64 / 1e6;
            self.tokens = (self.tokens + dt * self.rate).min(self.burst);
        }
        self.last_us = Some(self.last_us.map_or(now_us, |l| l.max(now_us)));
    }

    /// Takes `cost` tokens if available.
    pub fn try_take(&mut self, now_us: u64, cost: f64) -> bool {
        self.refill(now_us);
        if self.tokens >= cost {
            self.tokens -= cost;
            true
        } else {
            false
        }
    }

    /// Takes whatever is available, up to `cost`. Returns whether it covered the full cost.
    pub fn take_up_to(&mut self, now_us: u64, cost: f64) -> bool {
        self.refill(now_us);
        let covered = self.tokens >= cost;
        self.tokens = (self.tokens - cost).max(0.0);
        covered
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_then_rate() {
        let mut b = TokenBucket::new(10.0, 5.0);
        assert!((0..5).all(|_| b.try_take(0, 1.0)));
        assert!(!b.try_take(0, 1.0));
        assert!(b.try_take(100_000, 1.0), "one token per 100 ms");
        assert!(!b.try_take(100_000, 1.0));
        assert!((0..5).all(|_| b.try_take(10_000_000, 1.0)), "refill capped at burst");
        assert!(!b.try_take(10_000_000, 1.0));
    }
}
