//! Snapshot interpolation buffer for one remote entity.
//!
//! Adapted from ReVIvedMP `crates/revived-net/src/interp.rs` (GPL-3.0-or-later), commit 60ea182f:
//! the algorithm is the same (draw `delay` behind the synced server clock, interpolate between
//! the two snapshots around that time, extrapolate along velocity for a bounded time, then
//! freeze), applied to the generic [`TransformState`] instead of ReVIvedMP's `PlayerState`.

use std::collections::VecDeque;

use vicemp_protocol::TransformState;

pub const DEFAULT_DELAY_US: u64 = 100_000;
pub const DEFAULT_MAX_EXTRAPOLATION_US: u64 = 250_000;
const CAPACITY: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleKind {
    Interpolated,
    /// Before the oldest snapshot held (just spawned): the oldest as is.
    Oldest,
    Extrapolated,
    /// Past the extrapolation limit: held still.
    Frozen,
}

#[derive(Debug, Clone)]
pub struct InterpBuffer {
    snaps: VecDeque<(u64, TransformState)>,
    pub delay_us: u64,
    pub max_extrapolation_us: u64,
}

impl Default for InterpBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl InterpBuffer {
    pub fn new() -> Self {
        Self {
            snaps: VecDeque::with_capacity(CAPACITY),
            delay_us: DEFAULT_DELAY_US,
            max_extrapolation_us: DEFAULT_MAX_EXTRAPOLATION_US,
        }
    }

    pub fn len(&self) -> usize {
        self.snaps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.snaps.is_empty()
    }

    pub fn newest_time(&self) -> Option<u64> {
        self.snaps.back().map(|(t, _)| *t)
    }

    /// Adds a snapshot taken at server time `t_us`. Out-of-order snapshots are slotted in; a
    /// duplicate time, or one older than everything held when full, is dropped.
    pub fn push(&mut self, t_us: u64, state: TransformState) {
        let i = self.snaps.partition_point(|(t, _)| *t < t_us);
        if self.snaps.get(i).is_some_and(|(t, _)| *t == t_us) {
            return;
        }
        if self.snaps.len() == CAPACITY {
            if i == 0 {
                return;
            }
            self.snaps.pop_front();
            self.snaps.insert(i - 1, (t_us, state));
        } else {
            self.snaps.insert(i, (t_us, state));
        }
    }

    /// The state to show at `server_now_us`. Drops snapshots no longer needed.
    pub fn sample(&mut self, server_now_us: u64) -> Option<(TransformState, SampleKind)> {
        let t = server_now_us.saturating_sub(self.delay_us);
        while self.snaps.len() >= 2 && self.snaps[1].0 <= t {
            self.snaps.pop_front();
        }
        let (t0, s0) = *self.snaps.front()?;
        if t < t0 {
            return Some((s0, SampleKind::Oldest));
        }
        if let Some(&(t1, s1)) = self.snaps.get(1) {
            let a = (t - t0) as f64 / (t1 - t0) as f64;
            return Some((lerp_state(&s0, &s1, a), SampleKind::Interpolated));
        }
        let dt = t - t0;
        if dt > self.max_extrapolation_us {
            return Some((extrapolate(&s0, self.max_extrapolation_us), SampleKind::Frozen));
        }
        Some((extrapolate(&s0, dt), SampleKind::Extrapolated))
    }
}

fn lerp_state(a: &TransformState, b: &TransformState, t: f64) -> TransformState {
    let tf = t as f32;
    TransformState {
        pos: std::array::from_fn(|i| a.pos[i] + (b.pos[i] - a.pos[i]) * t),
        rot: nlerp(a.rot, b.rot, tf),
        vel: std::array::from_fn(|i| a.vel[i] + (b.vel[i] - a.vel[i]) * tf),
        flags: a.flags,
    }
}

fn extrapolate(s: &TransformState, dt_us: u64) -> TransformState {
    let dt = dt_us as f64 / 1e6;
    TransformState { pos: std::array::from_fn(|i| s.pos[i] + s.vel[i] as f64 * dt), ..*s }
}

