//! The height of the ground. Hills follow from the city's seed, so they are
//! not part of the map file. Heights are kept per tile corner; the ground
//! between them is the two triangles that are also drawn, so things stand
//! exactly on what the player sees.

use crate::math::*;
use crate::world::*;
use std::collections::VecDeque;

/// The height grid reaches this many tiles beyond the map: the forest margin
/// and the last, partly filled chunks.
const PAD: i32 = 30;
/// Most the ground may rise from one corner to the next, metres.
const MAX_STEP: f32 = 0.6;

/// Corner heights of the map with `PAD` tiles around it.
#[derive(Default)]
pub struct Terrain {
    w: i32,
    h: i32,
    corners: Vec<f32>,
    /// Direction away from the ground at every corner.
    normals: Vec<V3>,
    /// Per map tile: how high it blocks the sun (roof or hilltop).
    pub tops: Vec<f32>,
    /// Per building: height of its ground floor and of the lowest ground
    /// around it. The wall between the two is a stone foundation.
    pub footing: Vec<(f32, f32)>,
}

impl Terrain {
    fn at(&self, i: i32, j: i32) -> f32 {
        if self.corners.is_empty() {
            return 0.0;
        }
        self.corners[self.idx(i, j)]
    }

    /// Index of a corner; beyond the grid the edge is repeated.
    fn idx(&self, i: i32, j: i32) -> usize {
        let (i, j) = ((i + PAD).clamp(0, self.w - 1), (j + PAD).clamp(0, self.h - 1));
        (j * self.w + i) as usize
    }
}

/// Position and orientation of something standing on the ground.
#[derive(Clone, Copy, Debug)]
pub struct Stand {
    pub pos: V3,
    pub f: V3,
    pub u: V3,
    pub r: V3,
}

impl Stand {
    /// From the model's frame (forward, up, right) to the world.
    pub fn at(&self, p: V3) -> V3 {
        self.pos + self.dir(p)
    }
    pub fn dir(&self, d: V3) -> V3 {
        self.f * d.x + self.u * d.y + self.r * d.z
    }
}

/// Rolling hills before anything is levelled.
fn hills(seed: u64, side: f32, p: V2) -> f32 {
    let s = (seed % 911) as f32 * 5.3;
    let big = noise2(p.x / 150.0 + s, p.z / 150.0 + 3.0);
    let small = noise2(p.x / 58.0 + 40.0, p.z / 58.0 + s);
    // Higher towards the countryside.
    let out = clamp((p - v2(side, side) * 0.5).len() / (side * 0.5), 0.0, 1.2);
    (24.0 * big + 5.0 * small) * (1.0 + 0.5 * out)
}

impl World {
    /// Height of the ground at a point, metres.
    pub fn height(&self, x: f32, z: f32) -> f32 {
        let (tx, tz) = (x / TILE, z / TILE);
        let (i, j) = (tx.floor(), tz.floor());
        let (fx, fz) = (tx - i, tz - j);
        let (i, j) = (i as i32, j as i32);
        let t = &self.terrain;
        let (a, c) = (t.at(i, j), t.at(i + 1, j + 1));
        // The same split as in `scene::ground_mesh`.
        if fx >= fz {
            let b = t.at(i + 1, j);
            a + fx * (b - a) + fz * (c - b)
        } else {
            let d = t.at(i, j + 1);
            a + fz * (d - a) + fx * (c - d)
        }
    }

    pub fn corner_height(&self, i: i32, j: i32) -> f32 {
        self.terrain.at(i, j)
    }

    /// The point `h` metres above the ground at `p`.
    pub fn above(&self, p: V2, h: f32) -> V3 {
        p.at(self.height(p.x, p.z) + h)
    }

    /// Direction away from the ground, blended between the corners so hills
    /// look round.
    pub fn ground_normal(&self, x: f32, z: f32) -> V3 {
        let t = &self.terrain;
        if t.normals.is_empty() {
            return V3::UP;
        }
        let (tx, tz) = (x / TILE, z / TILE);
        let (i, j) = (tx.floor(), tz.floor());
        let (fx, fz) = (tx - i, tz - j);
        let (i, j) = (i as i32, j as i32);
        let at = |i: i32, j: i32| t.normals[t.idx(i, j)];
        at(i, j)
            .lerp(at(i + 1, j), fx)
            .lerp(at(i, j + 1).lerp(at(i + 1, j + 1), fx), fz)
            .norm()
    }

    /// Rise per metre when moving from `p` towards `dir` (a unit vector).
    pub fn grade(&self, p: V2, dir: V2) -> f32 {
        let (a, b) = (p + dir * 1.4, p - dir * 1.4);
        (self.height(a.x, a.z) - self.height(b.x, b.z)) / 2.8
    }

