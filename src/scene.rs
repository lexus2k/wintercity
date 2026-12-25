//! Triangle meshes: the static city (split into chunks for culling) and the
//! low-poly models for cars, people and street furniture.

use crate::math::*;
use crate::terrain::Stand;
use crate::world::*;
use std::sync::atomic::{AtomicU32, Ordering};

// Materials understood by the shader.
pub const M_NONE: u8 = 0;
pub const M_PLAIN: u8 = 1;
pub const M_GROUND: u8 = 2;
pub const M_WALL: u8 = 3;
pub const M_ROOF: u8 = 4;
/// Always emissive (car lights that are switched on, stars).
pub const M_EMIT: u8 = 5;
/// Street lamp head: emissive only at night.
pub const M_LAMP: u8 = 6;
/// Christmas lights: twinkle, brightest at night.
pub const M_XMAS: u8 = 7;
/// Lit like `M_PLAIN`; tells the character modes it is leaves or needles.
pub const M_FOLIAGE: u8 = 8;
/// Lit like `M_PLAIN`; a snow-covered surface (roofs, caps, snowmen).
pub const M_SNOW: u8 = 9;
/// Darkens the ground below it: contact shadows under cars and people.
pub const M_SHADOW: u8 = 10;

/// `Tri::id` of the player's own model (marked `@` in the character modes).
pub const PLAYER_ID: u16 = u16::MAX;
/// `Tri::id` of markers that are not objects (the ring under the player).
pub const MARKER_ID: u16 = u16::MAX - 1;

/// A soft-cornered shadow under an object: a flat octagon just above the ground.
pub fn shadow(out: &mut Vec<Tri>, world: &World, pos: V2, yaw: f32, hl: f32, hw: f32) {
    let f = V2::from_yaw(yaw);
    let r = f.right();
    let k = 0.35;
    let pts = [
        (hl, hw - k),
        (hl - k, hw),
        (-hl + k, hw),
        (-hl, hw - k),
        (-hl, -hw + k),
        (-hl + k, -hw),
        (hl - k, -hw),
        (hl, -hw + k),
    ];
    let c = world.above(pos, 0.06);
    let mut m = Mesh {
        out,
        mat: M_SHADOW,
        id: 0,
    };
    for i in 0..8 {
        let (a0, b0) = pts[i];
        let (a1, b1) = pts[(i + 1) % 8];
        let p0 = world.above(pos + f * a0 + r * b0, 0.06);
        let p1 = world.above(pos + f * a1 + r * b1, 0.06);
        m.tri(c, p0, p1, V3::UP, V3::ZERO);
    }
}

