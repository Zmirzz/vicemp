//! Compressed Snapshot entries (kind 6): quantised transforms ([`QTransform`]) sent either whole
//! or as a [`QDelta`] against a state of the same entity that the client acknowledged.
//! Specification: `docs/protocol/wire.md`, "Snapshot entries".
//!
//! Everything here works on integers once a state is quantised, so a delta applied to the
//! baseline gives back exactly the state the server quantised: server and client agree bit for
//! bit on every baseline. Which baseline an entry refers to is a packet sequence number; the
//! stores that remember baselines are in `vicemp-transport` (`delta.rs`), since they need state.
//! This module stays pure, and decoding never panics.

use crate::codec::{Error, Reader, Result, Writer};
use crate::types::{MAX_COORD, MAX_SPEED, NetId, TransformState, state_flags};

/// Position units per metre: positions travel in whole millimetres (error at most 0.5 mm).
pub const POS_PER_M: f64 = 1000.0;
/// Velocity units per metre per second: 1/32 m/s (error at most 1/64 m/s per axis).
pub const VEL_PER_MPS: f32 = 32.0;
/// Largest quantised coordinate: [`MAX_COORD`] in millimetres.
pub const MAX_POS_Q: i32 = (MAX_COORD * POS_PER_M) as i32;
/// Largest quantised speed: [`MAX_SPEED`] in 1/32 m/s.
pub const MAX_VEL_Q: i32 = (MAX_SPEED * VEL_PER_MPS) as i32;
/// A delta may refer to a baseline at most this many packets (by `seq`) before the packet that
/// carries it. Older baselines are not used: the server sends the full state instead.
pub const MAX_BASELINE_AGE: u16 = 64;
/// Size of one snapshot entry before compression (`u32 net_id`, `u16 age_ms`, 54-byte
/// Transform), for comparison in tests and metrics.
pub const UNCOMPRESSED_ENTRY_LEN: usize = 4 + 2 + TransformState::WIRE_LEN;
/// Bytes of a full [`QTransform`] on the wire.
pub const QTRANSFORM_LEN: usize = 3 * 4 + 4 + 3 * 2 + 2;

/// Each of the three smaller quaternion components is sent as a signed step count in
/// `-ROT_STEPS..=ROT_STEPS` of `ROT_MAX / ROT_STEPS`, stored offset by `ROT_STEPS` in 10 bits.
const ROT_STEPS: i32 = 511;
const ROT_MAX: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// Packs a rotation quaternion `(x, y, z, w)` as "smallest three" in 32 bits: bits 30-31 the
/// index of the component with the largest magnitude (left out, and made positive by negating
/// the whole quaternion, which is the same rotation), then the other three in index order, 10
/// bits each (bits 20-29, 10-19, 0-9). A zero or non-finite input packs as the identity.
pub fn pack_rotation(q: [f32; 4]) -> u32 {
    let n = q.iter().map(|v| v * v).sum::<f32>().sqrt();
    let q = if n.is_finite() && n > 1e-6 { q.map(|v| v / n) } else { [0.0, 0.0, 0.0, 1.0] };
    let mut big = 0;
    for i in 1..4 {
        if q[i].abs() > q[big].abs() {
            big = i;
        }
    }
    let sign = if q[big] < 0.0 { -1.0 } else { 1.0 };
    let mut out = (big as u32) << 30;
    for (k, i) in (0..4).filter(|i| *i != big).enumerate() {
        let steps = (q[i] * sign / ROT_MAX * ROT_STEPS as f32).round().clamp(-ROT_STEPS as f32, ROT_STEPS as f32) as i32;
        out |= ((steps + ROT_STEPS) as u32) << (20 - 10 * k);
    }
    out
}

/// Unpacks [`pack_rotation`]'s form into a unit quaternion. `None` for a 10-bit field of 1023
/// (unused) or three components whose squares sum above 1 (no unit quaternion has them).
pub fn unpack_rotation(v: u32) -> Option<[f32; 4]> {
    let big = (v >> 30) as usize;
    let mut q = [0.0f32; 4];
    let mut sum = 0.0f32;
    for (k, i) in (0..4).filter(|i| *i != big).enumerate() {
        let raw = ((v >> (20 - 10 * k)) & 0x3ff) as i32;
        if raw > 2 * ROT_STEPS {
            return None;
        }
        let c = (raw - ROT_STEPS) as f32 / ROT_STEPS as f32 * ROT_MAX;
        q[i] = c;
        sum += c * c;
    }
    if sum > 1.0 {
        return None;
    }
    q[big] = (1.0 - sum).sqrt();
    Some(q)
}