    /// Something with four wheels: tilted with the ground below its ends.
    pub fn stand(&self, p: V2, yaw: f32, half_len: f32, half_wid: f32) -> Stand {
        let f = V2::from_yaw(yaw);
        let r = f.right();
        // The bottom drops away from the shore, so a car in the water sinks.
        let h = |q: V2| self.height(q.x, q.z) - (self.water_depth(q) * 0.3).min(0.8);
        let (front, back) = (h(p + f * half_len), h(p - f * half_len));
        let (right, left) = (h(p + r * half_wid), h(p - r * half_wid));
        let fwd = (f * (2.0 * half_len)).at(front - back).norm();
        let side = (r * (2.0 * half_wid)).at(right - left).norm();
        let u = side.cross(fwd).norm();
        Stand {
            pos: p.at((front + back + right + left) * 0.25),
            f: fwd,
            u,
            r: fwd.cross(u),
        }
    }

    /// Someone on two feet: always upright.
    pub fn upright(&self, p: V2, yaw: f32) -> Stand {
        let f = V2::from_yaw(yaw);
        Stand {
            pos: self.above(p, 0.0),
            f: f.at(0.0),
            u: V3::UP,
            r: f.right().at(0.0),
        }
    }

    /// Height of the ground floor of a building.
    pub fn base(&self, b: usize) -> f32 {
        self.terrain.footing.get(b).map_or(0.0, |f| f.0)
    }

    /// Shape the land. Needs tiles, roads and buildings to be in place.
    pub(crate) fn raise_hills(&mut self) {
        let (w, h) = (self.w + 2 * PAD + 1, self.h + 2 * PAD + 1);
        let side = self.size_m().x;
        let mut t = Terrain {
            w,
            h,
            corners: Vec::with_capacity((w * h) as usize),
            ..Terrain::default()
        };
        for j in 0..h {
            for i in 0..w {
                let p = v2((i - PAD) as f32, (j - PAD) as f32) * TILE;
                t.corners.push(hills(self.seed, side, p));
            }
        }
        self.level_square(&mut t);
        let (wet, bodies) = self.level_water(&mut t);
        // Round off what the levelling left behind.
        for _ in 0..5 {
            smooth(&mut t, &wet);
        }
        settle(&mut t, &bodies);
        self.level_roads(&mut t, &wet);
        t.footing = self
            .buildings
            .iter()
            .map(|b| {
                let around = (b.z0..=b.z1).flat_map(|j| (b.x0..=b.x1).map(move |i| (i, j)));
                let (lo, hi) = around.fold((f32::MAX, f32::MIN), |(lo, hi), (i, j)| {
                    (lo.min(t.at(i, j)), hi.max(t.at(i, j)))
                });
                (hi, lo - 0.3)
            })
            .collect();
        t.normals = (0..h)
            .flat_map(|j| (0..w).map(move |i| (i - PAD, j - PAD)))
            .map(|(i, j)| {
                let dx = t.at(i + 1, j) - t.at(i - 1, j);
                let dz = t.at(i, j + 1) - t.at(i, j - 1);
                v3(-dx, 2.0 * TILE, -dz).norm()
            })
            .collect();
        t.tops = (0..self.h)
            .flat_map(|j| (0..self.w).map(move |i| (i, j)))
            .map(|(i, j)| match self.building_at(i, j) {
                Some(b) => t.footing[b].0 + self.buildings[b].height,
                None => t.at(i, j).min(t.at(i + 1, j + 1)) - 0.5,
            })
            .collect();
        self.terrain = t;
    }

    /// The square with the Christmas tree is a plateau.
    fn level_square(&self, t: &mut Terrain) {
        let Some(x) = self.props.iter().find(|p| p.kind == PropKind::XmasTree) else {
            return;
        };
        let c = v2(x.x, x.z);
        let y = t.at((c.x / TILE).round() as i32, (c.z / TILE).round() as i32);
        for j in 0..t.h {
            for i in 0..t.w {
                let p = v2((i - PAD) as f32, (j - PAD) as f32) * TILE;
                let k = smoothstep(18.0, 60.0, (p - c).len());
                let c = &mut t.corners[(j * t.w + i) as usize];
                *c = lerp(y, *c, k);
            }
        }
    }