/// A glowing ring on the ground, to find the player in the isometric view.
pub fn ring(out: &mut Vec<Tri>, world: &World, pos: V2, radius: f32, col: V3) {
    let mut m = Mesh {
        out,
        mat: M_EMIT,
        id: MARKER_ID,
    };
    let n = 24;
    let on = |p: V2| world.above(p, 0.09);
    for i in 0..n {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        let b = (i + 1) as f32 / n as f32 * std::f32::consts::TAU;
        let (o0, o1) = (pos + V2::from_yaw(a) * radius, pos + V2::from_yaw(b) * radius);
        let (i0, i1) = (
            pos + V2::from_yaw(a) * (radius - 0.22),
            pos + V2::from_yaw(b) * (radius - 0.22),
        );
        m.quad(on(i0), on(i1), on(o1), on(o0), V3::UP, col);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Tri {
    pub v: [V3; 3],
    pub n: V3,
    pub c: V3,
    pub mat: u8,
    /// Building index + 1 for walls (window pattern), otherwise free.
    pub id: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct Light {
    pub pos: V3,
    pub col: V3,
    pub radius: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Spot {
    pub pos: V3,
    pub dir: V3,
    pub col: V3,
    pub range: f32,
    pub cos_in: f32,
    pub cos_out: f32,
}

pub struct Chunk {
    pub min: V3,
    pub max: V3,
    pub tris: Vec<Tri>,
    /// Unique number of this build. The 3D window compares it to notice that
    /// a chunk (or the whole city) was replaced.
    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub rev: u32,
}

/// A light that belongs to the static scene (lamps, Christmas tree).
pub struct StaticLight {
    pub light: Light,
    /// Christmas lights stay on (dimly) during the day too.
    pub always: bool,
}

const SNOW: V3 = v3(0.92, 0.94, 0.98);

pub struct Mesh<'a> {
    pub out: &'a mut Vec<Tri>,
    pub mat: u8,
    pub id: u16,
}

impl Mesh<'_> {
    pub fn tri(&mut self, a: V3, b: V3, c: V3, n: V3, col: V3) {
        self.out.push(Tri {
            v: [a, b, c],
            n,
            c: col,
            mat: self.mat,
            id: self.id,
        });
    }

    pub fn quad(&mut self, a: V3, b: V3, c: V3, d: V3, n: V3, col: V3) {
        self.tri(a, b, c, n, col);
        self.tri(a, c, d, n, col);
    }

    /// A box rotated by `yaw` around its vertical axis. `hl` is the half
    /// length along the heading, `hw` the half width. No bottom face.
    #[allow(clippy::too_many_arguments)]
    pub fn obox(&mut self, c: V2, yaw: f32, hl: f32, hw: f32, y0: f32, y1: f32, col: V3) {
        let f = V2::from_yaw(yaw);
        let r = f.right();
        let p = |a: f32, b: f32| c + f * (a * hl) + r * (b * hw);
        let k = [p(1.0, 1.0), p(1.0, -1.0), p(-1.0, -1.0), p(-1.0, 1.0)];
        let lo = |i: usize| k[i].at(y0);
        let hi = |i: usize| k[i].at(y1);
        let (fn3, rn3) = (f.at(0.0), r.at(0.0));
        self.quad(hi(0), hi(1), hi(2), hi(3), V3::UP, col);
        // Side faces are shaded slightly differently so edges stay readable.
        self.quad(lo(0), lo(1), hi(1), hi(0), fn3, col);
        self.quad(lo(2), lo(3), hi(3), hi(2), -fn3, col);
        self.quad(lo(3), lo(0), hi(0), hi(3), rn3, col);
        self.quad(lo(1), lo(2), hi(2), hi(1), -rn3, col);
    }

    /// A box placed relative to an object's position and heading.
    #[allow(clippy::too_many_arguments)]
    pub fn lbox(&mut self, pos: V2, yaw: f32, fo: f32, so: f32, hl: f32, hw: f32, y0: f32, y1: f32, col: V3) {
        let f = V2::from_yaw(yaw);
        self.obox(pos + f * fo + f.right() * so, yaw, hl, hw, y0, y1, col);
    }

    /// Four-sided pyramid (cone stand-in for fir trees).
    pub fn pyramid(&mut self, c: V2, yaw: f32, half: f32, y0: f32, y1: f32, col: V3) {
        let f = V2::from_yaw(yaw);
        let r = f.right();
        let k = [c + f * half, c + r * half, c - f * half, c - r * half];
        let apex = c.at(y1);
        for i in 0..4 {
            let a = k[i].at(y0);
            let b = k[(i + 1) % 4].at(y0);
            let mut n = (b - a).cross(apex - a).norm();
            let mid = (a + b) * 0.5;
            if n.dot(mid - c.at(y0)) < 0.0 {
                n = -n;
            }
            self.tri(a, b, apex, n, col);
        }
    }
}

// ----------------------------------------------------------------------
// Static scene
// ----------------------------------------------------------------------

pub const CHUNK_M: f32 = 48.0;

/// Fixed grid of chunks covering the map plus the forest margin.
#[derive(Clone, Copy, Debug)]
pub struct ChunkGrid {
    pub x0: f32,
    pub z0: f32,
    pub nx: i32,
    pub nz: i32,
}

impl ChunkGrid {
    pub fn new(world: &World) -> ChunkGrid {
        let size = world.size_m();
        ChunkGrid {
            x0: -MARGIN,
            z0: -MARGIN,
            nx: ((size.x + 2.0 * MARGIN) / CHUNK_M).ceil() as i32,
            nz: ((size.z + 2.0 * MARGIN) / CHUNK_M).ceil() as i32,
        }
    }

    pub fn index(&self, p: V2) -> usize {
        let i = clamp(((p.x - self.x0) / CHUNK_M).floor(), 0.0, (self.nx - 1) as f32) as i32;
        let j = clamp(((p.z - self.z0) / CHUNK_M).floor(), 0.0, (self.nz - 1) as f32) as i32;
        (j * self.nx + i) as usize
    }

    pub fn len(&self) -> usize {
        (self.nx * self.nz) as usize
    }
}

pub fn building_anchor(b: &Building) -> V2 {
    v2((b.x0 + b.x1) as f32 * 0.5 * TILE, (b.z0 + b.z1) as f32 * 0.5 * TILE)
}

/// The open sea beyond the last chunks, so it reaches the horizon.
fn open_sea(out: &mut Vec<Tri>, world: &World, grid: &ChunkGrid, ci: usize) {
    const FAR: f32 = 260.0;
    let (ci, cj) = (ci as i32 % grid.nx, ci as i32 / grid.nx);
    let (ax, az) = (grid.x0 + ci as f32 * CHUNK_M, grid.z0 + cj as f32 * CHUNK_M);
    let (bx, bz) = (ax + CHUNK_M, az + CHUNK_M);
    let mut m = Mesh {
        out,
        mat: M_GROUND,
        id: 0,
    };
    let mut sheet = |x0: f32, z0: f32, x1: f32, z1: f32| {
        let (i, j) = (
            ((x0 + x1) * 0.5 / TILE).floor() as i32,
            ((z0 + z1) * 0.5 / TILE).floor() as i32,
        );
        if world.tile(i, j) == Tile::Water {
            let y = world.corner_height(i, j);
            m.quad(v3(x0, y, z0), v3(x1, y, z0), v3(x1, y, z1), v3(x0, y, z1), V3::UP, SNOW);
        }
    };
    let ends = |c: i32, n: i32, lo: f32, hi: f32| {
        let below = (c == 0).then_some((lo - FAR, lo));
        let above = (c == n - 1).then_some((hi, hi + FAR));
        [below, above].into_iter().flatten().collect::<Vec<_>>()
    };
    let (xs, zs) = (ends(ci, grid.nx, ax, bx), ends(cj, grid.nz, az, bz));
    for k in 0..(CHUNK_M / TILE) as i32 {
        let o = k as f32 * TILE;
        for &(x0, x1) in &xs {
            sheet(x0, az + o, x1, az + o + TILE);
        }
        for &(z0, z1) in &zs {
            sheet(ax + o, z0, ax + o + TILE, z1);
        }
    }
    for &(x0, x1) in &xs {
        for &(z0, z1) in &zs {
            sheet(x0, z0, x1, z1);
        }
    }
}

/// The ground of a chunk: two triangles per tile, split like `World::height`.
pub fn ground_mesh(out: &mut Vec<Tri>, world: &World, grid: &ChunkGrid, ci: usize) {
    const N: i32 = (CHUNK_M / TILE) as i32;
    open_sea(out, world, grid, ci);
    let first = |c0: f32, k: i32| ((c0 + k as f32 * CHUNK_M) / TILE).round() as i32;
    let i0 = first(grid.x0, ci as i32 % grid.nx);
    let j0 = first(grid.z0, ci as i32 / grid.nx);
    let mut m = Mesh {
        out,
        mat: M_GROUND,
        id: 0,
    };
    let at = |i: i32, j: i32| v3(i as f32 * TILE, world.corner_height(i, j), j as f32 * TILE);
    for j in j0..j0 + N {
        for i in i0..i0 + N {
            let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));
            for t in [[a, b, c], [a, c, d]] {
                let n = (t[2] - t[0]).cross(t[1] - t[0]).norm();
                m.tri(t[0], t[1], t[2], n, SNOW);
            }
        }
    }
}

fn finish_chunk(tris: Vec<Tri>) -> Chunk {
    let mut min = v3(f32::MAX, f32::MAX, f32::MAX);
    let mut max = v3(f32::MIN, f32::MIN, f32::MIN);
    for t in &tris {
        for v in t.v {
            min = v3(min.x.min(v.x), min.y.min(v.y), min.z.min(v.z));
            max = v3(max.x.max(v.x), max.y.max(v.y), max.z.max(v.z));
        }
    }
    static REV: AtomicU32 = AtomicU32::new(1);
    Chunk {
        min,
        max,
        tris,
        rev: REV.fetch_add(1, Ordering::Relaxed),
    }
}

/// Build every chunk of the static city. The result is indexed like `ChunkGrid`.
pub fn build_static(world: &World) -> (ChunkGrid, Vec<Chunk>) {
    let grid = ChunkGrid::new(world);
    let mut buckets: Vec<Vec<Tri>> = vec![Vec::new(); grid.len()];
    for (ci, b) in buckets.iter_mut().enumerate() {
        ground_mesh(b, world, &grid, ci);
    }
    for (bi, b) in world.buildings.iter().enumerate() {
        let season = world.season_at(building_anchor(b).x, building_anchor(b).z);
        building_mesh(&mut buckets[grid.index(building_anchor(b))], world, bi, b, season);
    }
    for (pi, p) in world.props.iter().enumerate() {
        prop_mesh(&mut buckets[grid.index(v2(p.x, p.z))], world, pi);
    }
    for j in 0..world.h {
        for i in 0..world.w {
            let c = v2((i as f32 + 0.5) * TILE, (j as f32 + 0.5) * TILE);
            railings(&mut buckets[grid.index(c)], world, i, j);
        }
    }
    (grid, buckets.into_iter().map(finish_chunk).collect())
}

