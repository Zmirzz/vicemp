//! A smoothed round-trip time, as TCP keeps it (RFC 6298 §2, SRTT with gain 1/8): the first sample
//! is taken as is, and each later one moves the estimate an eighth of the way toward it.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RttEstimator {
    srtt_us: Option<f64>,
}

impl RttEstimator {
    pub fn new() -> Self {
        Self::default()
    }

    /// One measured round trip, µs.
    pub fn sample(&mut self, rtt_us: u64) {
        let r = rtt_us as f64;
        self.srtt_us = Some(match self.srtt_us {
            None => r,
            Some(s) => s + (r - s) / 8.0,
        });
    }

    /// The smoothed round trip, µs; `None` before the first sample.
    pub fn srtt_us(&self) -> Option<u64> {
        self.srtt_us.map(|s| s.round() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_sample_then_an_eighth_of_the_way() {
        let mut r = RttEstimator::new();
        assert_eq!(r.srtt_us(), None);
        r.sample(80_000);
        assert_eq!(r.srtt_us(), Some(80_000));
        r.sample(160_000);
        assert_eq!(r.srtt_us(), Some(90_000));
    }

    #[test]
    fn one_slow_sample_barely_moves_it_and_a_new_path_is_reached() {
        let mut r = RttEstimator::new();
        for _ in 0..20 {
            r.sample(60_000);
        }
        r.sample(460_000);
        assert_eq!(r.srtt_us(), Some(110_000));
        for _ in 0..40 {
            r.sample(200_000);
        }
        let s = r.srtt_us().unwrap();
        assert!((199_000..=200_000).contains(&s), "{s}");
    }
}