/// A [`TransformState`] quantised for snapshots: millimetre positions, a 32-bit "smallest three"
/// rotation (within 0.3°), 1/32 m/s velocity, the flags as they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct QTransform {
    pub pos: [i32; 3],
    /// [`pack_rotation`]'s form.
    pub rot: u32,
    pub vel: [i16; 3],
    pub flags: u16,
}

impl Default for QTransform {
    fn default() -> Self {
        Self::quantise(&TransformState::default())
    }
}

impl QTransform {
    /// Quantises a state. Coordinates are clamped to ±[`MAX_COORD`], a speed above
    /// [`MAX_SPEED`] is scaled down to it and unknown flag bits are dropped, so the result
    /// always passes [`QTransform::validate`] (the server's states are validated already).
    pub fn quantise(s: &TransformState) -> Self {
        let pos = s.pos.map(|v| (v * POS_PER_M).round().clamp(-MAX_POS_Q as f64, MAX_POS_Q as f64) as i32);
        let mut vel = s.vel.map(|v| (v * VEL_PER_MPS).round().clamp(-MAX_VEL_Q as f32, MAX_VEL_Q as f32) as i32);
        let sq = speed_sq(vel);
        let max_sq = (MAX_VEL_Q as i64).pow(2);
        if sq > max_sq {
            let scale = MAX_VEL_Q as f64 / (sq as f64).sqrt();
            vel = vel.map(|v| (v as f64 * scale).trunc() as i32);
        }
        Self { pos, rot: pack_rotation(s.rot), vel: vel.map(|v| v as i16), flags: s.flags & state_flags::ALL }
    }

    /// The state this stands for. A rotation that does not unpack (only possible for a value
    /// built by hand, never one that passed [`QTransform::validate`]) reads as the identity.
    pub fn to_state(&self) -> TransformState {
        TransformState {
            pos: self.pos.map(|v| v as f64 / POS_PER_M),
            rot: unpack_rotation(self.rot).unwrap_or([0.0, 0.0, 0.0, 1.0]),
            vel: self.vel.map(|v| v as f32 / VEL_PER_MPS),
            flags: self.flags,
        }
    }

    /// The same bounds as a full [`TransformState`]: coordinates within ±[`MAX_COORD`], speed
    /// at most [`MAX_SPEED`], a valid rotation, only known flag bits.
    pub fn validate(&self) -> Result<()> {
        if self.pos.iter().any(|v| v.unsigned_abs() > MAX_POS_Q as u32) {
            return Err(Error::BadValue("position out of range"));
        }
        if speed_sq(self.vel.map(i32::from)) > (MAX_VEL_Q as i64).pow(2) {
            return Err(Error::BadValue("velocity out of range"));
        }
        if unpack_rotation(self.rot).is_none() {
            return Err(Error::BadValue("rotation"));
        }
        if self.flags & !state_flags::ALL != 0 {
            return Err(Error::BadValue("unknown state flags"));
        }
        Ok(())
    }

    pub fn encode(&self, w: &mut Writer) {
        self.pos.iter().for_each(|v| w.u32(*v as u32));
        w.u32(self.rot);
        self.vel.iter().for_each(|v| w.u16(*v as u16));
        w.u16(self.flags);
    }

    pub fn decode(r: &mut Reader) -> Result<Self> {
        let pos = [r.u32()? as i32, r.u32()? as i32, r.u32()? as i32];
        let rot = r.u32()?;
        let vel = [r.u16()? as i16, r.u16()? as i16, r.u16()? as i16];
        let q = Self { pos, rot, vel, flags: r.u16()? };
        q.validate()?;
        Ok(q)
    }
}

fn speed_sq(v: [i32; 3]) -> i64 {
    v.iter().map(|c| (*c as i64).pow(2)).sum()
}

const D_POS: u8 = 1 << 0;
const D_ROT: u8 = 1 << 1;
const D_VEL: u8 = 1 << 2;
const D_FLAGS: u8 = 1 << 3;
const D_ALL: u8 = D_POS | D_ROT | D_VEL | D_FLAGS;

