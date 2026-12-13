//! Spatial interest: a uniform 2D grid over (world, x, y), rebuilt from the registry each tick.

use std::collections::HashMap;

use vicemp_protocol::{NetId, WorldId};

use crate::{Registry, dist};

type Cell = (WorldId, i64, i64);

#[derive(Debug)]
pub struct InterestGrid {
    cell: f64,
    cells: HashMap<Cell, Vec<(NetId, [f64; 3])>>,
}

impl InterestGrid {
    /// `cell` metres per grid cell (> 0). Choose about the interest radius.
    pub fn build(registry: &Registry, cell: f64) -> Self {
        let cell = if cell.is_finite() && cell > 1.0 { cell } else { 1.0 };
        let mut cells: HashMap<_, Vec<_>> = HashMap::new();
        for e in registry.iter() {
            let key = (e.world, (e.state.pos[0] / cell).floor() as i64, (e.state.pos[1] / cell).floor() as i64);
            cells.entry(key).or_default().push((e.id, e.state.pos));
        }
        Self { cell, cells }
    }

    /// Entities in `world` within `radius` metres (3D distance) of `pos`, nearest first.
    pub fn query(&self, world: WorldId, pos: [f64; 3], radius: f64) -> Vec<NetId> {
        let r = (radius / self.cell).ceil() as i64;
        let (cx, cy) = ((pos[0] / self.cell).floor() as i64, (pos[1] / self.cell).floor() as i64);
        let mut found = Vec::new();
        for x in cx - r..=cx + r {
            for y in cy - r..=cy + r {
                if let Some(list) = self.cells.get(&(world, x, y)) {
                    found.extend(list.iter().map(|(id, p)| (*id, dist(p, &pos))).filter(|(_, d)| *d <= radius));
                }
            }
        }
        found.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        found.into_iter().map(|(id, _)| id).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vicemp_protocol::{EntityKind, Owner, TransformState};

    #[test]
    fn query_by_radius_world_and_order() {
        let mut reg = Registry::new(100);
        let mk = |reg: &mut Registry, x: f64, y: f64, w: u16| {
            reg.create(
                EntityKind::Object,
                0,
                Owner::Server,
                WorldId(w),
                TransformState { pos: [x, y, 0.0], ..Default::default() },
                0,
            )
            .unwrap()
        };
        let near = mk(&mut reg, 10.0, 0.0, 0);
        let mid = mk(&mut reg, -150.0, 120.0, 0);
        let _far = mk(&mut reg, 1000.0, 0.0, 0);
        let _other_world = mk(&mut reg, 5.0, 0.0, 1);
        let grid = InterestGrid::build(&reg, 100.0);
        assert_eq!(grid.query(WorldId(0), [0.0; 3], 300.0), vec![near, mid]);
        assert_eq!(grid.query(WorldId(0), [0.0; 3], 50.0), vec![near]);
    }

    #[test]
    fn brute_force_agrees() {
        let mut reg = Registry::new(1000);
        let mut seed = 12345u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 33) as f64 / (1u64 << 31) as f64) * 2000.0 - 1000.0
        };
        for _ in 0..300 {
            let (x, y) = (rnd(), rnd());
            reg.create(
                EntityKind::Object,
                0,
                Owner::Server,
                WorldId(0),
                TransformState { pos: [x, y, 0.0], ..Default::default() },
                0,
            );
        }
        let grid = InterestGrid::build(&reg, 75.0);
        for _ in 0..20 {
            let p = [rnd(), rnd(), 0.0];
            let mut want: Vec<NetId> = reg.iter().filter(|e| dist(&e.state.pos, &p) <= 200.0).map(|e| e.id).collect();
            let mut got = grid.query(WorldId(0), p, 200.0);
            want.sort();
            got.sort();
            assert_eq!(got, want);
        }
    }
}