/// Rebuild one chunk, e.g. after a prop in it was destroyed.
pub fn build_chunk(world: &World, grid: &ChunkGrid, ci: usize) -> Chunk {
    let mut tris = Vec::new();
    ground_mesh(&mut tris, world, grid, ci);
    for (bi, b) in world.buildings.iter().enumerate() {
        if grid.index(building_anchor(b)) == ci {
            building_mesh(
                &mut tris,
                world,
                bi,
                b,
                world.season_at(building_anchor(b).x, building_anchor(b).z),
            );
        }
    }
    for (pi, p) in world.props.iter().enumerate() {
        if grid.index(v2(p.x, p.z)) == ci {
            prop_mesh(&mut tris, world, pi);
        }
    }
    for j in 0..world.h {
        for i in 0..world.w {
            if grid.index(v2((i as f32 + 0.5) * TILE, (j as f32 + 0.5) * TILE)) == ci {
                railings(&mut tris, world, i, j);
            }
        }
    }
    finish_chunk(tris)
}

/// Bridge railings where a road runs along water.
pub fn railings(out: &mut Vec<Tri>, world: &World, i: i32, j: i32) {
    let t = world.tile(i, j);
    if !t.is_road() || t == Tile::Cross {
        return;
    }
    let grey = v3(0.55, 0.56, 0.58);
    let start = out.len();
    let mut m = Mesh {
        out,
        mat: M_PLAIN,
        id: 0,
    };
    let (x0, z0) = (i as f32 * TILE, j as f32 * TILE);
    for (d, &(dx, dz)) in DIRS.iter().enumerate() {
        if world.tile(i + dx, j + dz) != Tile::Water {
            continue;
        }
        // Only the sides of the road, not across it.
        let across_h = matches!(t, Tile::RoadH | Tile::CrossH) && dz != 0;
        let across_v = matches!(t, Tile::RoadV | Tile::CrossV) && dx != 0;
        if !(across_h || across_v) {
            continue;
        }
        let c = v2(
            x0 + TILE * 0.5 + dx as f32 * (TILE * 0.5 - 0.15),
            z0 + TILE * 0.5 + dz as f32 * (TILE * 0.5 - 0.15),
        );
        let yaw = dir_yaw(d) + std::f32::consts::FRAC_PI_2;
        m.obox(c, yaw, TILE * 0.5, 0.1, 0.75, 0.95, grey);
        for k in [-1.0, 0.0, 1.0] {
            m.lbox(c, yaw, k * 1.6, 0.0, 0.07, 0.07, 0.0, 0.8, grey * 0.8);
        }
    }
    for v in out[start..].iter_mut().flat_map(|t| t.v.iter_mut()) {
        v.y += world.height(v.x, v.z);
    }
}

/// Lights of the static scene that are still working.
pub fn static_lights(world: &World) -> Vec<StaticLight> {
    let mut lights = Vec::new();
    for (pi, p) in world.props.iter().enumerate() {
        if world.prop_broken[pi] {
            continue;
        }
        let pos = v2(p.x, p.z);
        let ground = world.height(p.x, p.z);
        match p.kind {
            PropKind::Lamp => {
                let head = pos + V2::from_yaw(p.rot) * 1.1;
                lights.push(StaticLight {
                    light: Light {
                        pos: head.at(5.0 + ground),
                        col: v3(1.0, 0.78, 0.48) * 1.25,
                        radius: 13.0,
                    },
                    always: false,
                });
            }
            PropKind::XmasTree => {
                for (k, (h, col)) in [
                    (3.0, v3(1.0, 0.35, 0.25)),
                    (7.0, v3(0.4, 1.0, 0.45)),
                    (11.0, v3(1.0, 0.85, 0.35)),
                ]
                .into_iter()
                .enumerate()
                {
                    let off = V2::from_yaw(k as f32 * 2.1) * 4.5;
                    lights.push(StaticLight {
                        light: Light {
                            pos: (pos + off).at(h + ground),
                            col: col * 0.9,
                            radius: 16.0,
                        },
                        always: true,
                    });
                }
            }
            _ => {}
        }
    }
    lights
}

fn prop_mesh(out: &mut Vec<Tri>, world: &World, pi: usize) {
    let start = out.len();
    prop_shape(out, world, pi);
    let p = &world.props[pi];
    lift(&mut out[start..], world.height(p.x, p.z) - 0.05);
}