    /// Give every river and pond one level and let the land slope down to it.
    /// Returns which corners touch water, and the bodies of water.
    fn level_water(&self, t: &mut Terrain) -> (Vec<bool>, Vec<Water>) {
        let water = |i: i32, j: i32| self.tile(i, j) == Tile::Water;
        // Including the sea around the map.
        let cell = |i: i32, j: i32| ((j + PAD) * (self.w + 2 * PAD) + i + PAD) as usize;
        let inside = |i: i32, j: i32| i >= -PAD && j >= -PAD && i < self.w + PAD && j < self.h + PAD;
        let mut seen = vec![false; ((self.w + 2 * PAD) * (self.h + 2 * PAD)) as usize];
        let mut bodies: Vec<Water> = Vec::new();
        // Level and distance (in tiles) to the nearest water of every corner.
        let mut near: Vec<Option<(f32, f32, i32)>> = vec![None; t.corners.len()];
        let mut queue = VecDeque::new();
        for j in -PAD..self.h + PAD {
            for i in -PAD..self.w + PAD {
                if !water(i, j) || seen[cell(i, j)] {
                    continue;
                }
                // One body of water, even if a road or crossing divides it: water
                // that close has to have the same level.
                let mut body = vec![(i, j)];
                seen[cell(i, j)] = true;
                let mut k = 0;
                while k < body.len() {
                    let (a, b) = body[k];
                    k += 1;
                    for dz in -3..=3 {
                        for dx in -3..=3 {
                            let (a, b) = (a + dx, b + dz);
                            if inside(a, b) && water(a, b) && !seen[cell(a, b)] {
                                seen[cell(a, b)] = true;
                                body.push((a, b));
                            }
                        }
                    }
                }
                let corners = |&(a, b): &(i32, i32)| [(a, b), (a + 1, b), (a, b + 1), (a + 1, b + 1)];
                // A river cuts a wide valley, a pond only a hollow.
                let reach = if body.len() > 60 { 60.0 } else { 26.0 };
                let ids = body.iter().flat_map(corners).map(|(a, b)| t.idx(a, b)).collect();
                bodies.push((ids, reach));
                for (a, b) in body.iter().flat_map(corners) {
                    let c = t.idx(a, b);
                    if near[c].is_none() {
                        near[c] = Some((0.0, reach, 0));
                        queue.push_back((a, b));
                    }
                }
            }
        }
        settle(t, &bodies);
        for (ids, reach) in &bodies {
            let level = ids.iter().map(|&k| t.corners[k]).fold(f32::MAX, f32::min);
            for &k in ids {
                t.corners[k] = level;
                near[k] = Some((level, *reach, 0));
            }
        }
        let wet: Vec<bool> = near.iter().map(|n| n.is_some()).collect();
        while let Some((a, b)) = queue.pop_front() {
            let (level, reach, d) = near[t.idx(a, b)].expect("queued corners are known");
            if d as f32 * TILE > reach {
                continue;
            }
            for (dx, dz) in DIRS {
                let c = t.idx(a + dx, b + dz);
                if near[c].is_none() {
                    near[c] = Some((level, reach, d + 1));
                    queue.push_back((a + dx, b + dz));
                }
            }
        }
        for (y, n) in t.corners.iter_mut().zip(&near) {
            if let Some((level, reach, d)) = *n {
                *y = (*y).min(lerp(level, *y, smoothstep(0.0, reach, d as f32 * TILE)));
            }
        }
        (wet, bodies)
    }

    /// Roads run up and down but don't lean sideways; crossings are level.
    fn level_roads(&self, t: &mut Terrain, wet: &[bool]) {
        // The three corners across a road take the height of its middle, or
        // of the water if the road touches it.
        let mut across = |c: [(i32, i32); 3]| {
            let ids = c.map(|(i, j)| t.idx(i, j));
            let from = ids.iter().copied().find(|&k| wet[k]).unwrap_or(ids[1]);
            let y = t.corners[from];
            for k in ids {
                t.corners[k] = y;
            }
        };
        for &z in &self.hroads {
            for i in 0..=self.w {
                across([(i, z), (i, z + 1), (i, z + 2)]);
            }
        }
        for &x in &self.vroads {
            for j in 0..=self.h {
                across([(x, j), (x + 1, j), (x + 2, j)]);
            }
        }
        for &x in &self.vroads {
            for &z in &self.hroads {
                let ids: Vec<usize> = (0..9).map(|k| t.idx(x + k % 3, z + k / 3)).collect();
                let from = ids.iter().copied().find(|&k| wet[k]).unwrap_or(ids[4]);
                let y = t.corners[from];
                for k in ids {
                    t.corners[k] = y;
                }
            }
        }
    }
}

/// The corners of a river or pond, and how far its valley reaches.
type Water = (Vec<usize>, f32);

/// Water lies at the lowest point of its shore. Lowering it lowers the land
/// around it too, and maybe other water: repeat until nothing moves.
fn settle(t: &mut Terrain, bodies: &[Water]) {
    limit_slopes(t);
    loop {
        let mut moved = false;
        for (ids, _) in bodies {
            let level = ids.iter().map(|&k| t.corners[k]).fold(f32::MAX, f32::min);
            for &k in ids {
                moved |= t.corners[k] > level;
                t.corners[k] = level;
            }
        }
        if !moved {
            return;
        }
        limit_slopes(t);
    }
}