/// What changed from a baseline [`QTransform`]: position and velocity as differences (zigzag
/// varints on the wire), rotation and flags as new values. `None` means unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct QDelta {
    pub pos: Option<[i32; 3]>,
    pub rot: Option<u32>,
    pub vel: Option<[i32; 3]>,
    pub flags: Option<u16>,
}

impl QDelta {
    /// The delta that turns `base` into `to`.
    pub fn between(base: &QTransform, to: &QTransform) -> Self {
        let dp: [i32; 3] = std::array::from_fn(|i| to.pos[i].wrapping_sub(base.pos[i]));
        let dv: [i32; 3] = std::array::from_fn(|i| to.vel[i] as i32 - base.vel[i] as i32);
        Self {
            pos: (dp != [0; 3]).then_some(dp),
            rot: (to.rot != base.rot).then_some(to.rot),
            vel: (dv != [0; 3]).then_some(dv),
            flags: (to.flags != base.flags).then_some(to.flags),
        }
    }

    /// `base` with this delta applied, validated like a full state.
    pub fn apply(&self, base: &QTransform) -> Result<QTransform> {
        let mut q = *base;
        if let Some(d) = self.pos {
            for i in 0..3 {
                let v = base.pos[i] as i64 + d[i] as i64;
                if v.unsigned_abs() > MAX_POS_Q as u64 {
                    return Err(Error::BadValue("position out of range"));
                }
                q.pos[i] = v as i32;
            }
        }
        if let Some(r) = self.rot {
            q.rot = r;
        }
        if let Some(d) = self.vel {
            for i in 0..3 {
                let v = base.vel[i] as i64 + d[i] as i64;
                if v.unsigned_abs() > MAX_VEL_Q as u64 {
                    return Err(Error::BadValue("velocity out of range"));
                }
                q.vel[i] = v as i16;
            }
        }
        if let Some(f) = self.flags {
            q.flags = f;
        }
        q.validate()?;
        Ok(q)
    }

    fn mask(&self) -> u8 {
        (if self.pos.is_some() { D_POS } else { 0 })
            | (if self.rot.is_some() { D_ROT } else { 0 })
            | (if self.vel.is_some() { D_VEL } else { 0 })
            | (if self.flags.is_some() { D_FLAGS } else { 0 })
    }

    pub fn encode(&self, w: &mut Writer) {
        w.u8(self.mask());
        if let Some(d) = self.pos {
            d.iter().for_each(|v| w.var_i32(*v));
        }
        if let Some(r) = self.rot {
            w.u32(r);
        }
        if let Some(d) = self.vel {
            d.iter().for_each(|v| w.var_i32(*v));
        }
        if let Some(f) = self.flags {
            w.u16(f);
        }
    }

    /// Reads a delta. Its result is checked when it is applied to the baseline; here only the
    /// mask, the rotation's form and the flag bits are.
    pub fn decode(r: &mut Reader) -> Result<Self> {
        let mask = r.u8()?;
        if mask & !D_ALL != 0 {
            return Err(Error::BadValue("delta mask"));
        }
        let mut d = QDelta::default();
        if mask & D_POS != 0 {
            d.pos = Some([r.var_i32()?, r.var_i32()?, r.var_i32()?]);
        }
        if mask & D_ROT != 0 {
            let rot = r.u32()?;
            if unpack_rotation(rot).is_none() {
                return Err(Error::BadValue("rotation"));
            }
            d.rot = Some(rot);
        }
        if mask & D_VEL != 0 {
            d.vel = Some([r.var_i32()?, r.var_i32()?, r.var_i32()?]);
        }
        if mask & D_FLAGS != 0 {
            let f = r.u16()?;
            if f & !state_flags::ALL != 0 {
                return Err(Error::BadValue("unknown state flags"));
            }
            d.flags = Some(f);
        }
        Ok(d)
    }
}

/// How one entry's state is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryBody {
    /// The whole quantised state: no acknowledged baseline, or the delta would be larger.
    Full(QTransform),
    /// Changes from this entity's state in the packet `base` sequence numbers before the one
    /// carrying the entry (`1..=MAX_BASELINE_AGE`).
    Delta { base: u8, delta: QDelta },
}