fn prop_shape(out: &mut Vec<Tri>, world: &World, pi: usize) {
    let p = &world.props[pi];
    let pos = v2(p.x, p.z);
    let broken = world.prop_broken[pi];
    let season = world.season_at(p.x, p.z);
    match (p.kind, broken) {
        (PropKind::Tree, _) => tree_mesh(out, pos, p.rot, season),
        (PropKind::Oak, _) => oak_mesh(out, pos, p.rot, season),
        (PropKind::Bush, false) => bush_mesh(out, pos, p.rot, season),
        (PropKind::Bush, true) => {
            let mut m = Mesh {
                out,
                mat: M_PLAIN,
                id: 0,
            };
            for k in 0..4 {
                m.lbox(
                    pos,
                    p.rot + k as f32 * 1.3,
                    0.25,
                    0.0,
                    0.25,
                    0.04,
                    0.0,
                    0.25,
                    v3(0.32, 0.22, 0.14),
                );
            }
        }
        (PropKind::Lamp, false) => lamp_mesh(out, pos, p.rot),
        (PropKind::Lamp, true) => {
            // Knocked over: the pole lies on the ground pointing away from the road.
            let dark = v3(0.18, 0.19, 0.22);
            let yaw = p.rot + 2.6;
            let mut m = Mesh {
                out,
                mat: M_PLAIN,
                id: 0,
            };
            m.obox(pos, 0.0, 0.14, 0.14, 0.0, 0.35, dark);
            m.lbox(pos, yaw, 2.8, 0.0, 2.8, 0.09, 0.0, 0.18, dark);
            m.lbox(pos, yaw, 5.7, 0.3, 0.25, 0.15, 0.0, 0.22, v3(0.45, 0.42, 0.38));
        }
        (PropKind::Snowman, false) => snowman_mesh(out, pos, p.rot),
        (PropKind::Snowman, true) => {
            let mut m = Mesh {
                out,
                mat: M_PLAIN,
                id: 0,
            };
            m.mat = M_SNOW;
            m.obox(pos, p.rot, 0.7, 0.6, 0.0, 0.3, SNOW);
            m.lbox(pos, p.rot, 0.5, 0.4, 0.25, 0.25, 0.0, 0.42, SNOW);
            m.lbox(pos, p.rot, -0.7, -0.2, 0.17, 0.17, 0.0, 0.2, v3(0.08, 0.08, 0.1));
            m.lbox(pos, p.rot, 0.2, -0.6, 0.1, 0.04, 0.0, 0.06, v3(0.95, 0.45, 0.1));
        }
        (PropKind::Bench, false) => bench_mesh(out, pos, p.rot, season == Season::Winter),
        (PropKind::Bench, true) => {
            let wood = v3(0.40, 0.26, 0.16);
            let mut m = Mesh {
                out,
                mat: M_PLAIN,
                id: 0,
            };
            m.lbox(pos, p.rot + 0.5, 0.3, 0.2, 0.7, 0.08, 0.0, 0.08, wood);
            m.lbox(pos, p.rot - 0.4, -0.4, -0.3, 0.6, 0.08, 0.0, 0.08, wood);
            m.lbox(pos, p.rot + 1.4, 0.0, 0.5, 0.25, 0.05, 0.0, 0.4, v3(0.15, 0.15, 0.17));
        }
        (PropKind::XmasTree, _) => xmas_tree_mesh(out, pos, world.seed),
        (PropKind::Signal, false) => {
            let dark = v3(0.14, 0.15, 0.17);
            let mut m = Mesh {
                out,
                mat: M_PLAIN,
                id: 0,
            };
            m.obox(pos, p.rot, 0.07, 0.07, 0.0, 2.6, dark);
            m.obox(pos, p.rot, 0.12, 0.17, 2.55, 3.55, dark);
        }
        (PropKind::Signal, true) => {
            let mut m = Mesh {
                out,
                mat: M_PLAIN,
                id: 0,
            };
            m.lbox(pos, p.rot + 0.8, 1.5, 0.0, 1.6, 0.08, 0.0, 0.16, v3(0.14, 0.15, 0.17));
        }
    }
}

/// A building on its foundation, in world space.
pub fn building_mesh(out: &mut Vec<Tri>, world: &World, bi: usize, b: &Building, season: Season) {
    let start = out.len();
    let (base, foot) = world.terrain.footing[bi];
    if world.razed[bi] {
        rubble_mesh(out, world, bi);
        return;
    }
    building_shape(out, bi, b, season, foot - base);
    lift(&mut out[start..], base);
}

/// A heap of broken walls where a building stood.
pub fn rubble_mesh(out: &mut Vec<Tri>, world: &World, bi: usize) {
    let b = &world.buildings[bi];
    let (base, foot) = world.terrain.footing[bi];
    let (ax, az) = (b.x0 as f32 * TILE, b.z0 as f32 * TILE);
    let (bx, bz) = (b.x1 as f32 * TILE, b.z1 as f32 * TILE);
    let grey = v3(0.54, 0.53, 0.52);
    let mut m = Mesh {
        out,
        mat: M_PLAIN,
        id: 0,
    };
    let c = v2((ax + bx) * 0.5, (az + bz) * 0.5);
    m.obox(
        c,
        0.0,
        (bx - ax) * 0.5,
        (bz - az) * 0.5,
        foot,
        base + 0.1,
        b.color * 0.6,
    );
    let n = ((bx - ax) * (bz - az) / 7.0) as u32;
    for k in 0..n {
        let r = |q: u32| hashf(hash3(bi as i32, k as i32, q as i32));
        let p = v2(lerp(ax + 0.8, bx - 0.8, r(1)), lerp(az + 0.8, bz - 0.8, r(2)));
        // Higher towards the middle.
        let edge = (p.x - ax).min(bx - p.x).min(p.z - az).min(bz - p.z);
        let top = 0.5 + (RUBBLE - 0.5) * clamp(edge / 4.0, 0.0, 1.0) * (0.5 + 0.5 * r(3));
        let col = if r(4) < 0.45 {
            b.color * 0.75
        } else {
            grey * (0.7 + 0.6 * r(5))
        };
        m.obox(p, r(6) * 3.0, 0.5 + r(7) * 1.1, 0.3 + r(8) * 0.7, base, base + top, col);
    }
}

/// The same around height 0; the walls start at `foot` (below 0).
fn building_shape(out: &mut Vec<Tri>, bi: usize, b: &Building, season: Season, foot: f32) {
    let (ax, az) = (b.x0 as f32 * TILE, b.z0 as f32 * TILE);
    let (bx, bz) = (b.x1 as f32 * TILE, b.z1 as f32 * TILE);
    let id = (bi + 1) as u16;
    let h = b.height;
    let c = b.color;
    let mut m = Mesh { out, mat: M_WALL, id };
    let (a, bb, cc, d) = (v3(ax, foot, az), v3(bx, foot, az), v3(bx, foot, bz), v3(ax, foot, bz));
    let up = v3(0.0, h - foot, 0.0);
    m.quad(a, bb, bb + up, a + up, v3(0.0, 0.0, -1.0), c);
    m.quad(bb, cc, cc + up, bb + up, v3(1.0, 0.0, 0.0), c);
    m.quad(cc, d, d + up, cc + up, v3(0.0, 0.0, 1.0), c);
    m.quad(d, a, a + up, d + up, v3(-1.0, 0.0, 0.0), c);
    let hs = hash_u32(id as u32);
    let winter = season == Season::Winter;
    if h <= 7.5 {
        // Houses: a gable roof along the longer side, snowy in winter.
        let (roof, mat) = if winter {
            (v3(0.88, 0.90, 0.94), M_SNOW)
        } else {
            (
                [v3(0.55, 0.22, 0.16), v3(0.30, 0.30, 0.33), v3(0.45, 0.30, 0.22)][hs as usize % 3],
                M_ROOF,
            )
        };
        gable_roof(&mut m, ax, az, bx, bz, h, roof, mat, c);
        return;
    }
    if winter {
        m.mat = M_SNOW;
        m.quad(a + up, bb + up, cc + up, d + up, V3::UP, v3(0.86, 0.88, 0.92));
    } else {
        m.mat = M_ROOF;
        m.quad(a + up, bb + up, cc + up, d + up, V3::UP, v3(0.34, 0.33, 0.35));
    }
    // A small structure on top of taller buildings.
    if h > 12.0 && !hs.is_multiple_of(3) {
        let cx = lerp(ax + 1.5, bx - 1.5, hashf(hs));
        let cz = lerp(az + 1.5, bz - 1.5, hashf(hash_u32(hs)));
        m.mat = M_PLAIN;
        m.obox(v2(cx, cz), 0.0, 1.1, 1.0, h, h + 2.2, c * 0.8);
    }
}