/// Cut down everything that rises too steeply from its surroundings.
fn limit_slopes(t: &mut Terrain) {
    let (w, h) = (t.w, t.h);
    // Two sweeps in opposite directions reach every corner.
    for (dir, order) in [(-1, false), (1, true)] {
        for n in 0..w * h {
            let k = if order { w * h - 1 - n } else { n };
            let (i, j) = (k % w, k / w);
            for (a, b) in [(i + dir, j), (i, j + dir)] {
                if a >= 0 && b >= 0 && a < w && b < h {
                    let top = t.corners[(b * w + a) as usize] + MAX_STEP;
                    let y = &mut t.corners[k as usize];
                    *y = y.min(top);
                }
            }
        }
    }
}

/// One step of averaging with the neighbours; `fixed` corners stay.
fn smooth(t: &mut Terrain, fixed: &[bool]) {
    let old = t.corners.clone();
    for j in 0..t.h {
        for i in 0..t.w {
            let k = (j * t.w + i) as usize;
            if fixed[k] {
                continue;
            }
            let at = |i: i32, j: i32| old[(j.clamp(0, t.h - 1) * t.w + i.clamp(0, t.w - 1)) as usize];
            let sum = at(i - 1, j) + at(i + 1, j) + at(i, j - 1) + at(i, j + 1);
            t.corners[k] = (old[k] * 4.0 + sum) / 8.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hills_exist_and_roads_can_be_driven() {
        for seed in [1, 21, 77, 1234] {
            let w = World::generate(seed, DEFAULT_SIZE);
            let side = w.size_m().x;
            let mut range = (f32::MAX, f32::MIN);
            let (mut steepest, mut sum, mut n) = (0.0f32, 0.0, 0);
            for j in 0..w.h {
                for i in 0..w.w {
                    let p = v2(i as f32 + 0.5, j as f32 + 0.5) * TILE;
                    let y = w.height(p.x, p.z);
                    range = (range.0.min(y), range.1.max(y));
                    let t = w.tile(i, j);
                    if t.is_road() {
                        let along = if t == Tile::RoadV || t == Tile::CrossV {
                            v2(0.0, 1.0)
                        } else {
                            v2(1.0, 0.0)
                        };
                        let g = w.grade(p, along).abs();
                        steepest = steepest.max(g);
                        sum += g;
                        n += 1;
                        // No sideways lean, except where two roads meet.
                        if t != Tile::Cross {
                            assert!(w.grade(p, along.right()).abs() < 0.16, "leaning road at {i},{j}");
                        }
                    }
                }
            }
            let centre = w.height(side * 0.5 - 60.0, side * 0.5);
            println!(
                "seed {seed}: {:.1}..{:.1} m, centre {centre:.1}, road grade mean {:.3} max {steepest:.3}",
                range.0,
                range.1,
                sum / n as f32
            );
            assert!(range.1 - range.0 > 15.0, "hardly any hills");
            assert!(steepest < 0.4, "road too steep: {steepest}");
        }
    }

    #[test]
    fn water_is_level_and_houses_stand_on_their_foundation() {
        let w = World::generate(21, DEFAULT_SIZE);
        for j in 0..w.h {
            for i in 0..w.w {
                if w.tile(i, j) == Tile::Water {
                    let y = w.corner_height(i, j);
                    for (a, b) in [(i + 1, j), (i, j + 1), (i + 1, j + 1)] {
                        assert!((w.corner_height(a, b) - y).abs() < 0.02, "sloping water at {i},{j}");
                    }
                }
            }
        }
        for (k, b) in w.buildings.iter().enumerate() {
            let (floor, foot) = w.terrain.footing[k];
            let c = v2((b.x0 + b.x1) as f32, (b.z0 + b.z1) as f32) * (TILE * 0.5);
            let y = w.height(c.x, c.z);
            assert!(foot < y && y <= floor + 1e-3);
        }
    }

    #[test]
    fn the_ground_has_no_steps_and_cars_lie_flat_on_it() {
        let w = World::generate(5, 64);
        let mut last = w.height(3.0, 100.0);
        for k in 1..2400 {
            let y = w.height(3.0 + k as f32 * 0.1, 100.0 + k as f32 * 0.03);
            assert!((y - last).abs() < 0.12, "step at {k}");
            last = y;
        }
        let s = w.stand(v2(60.0, 70.0), 0.8, 1.4, 0.8);
        assert!(s.f.dot(s.u).abs() < 1e-4 && s.r.dot(s.u).abs() < 1e-4 && s.u.y > 0.9);
        // Forward, up and right form the same kind of frame as on flat ground.
        assert!((s.f.cross(s.u) - s.r).len() < 1e-4);
        assert!(s.r.dot(V2::from_yaw(0.8).right().at(0.0)) > 0.9);
    }
}