impl EntryBody {
    /// The smaller of a full state and, when a baseline is given, a delta from it. `baseline`
    /// is `(packet distance, state)`; distances outside `1..=MAX_BASELINE_AGE` are not used.
    pub fn best(q: &QTransform, baseline: Option<(u16, &QTransform)>) -> Self {
        let full = EntryBody::Full(*q);
        let Some((age, base)) = baseline else { return full };
        if !(1..=MAX_BASELINE_AGE).contains(&age) {
            return full;
        }
        let delta = EntryBody::Delta { base: age as u8, delta: QDelta::between(base, q) };
        if delta.wire_len() < full.wire_len() { delta } else { full }
    }

    pub fn wire_len(&self) -> usize {
        let mut w = Writer::new();
        self.encode(&mut w);
        w.buf.len()
    }

    fn encode(&self, w: &mut Writer) {
        match self {
            EntryBody::Full(q) => {
                w.u8(0);
                q.encode(w);
            }
            EntryBody::Delta { base, delta } => {
                w.u8(*base);
                delta.encode(w);
            }
        }
    }

    fn decode(r: &mut Reader) -> Result<Self> {
        match r.u8()? {
            0 => Ok(EntryBody::Full(QTransform::decode(r)?)),
            b if b as u16 <= MAX_BASELINE_AGE => Ok(EntryBody::Delta { base: b, delta: QDelta::decode(r)? }),
            _ => Err(Error::BadValue("baseline distance")),
        }
    }
}

/// One entity in a Snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapshotEntry {
    pub id: NetId,
    /// Milliseconds between the server receiving this state and the snapshot's `server_time_us`.
    pub age_ms: u16,
    pub body: EntryBody,
}

impl SnapshotEntry {
    /// A full-state entry (no baseline).
    pub fn full(id: NetId, age_ms: u16, state: &TransformState) -> Self {
        Self { id, age_ms, body: EntryBody::Full(QTransform::quantise(state)) }
    }

    pub fn wire_len(&self) -> usize {
        let mut w = Writer::new();
        self.encode(&mut w);
        w.buf.len()
    }

    pub fn encode(&self, w: &mut Writer) {
        w.var_u32(self.id.0);
        w.var_u32(self.age_ms as u32);
        self.body.encode(w);
    }

    pub fn decode(r: &mut Reader) -> Result<Self> {
        let id = match r.var_u32()? {
            0 => return Err(Error::BadValue("net id 0")),
            v => NetId(v),
        };
        let age_ms = u16::try_from(r.var_u32()?).map_err(|_| Error::BadValue("snapshot age"))?;
        Ok(Self { id, age_ms, body: EntryBody::decode(r)? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small deterministic generator (xorshift), so the tests need no crate.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        /// Uniform in `[-1, 1)`.
        fn unit(&mut self) -> f64 {
            (self.next() >> 11) as f64 / (1u64 << 52) as f64 - 1.0
        }
    }

    fn random_state(rng: &mut Rng) -> TransformState {
        let q = [rng.unit() as f32, rng.unit() as f32, rng.unit() as f32, rng.unit() as f32];
        let n = q.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-3);
        let dir = [rng.unit(), rng.unit(), rng.unit()];
        let dn = dir.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-3);
        // Below 99% of the cap: right at it, scaling the speed down can cost up to 1/16 m/s.
        let speed = (rng.unit() + 1.0) * 0.5 * 0.99 * MAX_SPEED as f64;
        TransformState {
            pos: [rng.unit() * MAX_COORD, rng.unit() * MAX_COORD, rng.unit() * 5000.0],
            rot: q.map(|v| v / n),
            vel: dir.map(|v| (v / dn * speed) as f32),
            flags: (rng.next() as u16) & state_flags::ALL,
        }
    }

    /// Angle between two rotations, radians.
    fn angle(a: [f32; 4], b: [f32; 4]) -> f64 {
        let dot: f64 = (0..4).map(|i| a[i] as f64 * b[i] as f64).sum::<f64>().abs().min(1.0);
        2.0 * dot.acos()
    }