/// Gable roof over a house: the ridge runs along the longer side.
#[allow(clippy::too_many_arguments)]
fn gable_roof(m: &mut Mesh, ax: f32, az: f32, bx: f32, bz: f32, h: f32, roof: V3, mat: u8, wall: V3) {
    let along_x = bx - ax >= bz - az;
    let rise = 1.0 + 0.25 * if along_x { bz - az } else { bx - ax };
    let top = h + rise;
    m.mat = mat;
    if along_x {
        let mz = (az + bz) * 0.5;
        let (n1, n2) = (v3(0.0, mz - az, -rise).norm(), v3(0.0, bz - mz, rise).norm());
        m.quad(v3(ax, h, az), v3(bx, h, az), v3(bx, top, mz), v3(ax, top, mz), n1, roof);
        m.quad(
            v3(bx, h, bz),
            v3(ax, h, bz),
            v3(ax, top, mz),
            v3(bx, top, mz),
            n2,
            roof * 0.92,
        );
        m.mat = M_WALL;
        m.tri(v3(ax, h, bz), v3(ax, h, az), v3(ax, top, mz), v3(-1.0, 0.0, 0.0), wall);
        m.tri(v3(bx, h, az), v3(bx, h, bz), v3(bx, top, mz), v3(1.0, 0.0, 0.0), wall);
    } else {
        let mx = (ax + bx) * 0.5;
        let (n1, n2) = (v3(-rise, mx - ax, 0.0).norm(), v3(rise, bx - mx, 0.0).norm());
        m.quad(v3(ax, h, bz), v3(ax, h, az), v3(mx, top, az), v3(mx, top, bz), n1, roof);
        m.quad(
            v3(bx, h, az),
            v3(bx, h, bz),
            v3(mx, top, bz),
            v3(mx, top, az),
            n2,
            roof * 0.92,
        );
        m.mat = M_WALL;
        m.tri(v3(ax, h, az), v3(bx, h, az), v3(mx, top, az), v3(0.0, 0.0, -1.0), wall);
        m.tri(v3(bx, h, bz), v3(ax, h, bz), v3(mx, top, bz), v3(0.0, 0.0, 1.0), wall);
    }
}

/// Pine: evergreen, with snow on the top in winter.
fn tree_mesh(out: &mut Vec<Tri>, pos: V2, rot: f32, season: Season) {
    let s = 0.8 + 0.5 * hashf(hash_u32(rot.to_bits()));
    let green = v3(0.13, 0.30, 0.20);
    let mut m = Mesh {
        out,
        mat: M_PLAIN,
        id: 0,
    };
    m.obox(pos, rot, 0.18, 0.18, 0.0, 1.2 * s, v3(0.32, 0.22, 0.15));
    m.mat = M_FOLIAGE;
    m.pyramid(pos, rot, 1.7 * s, 0.9 * s, 3.2 * s, green);
    m.pyramid(pos, rot + 0.4, 1.3 * s, 2.3 * s, 4.4 * s, green * 1.1);
    if season == Season::Winter {
        m.pyramid(pos, rot + 0.8, 0.9 * s, 3.5 * s, 5.5 * s, green * 1.2);
        m.mat = M_SNOW;
        m.pyramid(pos, rot + 0.8, 0.45 * s, 4.8 * s, 5.9 * s, SNOW);
    } else {
        m.pyramid(pos, rot + 0.8, 0.9 * s, 3.5 * s, 5.9 * s, green * 1.2);
    }
}

/// Leafy tree: bare branches in winter, blossom in spring, green in summer
/// and orange, red or yellow in autumn.
fn oak_mesh(out: &mut Vec<Tri>, pos: V2, rot: f32, season: Season) {
    let h = hash_u32(rot.to_bits());
    let s = 0.85 + 0.4 * hashf(h);
    let bark = v3(0.30, 0.22, 0.16);
    let mut m = Mesh {
        out,
        mat: M_PLAIN,
        id: 0,
    };
    m.obox(pos, rot, 0.2, 0.2, 0.0, 2.6 * s, bark);
    if season == Season::Winter {
        for k in 0..4 {
            let a = rot + k as f32 * 1.6;
            m.lbox(
                pos,
                a,
                0.7 * s,
                0.0,
                0.7 * s,
                0.07,
                2.2 * s + k as f32 * 0.5,
                2.36 * s + k as f32 * 0.5,
                bark,
            );
        }
        m.mat = M_SNOW;
        m.lbox(pos, rot + 1.6, 0.9 * s, 0.0, 0.5 * s, 0.09, 2.86 * s, 2.96 * s, SNOW);
        return;
    }
    let leaf = match season {
        Season::Spring => v3(0.45, 0.70, 0.30),
        Season::Summer => v3(0.18, 0.42, 0.14),
        _ => [v3(0.88, 0.45, 0.10), v3(0.78, 0.22, 0.10), v3(0.92, 0.72, 0.18)][h as usize % 3],
    };
    m.mat = M_FOLIAGE;
    m.obox(pos, rot, 1.6 * s, 1.6 * s, 2.2 * s, 4.4 * s, leaf);
    m.lbox(
        pos,
        rot,
        0.4 * s,
        0.3 * s,
        1.1 * s,
        1.1 * s,
        4.4 * s,
        5.6 * s,
        leaf * 1.1,
    );
    m.lbox(
        pos,
        rot + 0.7,
        -0.6 * s,
        -0.5 * s,
        0.9 * s,
        0.9 * s,
        3.4 * s,
        5.0 * s,
        leaf * 0.9,
    );
    if season == Season::Spring {
        // Blossom.
        let pink = v3(0.98, 0.75, 0.85);
        for k in 0..4 {
            let a = rot + k as f32 * 1.7;
            m.lbox(
                pos,
                a,
                1.3 * s,
                0.4,
                0.35,
                0.35,
                3.6 * s + 0.3 * k as f32,
                4.3 * s + 0.3 * k as f32,
                pink,
            );
        }
    }
}