/// Normalised lerp, flipping `b` onto `a`'s hemisphere (the short way round).
fn nlerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let dot: f32 = (0..4).map(|i| a[i] * b[i]).sum();
    let sign = if dot < 0.0 { -1.0 } else { 1.0 };
    let q: [f32; 4] = std::array::from_fn(|i| a[i] + (b[i] * sign - a[i]) * t);
    let n = q.iter().map(|v| v * v).sum::<f32>().sqrt();
    if n > 1e-6 { q.map(|v| v / n) } else { a }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f64, vx: f32) -> TransformState {
        TransformState { pos: [x, 0.0, 0.0], vel: [vx, 0.0, 0.0], ..Default::default() }
    }

    #[test]
    fn interpolates_extrapolates_and_freezes() {
        let mut b = InterpBuffer::new();
        b.push(1_000_000, at(0.0, 10.0));
        b.push(1_100_000, at(1.0, 10.0));
        let (s, k) = b.sample(1_150_000).unwrap(); // t = 1.05 s
        assert_eq!(k, SampleKind::Interpolated);
        assert!((s.pos[0] - 0.5).abs() < 1e-9);
        let (s, k) = b.sample(1_300_000).unwrap(); // 0.1 s past the newest
        assert_eq!(k, SampleKind::Extrapolated);
        assert!((s.pos[0] - 2.0).abs() < 1e-6);
        let (s, k) = b.sample(5_000_000).unwrap();
        assert_eq!(k, SampleKind::Frozen);
        assert!((s.pos[0] - 3.5).abs() < 1e-6, "capped at 250 ms of travel");
    }

    #[test]
    fn out_of_order_and_duplicates() {
        let mut b = InterpBuffer::new();
        b.push(300, at(3.0, 0.0));
        b.push(100, at(1.0, 0.0));
        b.push(200, at(2.0, 0.0));
        b.push(200, at(9.0, 0.0));
        assert_eq!(b.len(), 3);
        b.delay_us = 0;
        let (s, _) = b.sample(200).unwrap();
        assert_eq!(s.pos[0], 2.0);
    }

    /// Interpolating snapshot-quantised states (1 mm, 1/32 m/s, 32-bit rotation) stays within
    /// the quantisation error of interpolating the exact states, between snapshots and while
    /// extrapolating.
    #[test]
    fn quantised_snapshots_stay_close_to_exact_ones() {
        use vicemp_protocol::QTransform;
        let path = |t: f64| {
            let a = t * 0.6;
            TransformState::with_yaw(
                [1500.0 + 10.0 * a.cos(), -800.0 + 10.0 * a.sin(), 25.0 + t],
                a as f32 + 1.5,
                [(-6.0 * a.sin()) as f32, (6.0 * a.cos()) as f32, 1.0],
            )
        };
        let (mut exact, mut quant) = (InterpBuffer::new(), InterpBuffer::new());
        let (mut worst_pos, mut worst_rot) = (0.0f64, 0.0f32);
        for k in 0..200u64 {
            let t_us = 1_000_000 + k * 50_000;
            let s = path(t_us as f64 / 1e6);
            exact.push(t_us, s);
            quant.push(t_us, QTransform::quantise(&s).to_state());
            for step in 0..5u64 {
                // Up to 150 ms past the newest snapshot: interpolated, then extrapolated.
                let now = t_us + exact.delay_us + step * 30_000;
                let (Some((a, ka)), Some((b, kb))) = (exact.sample(now), quant.sample(now)) else { panic!("held") };
                assert_eq!(ka, kb);
                let d = (0..3).map(|i| (a.pos[i] - b.pos[i]).powi(2)).sum::<f64>().sqrt();
                worst_pos = worst_pos.max(d);
                let dot: f32 = (0..4).map(|i| a.rot[i] * b.rot[i]).sum::<f32>().abs().min(1.0);
                worst_rot = worst_rot.max(2.0 * dot.acos());
            }
        }
        // 0.87 mm from position rounding, plus 150 ms of extrapolation with velocity off by up
        // to 1/64 m/s per axis (4 mm).
        assert!(worst_pos < 0.005, "{worst_pos} m");
        assert!(worst_rot < 0.3f32.to_radians(), "{} degrees", worst_rot.to_degrees());
    }

    #[test]
    fn rotation_takes_short_way() {
        let a = TransformState::with_yaw([0.0; 3], 3.0, [0.0; 3]);
        let b = TransformState::with_yaw([0.0; 3], -3.0, [0.0; 3]);
        let mid = lerp_state(&a, &b, 0.5);
        assert!(mid.yaw().abs() > 3.1, "through ±π, not through 0: {}", mid.yaw());
    }
}