    /// The precision the wire spec promises: position within 0.5 mm per axis, velocity within
    /// 1/64 m/s per axis (plus float rounding), rotation within 0.3 degrees. For the rotation:
    /// each sent component is off by at most h = (1/√2)/511/2, the rebuilt largest one (≥ 1/2)
    /// by at most 3h, so the quaternion by √12·h and the angle by about 2√12·h ≈ 0.28°.
    #[test]
    fn quantisation_error_is_bounded() {
        let mut rng = Rng(0x1234_5678_9abc_def1);
        let mut worst_rot = 0.0f64;
        for _ in 0..20_000 {
            let s = random_state(&mut rng);
            let q = QTransform::quantise(&s);
            q.validate().unwrap();
            let back = q.to_state();
            for i in 0..3 {
                assert!((back.pos[i] - s.pos[i]).abs() <= 0.0005 + 1e-9, "{s:?} -> {back:?}");
                assert!((back.vel[i] - s.vel[i]).abs() <= 1.0 / 64.0 + 1e-3, "{s:?} -> {back:?}");
            }
            assert_eq!(back.flags, s.flags);
            worst_rot = worst_rot.max(angle(s.rot, back.rot));
            let norm: f32 = back.rot.iter().map(|v| v * v).sum::<f32>().sqrt();
            assert!((norm - 1.0).abs() < 1e-5);
        }
        assert!(worst_rot < 0.3f64.to_radians(), "worst rotation error {} degrees", worst_rot.to_degrees());
    }

    #[test]
    fn identity_and_yaw_are_exact_enough() {
        assert_eq!(QTransform::default().to_state(), TransformState::default());
        for yaw in [-3.1f32, -1.0, 0.0, 0.7, 2.5] {
            let s = TransformState::with_yaw([1.0, 2.0, 3.0], yaw, [0.0; 3]);
            let back = QTransform::quantise(&s).to_state();
            assert!((back.yaw() - yaw).abs() < 0.003, "{yaw} -> {}", back.yaw());
        }
    }

    #[test]
    fn quantise_keeps_out_of_range_input_valid() {
        let wild = TransformState { pos: [5.0e6, -5.0e6, 0.0], rot: [0.0; 4], vel: [999.0, 999.0, 999.0], flags: 0xffff };
        let q = QTransform::quantise(&wild);
        q.validate().unwrap();
        let back = q.to_state();
        assert_eq!(back.pos[0], MAX_COORD);
        assert_eq!(back.rot, [0.0, 0.0, 0.0, 1.0]);
        let speed: f32 = back.vel.iter().map(|v| v * v).sum::<f32>().sqrt();
        assert!(speed <= MAX_SPEED, "{speed}");
    }

    #[test]
    fn deltas_reproduce_the_state_exactly() {
        let mut rng = Rng(77);
        for _ in 0..5_000 {
            let (a, b) = (QTransform::quantise(&random_state(&mut rng)), QTransform::quantise(&random_state(&mut rng)));
            let d = QDelta::between(&a, &b);
            assert_eq!(d.apply(&a).unwrap(), b);
            let mut w = Writer::new();
            d.encode(&mut w);
            let mut r = Reader::new(&w.buf);
            assert_eq!(QDelta::decode(&mut r).unwrap(), d);
            r.finish().unwrap();
        }
        let a = QTransform::quantise(&TransformState::default());
        assert_eq!(QDelta::between(&a, &a), QDelta::default(), "nothing changed, nothing sent");
    }

    #[test]
    fn deltas_that_leave_the_bounds_are_rejected() {
        let edge = QTransform { pos: [MAX_POS_Q, 0, 0], ..Default::default() };
        assert!(QDelta { pos: Some([1, 0, 0]), ..Default::default() }.apply(&edge).is_err());
        let fast = QTransform { vel: [MAX_VEL_Q as i16, 0, 0], ..Default::default() };
        assert!(QDelta { vel: Some([0, 100, 0]), ..Default::default() }.apply(&fast).is_err());
        assert!(QDelta { vel: Some([1, 0, 0]), ..Default::default() }.apply(&fast).is_err());
        assert!(QDelta { flags: Some(0x8000), ..Default::default() }.apply(&edge).is_err());
    }