fn bush_mesh(out: &mut Vec<Tri>, pos: V2, rot: f32, season: Season) {
    let mut m = Mesh {
        out,
        mat: M_FOLIAGE,
        id: 0,
    };
    let (green, flower) = match season {
        Season::Winter => {
            m.mat = M_SNOW;
            m.obox(pos, rot, 0.6, 0.55, 0.0, 0.7, SNOW);
            m.mat = M_PLAIN;
            m.lbox(pos, rot, 0.3, 0.2, 0.04, 0.04, 0.6, 1.0, v3(0.3, 0.22, 0.15));
            m.lbox(pos, rot, -0.2, -0.3, 0.04, 0.04, 0.6, 0.9, v3(0.3, 0.22, 0.15));
            return;
        }
        Season::Spring => (v3(0.35, 0.62, 0.25), Some(v3(0.98, 0.65, 0.80))),
        Season::Summer => (v3(0.20, 0.45, 0.16), Some(v3(0.98, 0.95, 0.85))),
        Season::Autumn => (v3(0.62, 0.25, 0.12), None),
    };
    m.obox(pos, rot, 0.65, 0.6, 0.0, 0.9, green);
    m.obox(pos, rot + 0.6, 0.45, 0.45, 0.9, 1.2, green * 1.1);
    if let Some(f) = flower {
        m.mat = M_PLAIN;
        m.lbox(pos, rot, 0.5, 0.3, 0.12, 0.12, 0.85, 1.0, f);
        m.lbox(pos, rot, -0.3, -0.5, 0.12, 0.12, 0.85, 1.0, f);
        m.lbox(pos, rot + 0.6, 0.1, 0.1, 0.12, 0.12, 1.15, 1.28, f);
    }
}

fn lamp_mesh(out: &mut Vec<Tri>, pos: V2, rot: f32) {
    let dark = v3(0.18, 0.19, 0.22);
    let mut m = Mesh {
        out,
        mat: M_PLAIN,
        id: 0,
    };
    m.obox(pos, rot, 0.09, 0.09, 0.0, 5.6, dark);
    m.lbox(pos, rot, 0.55, 0.0, 0.55, 0.05, 5.45, 5.55, dark);
    m.mat = M_LAMP;
    m.lbox(pos, rot, 1.1, 0.0, 0.25, 0.14, 5.2, 5.42, v3(1.0, 0.85, 0.6));
}

fn snowman_mesh(out: &mut Vec<Tri>, pos: V2, rot: f32) {
    let mut m = Mesh {
        out,
        mat: M_SNOW,
        id: 0,
    };
    m.obox(pos, rot, 0.45, 0.45, 0.0, 0.8, SNOW);
    m.obox(pos, rot + 0.3, 0.33, 0.33, 0.8, 1.35, SNOW);
    m.obox(pos, rot, 0.22, 0.22, 1.35, 1.75, SNOW);
    m.mat = M_PLAIN;
    m.obox(pos, rot, 0.25, 0.25, 1.28, 1.38, v3(0.75, 0.12, 0.12)); // scarf
    m.lbox(pos, rot, 0.3, 0.0, 0.1, 0.04, 1.52, 1.58, v3(0.95, 0.45, 0.1)); // carrot
    m.obox(pos, rot, 0.17, 0.17, 1.75, 2.0, v3(0.08, 0.08, 0.1)); // hat
}

fn bench_mesh(out: &mut Vec<Tri>, pos: V2, rot: f32, snowy: bool) {
    let wood = v3(0.40, 0.26, 0.16);
    let iron = v3(0.15, 0.15, 0.17);
    let mut m = Mesh {
        out,
        mat: M_PLAIN,
        id: 0,
    };
    for side in [-0.75, 0.75] {
        m.lbox(pos, rot, side, 0.0, 0.05, 0.25, 0.0, 0.45, iron);
    }
    m.obox(pos, rot, 0.9, 0.25, 0.42, 0.5, wood);
    if snowy {
        m.mat = M_SNOW;
        m.obox(pos, rot, 0.88, 0.24, 0.5, 0.56, SNOW);
        m.mat = M_PLAIN;
    }
    m.lbox(pos, rot, 0.0, -0.25, 0.9, 0.04, 0.5, 0.95, wood);
}

fn xmas_tree_mesh(out: &mut Vec<Tri>, pos: V2, seed: u64) {
    let green = v3(0.10, 0.32, 0.18);
    let mut m = Mesh {
        out,
        mat: M_PLAIN,
        id: 0,
    };
    m.obox(pos, 0.0, 0.5, 0.5, 0.0, 1.5, v3(0.3, 0.2, 0.12));
    m.obox(pos, 0.0, 1.6, 1.6, 0.0, 0.6, v3(0.55, 0.12, 0.1)); // base
    m.mat = M_FOLIAGE;
    let layers = 6;
    for l in 0..layers {
        let t = l as f32 / layers as f32;
        let half = lerp(4.6, 1.1, t);
        let y0 = 1.2 + l as f32 * 2.0;
        m.pyramid(pos, l as f32 * 0.4, half, y0, y0 + 3.2, green * (1.0 + 0.08 * l as f32));
    }
    // Star on top.
    m.mat = M_EMIT;
    m.obox(pos, 0.785, 0.45, 0.45, 14.2, 15.1, v3(1.0, 0.9, 0.35));
    // Light bulbs spiralling around the cone.
    m.mat = M_XMAS;
    let colors = [
        v3(1.0, 0.2, 0.2),
        v3(0.3, 1.0, 0.3),
        v3(0.3, 0.5, 1.0),
        v3(1.0, 0.85, 0.2),
        v3(1.0, 0.4, 1.0),
    ];
    let mut rng = Rng::new(seed ^ 0xC0FFEE);
    for k in 0..90 {
        let t = k as f32 / 90.0;
        let y = 1.8 + t * 12.0;
        let radius = lerp(4.2, 0.6, t) * rng.rangef(0.8, 0.95);
        let a = t * 40.0;
        let p = pos + V2::from_yaw(a) * radius;
        let col = colors[k % colors.len()];
        m.obox(p, a, 0.18, 0.18, y, y + 0.32, col);
    }
}

// ----------------------------------------------------------------------
// Dynamic objects
// ----------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub struct CarLook {
    pub color: V3,
    pub roof_snow: bool,
    pub lights_on: bool,
    pub braking: bool,
    /// Burnt-out wreck.
    pub wrecked: bool,
    pub police: bool,
    /// Light bar of a police car: 0 = off, 1 = red, 2 = blue.
    pub flash: u8,
}

impl CarLook {
    pub fn wreck() -> CarLook {
        CarLook {
            color: V3::ZERO,
            roof_snow: false,
            lights_on: false,
            braking: false,
            wrecked: true,
            police: false,
            flash: 0,
        }
    }
}

/// A moving thing in the frame. The terminal renderer turns these into a few
/// boxes (`entity_mesh`), the 3D window into detailed models.
#[derive(Clone, Copy, Debug)]
pub enum Entity {
    Car {
        pos: V2,
        yaw: f32,
        look: CarLook,
        player: bool,
    },
    Person {
        pos: V2,
        yaw: f32,
        look: PersonLook,
        pose: Pose,
        player: bool,
    },
    /// The lamps of a traffic light; the post is part of the static city.
    Signal { pos: V2, yaw: f32, phase: Phase },
}

/// Height of the red lamp of a traffic light and the distance between lamps.
pub const SIGNAL_TOP: f32 = 3.35;
pub const SIGNAL_STEP: f32 = 0.3;

pub fn signal_lamp(phase: Phase) -> (f32, V3) {
    match phase {
        Phase::Red => (SIGNAL_TOP, v3(1.0, 0.10, 0.08)),
        Phase::Yellow => (SIGNAL_TOP - SIGNAL_STEP, v3(1.0, 0.75, 0.10)),
        Phase::Green => (SIGNAL_TOP - 2.0 * SIGNAL_STEP, v3(0.10, 1.0, 0.35)),
    }
}

/// How an entity stands on the ground: cars tilt with it, people don't.
pub fn entity_stand(world: &World, e: &Entity) -> Stand {
    match e {
        Entity::Car { pos, yaw, .. } => world.stand(*pos, *yaw, 1.4, 0.8),
        Entity::Person { pos, yaw, pose, .. } if pose.down => world.stand(*pos, *yaw, 0.8, 0.3),
        Entity::Person { pos, yaw, .. } | Entity::Signal { pos, yaw, .. } => world.upright(*pos, *yaw),
    }
}

/// Move triangles built on flat ground around `pos` to where `s` stands.
pub fn put(tris: &mut [Tri], pos: V2, yaw: f32, s: &Stand) {
    let f = V2::from_yaw(yaw).at(0.0);
    let r = V2::from_yaw(yaw).right().at(0.0);
    let local = |d: V3| s.dir(v3(d.dot(f), d.y, d.dot(r)));
    for t in tris {
        t.v = t.v.map(|v| s.pos + local(v - pos.at(0.0)));
        t.n = local(t.n);
    }
}

/// Lift triangles built on flat ground.
pub fn lift(tris: &mut [Tri], y: f32) {
    for v in tris.iter_mut().flat_map(|t| t.v.iter_mut()) {
        v.y += y;
    }
}

/// Terminal model of an entity, with its contact shadow.
pub fn entity_mesh(out: &mut Vec<Tri>, world: &World, e: &Entity) {
    let start = out.len();
    let player = match e {
        Entity::Car { pos, yaw, look, player } => {
            car_mesh(out, *pos, *yaw, look);
            *player
        }
        Entity::Person {
            pos,
            yaw,
            look,
            pose,
            player,
        } => {
            person_mesh(out, *pos, *yaw, look, pose);
            *player
        }
        Entity::Signal { pos, yaw, phase } => {
            let (y, col) = signal_lamp(*phase);
            let mut m = Mesh {
                out,
                mat: M_EMIT,
                id: MARKER_ID,
            };
            // Larger than life: a true-size lamp is less than a pixel.
            m.lbox(*pos, *yaw, 0.12, 0.0, 0.2, 0.24, y - 0.2, y + 0.2, col);
            false
        }
    };
    if player {
        for t in &mut out[start..] {
            t.id = PLAYER_ID;
        }
    }
    let (Entity::Car { pos, yaw, .. } | Entity::Person { pos, yaw, .. } | Entity::Signal { pos, yaw, .. }) = e;
    put(&mut out[start..], *pos, *yaw, &entity_stand(world, e));
    match e {
        Entity::Car { pos, yaw, .. } => shadow(out, world, *pos, *yaw, CAR_HALF_LEN + 0.3, CAR_HALF_WID + 0.35),
        Entity::Person { pos, yaw, pose, .. } if !pose.down => shadow(out, world, *pos, *yaw, 0.45, 0.45),
        Entity::Person { .. } | Entity::Signal { .. } => {}
    }
}

pub const CAR_HALF_LEN: f32 = 2.2;
pub const CAR_HALF_WID: f32 = 0.9;