    #[test]
    fn bad_rotations_and_fields_are_rejected() {
        assert!(unpack_rotation(0x3ff).is_none(), "a 10-bit field of 1023 is unused");
        // Three components of 1/sqrt(2) each: their squares sum to 1.5.
        let all_max = (3 << 30) | (1022 << 20) | (1022 << 10) | 1022;
        assert!(unpack_rotation(all_max).is_none());
        for bad in [
            QTransform { pos: [MAX_POS_Q + 1, 0, 0], ..Default::default() },
            QTransform { vel: [30_000, 30_000, 0], ..Default::default() },
            QTransform { rot: all_max, ..Default::default() },
            QTransform { flags: 0x8000, ..Default::default() },
        ] {
            let mut w = Writer::new();
            bad.encode(&mut w);
            assert_eq!(w.buf.len(), QTRANSFORM_LEN);
            assert!(QTransform::decode(&mut Reader::new(&w.buf)).is_err(), "{bad:?}");
        }
        for bad in [&[0x10u8][..], &[D_ROT, 0xff, 0x03, 0, 0], &[D_FLAGS, 0, 0x80]] {
            assert!(QDelta::decode(&mut Reader::new(bad)).is_err(), "{bad:?}");
        }
    }

    /// Random bytes never panic the decoder, and whatever decodes re-encodes to exactly the bytes
    /// it was read from (every field has one encoding).
    #[test]
    fn random_bytes_decode_totally_and_canonically() {
        let mut rng = Rng(0xabad_1dea);
        let mut decoded = 0;
        for _ in 0..200_000 {
            let len = (rng.next() % 40) as usize;
            let mut bytes: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
            // Bias towards plausible entries: a small id, a small age, a delta or full marker.
            if len >= 3 && rng.next() % 2 == 0 {
                bytes[0] = 1 + (bytes[0] & 0x3f);
                bytes[1] &= 0x3f;
                bytes[2] = if bytes[2] & 1 == 0 { 0 } else { 1 + bytes[2] % MAX_BASELINE_AGE as u8 };
            }
            let mut r = Reader::new(&bytes);
            if let Ok(e) = SnapshotEntry::decode(&mut r) {
                decoded += 1;
                let used = bytes.len() - r.remaining();
                let mut w = Writer::new();
                e.encode(&mut w);
                assert_eq!(w.buf, bytes[..used], "{e:?}");
                if let EntryBody::Delta { delta, .. } = e.body {
                    let _ = delta.apply(&QTransform::default());
                }
            }
        }
        assert!(decoded > 1_000, "the biased inputs reach the delta and full decoders: {decoded}");
    }

    #[test]
    fn entries_round_trip_and_pick_the_smaller_form() {
        let s = TransformState::with_yaw([1234.5, -987.25, 31.0], 1.0, [3.0, -4.0, 0.0]);
        let q = QTransform::quantise(&s);
        let moved = QTransform::quantise(&TransformState { pos: [1234.9, -987.0, 31.0], ..s });
        let full = EntryBody::best(&moved, None);
        assert!(matches!(full, EntryBody::Full(_)));
        let delta = EntryBody::best(&moved, Some((3, &q)));
        assert!(matches!(delta, EntryBody::Delta { base: 3, .. }));
        assert!(delta.wire_len() < full.wire_len() / 2, "{} vs {}", delta.wire_len(), full.wire_len());
        assert!(matches!(EntryBody::best(&moved, Some((MAX_BASELINE_AGE + 1, &q))), EntryBody::Full(_)), "too old");
        assert!(matches!(EntryBody::best(&moved, Some((0, &q))), EntryBody::Full(_)));
        // A delta from a far-away state is larger than the full state.
        let far = QTransform::quantise(&random_state(&mut Rng(5)));
        assert!(matches!(EntryBody::best(&far, Some((1, &q))), EntryBody::Full(_)));

        for body in [full, delta] {
            let e = SnapshotEntry { id: NetId(300), age_ms: 1000, body };
            let mut w = Writer::new();
            e.encode(&mut w);
            assert_eq!(w.buf.len(), e.wire_len());
            let mut r = Reader::new(&w.buf);
            assert_eq!(SnapshotEntry::decode(&mut r).unwrap(), e);
            r.finish().unwrap();
            assert!(e.wire_len() < UNCOMPRESSED_ENTRY_LEN);
        }
        // Id 0, a baseline distance past the limit, and an age above u16 are rejected.
        for bad in [&[0u8, 0, 0][..], &[1, 0, MAX_BASELINE_AGE as u8 + 1, 0], &[1, 0x80, 0x80, 0x04, 1, 0]] {
            assert!(SnapshotEntry::decode(&mut Reader::new(bad)).is_err(), "{bad:?}");
        }
    }
}