pub fn car_mesh(out: &mut Vec<Tri>, pos: V2, yaw: f32, look: &CarLook) {
    if look.wrecked {
        let burnt = v3(0.13, 0.12, 0.12);
        let mut m = Mesh {
            out,
            mat: M_PLAIN,
            id: 0,
        };
        m.obox(pos, yaw, CAR_HALF_LEN, CAR_HALF_WID, 0.15, 0.8, burnt);
        m.lbox(pos, yaw, -0.35, 0.0, 1.1, 0.78, 0.8, 1.3, v3(0.07, 0.07, 0.07));
        m.lbox(pos, yaw, -0.35, 0.0, 0.9, 0.7, 1.3, 1.36, SNOW * 0.8);
        return;
    }
    let mut m = Mesh {
        out,
        mat: M_PLAIN,
        id: 0,
    };
    let tyre = v3(0.06, 0.06, 0.07);
    for fo in [-1.4, 1.4] {
        for so in [-0.82, 0.82] {
            m.lbox(pos, yaw, fo, so, 0.36, 0.13, 0.0, 0.62, tyre);
        }
    }
    m.obox(pos, yaw, CAR_HALF_LEN, CAR_HALF_WID, 0.3, 0.95, look.color);
    if look.police {
        m.obox(pos, yaw, 1.5, CAR_HALF_WID + 0.02, 0.55, 0.78, v3(0.08, 0.18, 0.60));
        for (so, lit, col) in [
            (-0.3, look.flash == 1, v3(1.0, 0.1, 0.08)),
            (0.3, look.flash == 2, v3(0.15, 0.3, 1.0)),
        ] {
            m.mat = if lit { M_EMIT } else { M_PLAIN };
            m.lbox(
                pos,
                yaw,
                -0.4,
                so,
                0.16,
                0.28,
                1.55,
                1.75,
                if lit { col } else { col * 0.5 },
            );
        }
        m.mat = M_PLAIN;
    }
    // A darker sill along the bottom makes the body read as a car shape.
    m.obox(
        pos,
        yaw,
        CAR_HALF_LEN - 0.3,
        CAR_HALF_WID + 0.03,
        0.3,
        0.45,
        look.color * 0.55,
    );
    // Cabin: glass all round, pillars in body colour, a roof slab on top.
    m.lbox(pos, yaw, -0.35, 0.0, 1.15, 0.8, 0.95, 1.45, v3(0.14, 0.17, 0.22));
    for fo in [0.75, -0.3, -1.45] {
        m.lbox(pos, yaw, fo, 0.0, 0.08, 0.82, 0.95, 1.45, look.color * 0.9);
    }
    let roof = if look.roof_snow { SNOW } else { look.color };
    m.lbox(pos, yaw, -0.35, 0.0, 1.05, 0.8, 1.45, 1.55, roof);
    // Number plates.
    m.lbox(pos, yaw, 2.27, 0.0, 0.02, 0.28, 0.38, 0.5, v3(0.92, 0.92, 0.88));
    m.lbox(pos, yaw, -2.27, 0.0, 0.02, 0.28, 0.38, 0.5, v3(0.92, 0.92, 0.88));
    // Bumpers.
    m.lbox(pos, yaw, 2.2, 0.0, 0.06, 0.88, 0.3, 0.5, v3(0.2, 0.2, 0.22));
    m.lbox(pos, yaw, -2.2, 0.0, 0.06, 0.88, 0.3, 0.5, v3(0.2, 0.2, 0.22));
    let (head_mat, head_col) = if look.lights_on {
        (M_EMIT, v3(1.0, 0.97, 0.85))
    } else {
        (M_PLAIN, v3(0.75, 0.78, 0.8))
    };
    let tail = if look.braking {
        v3(1.0, 0.1, 0.08)
    } else if look.lights_on {
        v3(0.75, 0.05, 0.04)
    } else {
        v3(0.45, 0.06, 0.05)
    };
    let tail_mat = if look.braking || look.lights_on {
        M_EMIT
    } else {
        M_PLAIN
    };
    for so in [-0.6, 0.6] {
        m.mat = head_mat;
        m.lbox(pos, yaw, 2.21, so, 0.05, 0.2, 0.6, 0.8, head_col);
        m.mat = tail_mat;
        m.lbox(pos, yaw, -2.21, so, 0.05, 0.18, 0.62, 0.8, tail);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PersonLook {
    pub coat: V3,
    pub hat: V3,
}

/// What a person carries in their right hand.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Held {
    Nothing,
    Snowball,
    Pistol,
    Rocket,
}

#[derive(Clone, Copy, Debug)]
pub struct Pose {
    /// Walking cycle phase; legs swing only when `moving`.
    pub phase: f32,
    pub moving: bool,
    /// Knocked down, lying in the snow.
    pub down: bool,
    pub held: Held,
}

pub fn person_mesh(out: &mut Vec<Tri>, pos: V2, yaw: f32, look: &PersonLook, pose: &Pose) {
    let mut m = Mesh {
        out,
        mat: M_PLAIN,
        id: 0,
    };
    let pants = v3(0.12, 0.13, 0.18);
    if pose.down {
        // Lying flat along the heading: legs, body, head.
        m.lbox(pos, yaw, -0.55, 0.0, 0.42, 0.2, 0.0, 0.2, pants);
        m.lbox(pos, yaw, 0.25, 0.0, 0.35, 0.27, 0.0, 0.3, look.coat);
        m.lbox(pos, yaw, 0.75, 0.0, 0.13, 0.12, 0.0, 0.25, v3(0.92, 0.76, 0.64));
        m.lbox(pos, yaw, 1.0, 0.2, 0.14, 0.14, 0.0, 0.18, look.hat);
        return;
    }
    let swing = if pose.moving { pose.phase.sin() * 0.22 } else { 0.0 };
    let aiming = pose.held != Held::Nothing;
    m.lbox(pos, yaw, swing, -0.12, 0.1, 0.09, 0.0, 0.82, pants);
    m.lbox(pos, yaw, -swing, 0.12, 0.1, 0.09, 0.0, 0.82, pants);
    m.obox(pos, yaw, 0.16, 0.26, 0.78, 1.45, look.coat);
    m.lbox(pos, yaw, -swing * 0.8, -0.33, 0.08, 0.07, 0.85, 1.42, look.coat * 0.85);
    if aiming {
        // Right arm stretched forward, holding the weapon.
        m.lbox(pos, yaw, 0.3, 0.3, 0.3, 0.07, 1.25, 1.38, look.coat * 0.85);
        let (col, hl) = match pose.held {
            Held::Snowball => (SNOW, 0.09),
            Held::Rocket => (v3(0.25, 0.32, 0.18), 0.55),
            _ => (v3(0.08, 0.08, 0.09), 0.14),
        };
        m.lbox(pos, yaw, 0.65, 0.3, hl, 0.06, 1.26, 1.42, col);
    } else {
        m.lbox(pos, yaw, swing * 0.8, 0.33, 0.08, 0.07, 0.85, 1.42, look.coat * 0.85);
    }
    m.obox(pos, yaw, 0.12, 0.12, 1.45, 1.7, v3(0.92, 0.76, 0.64));
    m.obox(pos, yaw, 0.14, 0.14, 1.68, 1.86, look.hat);
}

pub const COATS: [V3; 8] = [
    v3(0.70, 0.15, 0.15),
    v3(0.15, 0.30, 0.65),
    v3(0.20, 0.45, 0.25),
    v3(0.85, 0.60, 0.15),
    v3(0.35, 0.25, 0.20),
    v3(0.55, 0.20, 0.55),
    v3(0.15, 0.15, 0.18),
    v3(0.85, 0.85, 0.85),
];

pub const POLICE_WHITE: V3 = v3(0.92, 0.93, 0.95);

pub const CAR_COLORS: [V3; 9] = [
    v3(0.75, 0.10, 0.10),
    v3(0.12, 0.25, 0.65),
    v3(0.85, 0.85, 0.88),
    v3(0.10, 0.10, 0.12),
    v3(0.15, 0.45, 0.25),
    v3(0.90, 0.70, 0.10),
    v3(0.45, 0.47, 0.52),
    v3(0.55, 0.15, 0.45),
    v3(0.95, 0.45, 0.10),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_normals_point_outward() {
        let mut tris = Vec::new();
        let c = v2(3.0, -2.0);
        Mesh {
            out: &mut tris,
            mat: M_PLAIN,
            id: 0,
        }
        .obox(c, 0.7, 2.0, 1.0, 0.0, 1.0, SNOW);
        for t in &tris {
            let centroid = (t.v[0] + t.v[1] + t.v[2]) * (1.0 / 3.0);
            assert!(t.n.dot(centroid - c.at(0.5)) > 0.0);
        }
    }

    #[test]
    fn static_scene_builds() {
        let w = World::generate(11, 64);
        let (grid, chunks) = build_static(&w);
        assert_eq!(chunks.len(), grid.len());
        assert!(!static_lights(&w).is_empty());
        for c in &chunks {
            assert!(c.min.x <= c.max.x && c.min.y <= c.max.y);
        }
    }
}
