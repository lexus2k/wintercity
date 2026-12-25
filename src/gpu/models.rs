//! Detailed meshes for the 3D window. The layout of the city comes from
//! `World`; only the look of each thing is richer than in `scene.rs`: round
//! wheels and trunks, lofted car bodies, jointed people, rough tree crowns.

use crate::math::*;
use crate::scene::*;
use crate::terrain::Stand;
use crate::world::*;
use bytemuck::{Pod, Zeroable};
use std::f32::consts::{PI, TAU};

/// Materials that only this renderer has (see `fs_main` in shader.wgsl).
pub const M_GLASS: u8 = 20;
pub const M_PAINT: u8 = 21;

const SNOW: V3 = v3(0.92, 0.94, 0.98);
const SKIN: V3 = v3(0.92, 0.74, 0.62);

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub nrm: [i8; 4],
    pub col: [u8; 4],
    /// Material in the low byte, building index + 1 above it.
    pub info: u32,
    /// Walls: height of the ground floor. Decals: strength.
    pub aux: f32,
}

fn snorm(n: V3) -> [i8; 4] {
    [(n.x * 127.0) as i8, (n.y * 127.0) as i8, (n.z * 127.0) as i8, 0]
}

/// Stand-ins for the two colours an instance supplies: the car's paint or
/// the coat, and the hat. They survive being multiplied by a brightness.
const TINT_A: V3 = v3(-1.0, -1.0, -1.0);
const TINT_B: V3 = v3(-10.0, -10.0, -10.0);

/// Colour with its source in the last byte: 0 = as given, 1 and 2 =
/// brightness of the instance's first or second colour.
fn colour(c: V3) -> [u8; 4] {
    let (c, slot) = match c.x {
        x if x < -5.0 => (c * -0.1, 2),
        x if x < 0.0 => (-c, 1),
        _ => (c, 0),
    };
    let q = |v: f32| (clamp(v, 0.0, 1.0) * 255.0 + 0.5) as u8;
    [q(c.x), q(c.y), q(c.z), slot]
}

/// Placement of a model: origin and its forward, up and right directions.
#[derive(Clone, Copy)]
pub struct Place {
    o: V3,
    f: V3,
    u: V3,
    r: V3,
}

impl Place {
    pub fn new(pos: V2, yaw: f32) -> Place {
        let f = V2::from_yaw(yaw);
        Place {
            o: pos.at(0.0),
            f: f.at(0.0),
            u: V3::UP,
            r: f.right().at(0.0),
        }
    }
    fn stand(s: &Stand) -> Place {
        Place {
            o: s.pos,
            f: s.f,
            u: s.u,
            r: s.r,
        }
    }
    /// Lying on the back with the head towards `yaw`.
    fn lying(pos: V2, yaw: f32) -> Place {
        let f = V2::from_yaw(yaw);
        Place {
            o: (pos - f * 0.8).at(0.16),
            f: V3::UP,
            u: f.at(0.0),
            r: -f.right().at(0.0),
        }
    }
    fn at(&self, p: V3) -> V3 {
        self.o + self.dir(p)
    }
    fn dir(&self, d: V3) -> V3 {
        self.f * d.x + self.u * d.y + self.r * d.z
    }
}

pub struct Builder {
    pub v: Vec<Vertex>,
    pub mat: u8,
    pub id: u16,
    pub aux: f32,
    pub at: Place,
    /// Last byte of the colour, instead of the tint slot (walls: height).
    top: Option<u8>,
}

/// Two directions perpendicular to `d` and to each other.
fn basis(d: V3) -> (V3, V3) {
    let a = if d.y.abs() > 0.9 { v3(1.0, 0.0, 0.0) } else { V3::UP };
    let u = d.cross(a).norm();
    (u, d.cross(u).norm())
}

impl Builder {
    pub fn new() -> Builder {
        Builder {
            v: Vec::new(),
            mat: M_PLAIN,
            id: 0,
            aux: 0.0,
            at: Place::new(v2(0.0, 0.0), 0.0),
            top: None,
        }
    }

    /// A triangle in world space. The winding is corrected to match the
    /// normals, so back faces can be culled.
    fn world_tri(&mut self, p: [V3; 3], n: [V3; 3], c: V3) {
        let flip = (p[1] - p[0]).cross(p[2] - p[0]).dot(n[0] + n[1] + n[2]) < 0.0;
        let order = if flip { [0, 2, 1] } else { [0, 1, 2] };
        let mut col = colour(c);
        if let Some(top) = self.top {
            col[3] = top;
        }
        for k in order {
            self.v.push(Vertex {
                pos: [p[k].x, p[k].y, p[k].z],
                nrm: snorm(n[k]),
                col,
                info: self.mat as u32 | (self.id as u32) << 8,
                aux: self.aux,
            });
        }
    }

    pub fn add_tris(&mut self, tris: &[Tri]) {
        for t in tris {
            (self.mat, self.id) = (t.mat, t.id);
            self.world_tri(t.v, [t.n; 3], t.c);
        }
    }

    fn tri(&mut self, p: [V3; 3], n: [V3; 3], c: V3) {
        let a = self.at;
        self.world_tri(p.map(|q| a.at(q)), n.map(|m| a.dir(m)), c);
    }

    /// Flat-shaded triangle facing away from `inside`.
    fn flat(&mut self, p: [V3; 3], inside: V3, c: V3) {
        let mut n = (p[1] - p[0]).cross(p[2] - p[0]).norm();
        if n.dot(p[0] - inside) < 0.0 {
            n = -n;
        }
        self.tri(p, [n; 3], c);
    }

    /// Axis-aligned box in the model's frame, with all six faces.
    fn boxy(&mut self, lo: V3, hi: V3, c: V3) {
        let mid = (lo + hi) * 0.5;
        let p = |k: usize| {
            v3(
                if k & 1 == 0 { lo.x } else { hi.x },
                if k & 2 == 0 { lo.y } else { hi.y },
                if k & 4 == 0 { lo.z } else { hi.z },
            )
        };
        for f in [
            [0, 1, 3, 2],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 3, 7, 6],
            [0, 2, 6, 4],
            [1, 3, 7, 5],
        ] {
            self.flat([p(f[0]), p(f[1]), p(f[2])], mid, c);
            self.flat([p(f[0]), p(f[2]), p(f[3])], mid, c);
        }
    }

    /// Cylinder or cone from `a` to `b` with round shading; both ends closed.
    fn tube(&mut self, a: V3, b: V3, ra: f32, rb: f32, sides: usize, c: V3) {
        let d = (b - a).norm();
        let (u, w) = basis(d);
        let slope = (ra - rb) / (b - a).len().max(1e-4);
        let ring = |k: usize| {
            let t = k as f32 / sides as f32 * TAU;
            u * t.cos() + w * t.sin()
        };
        for k in 0..sides {
            let (e0, e1) = (ring(k), ring(k + 1));
            let (n0, n1) = ((e0 + d * slope).norm(), (e1 + d * slope).norm());
            let (a0, a1, b0, b1) = (a + e0 * ra, a + e1 * ra, b + e0 * rb, b + e1 * rb);
            self.tri([a0, a1, b1], [n0, n1, n1], c);
            if rb > 1e-3 {
                self.tri([a0, b1, b0], [n0, n1, n0], c);
                self.tri([b, b0, b1], [d; 3], c);
            }
            if ra > 1e-3 {
                self.tri([a, a0, a1], [-d; 3], c);
            }
        }
    }

    /// Ellipsoid. `rough` > 0 displaces the points and shades it flat, for
    /// leaves and lumps of snow.
    fn ball(&mut self, o: V3, r: V3, rings: usize, sides: usize, rough: f32, c: V3) {
        let seed = hash3(
            (self.at.o.x * 7.0) as i32,
            (self.at.o.z * 7.0) as i32,
            (o.y * 9.0) as i32,
        );
        let dir = |i: usize, k: usize| {
            let (a, b) = (i as f32 / rings as f32 * PI, k as f32 / sides as f32 * TAU);
            v3(a.sin() * b.cos(), a.cos(), a.sin() * b.sin())
        };
        let point = |i: usize, k: usize| {
            let kk = if i == 0 || i == rings { 0 } else { k % sides };
            let j = 1.0 + rough * (hashf(hash_u32(seed ^ (i * 64 + kk) as u32)) - 0.5);
            o + dir(i, k).mulv(r) * j
        };
        let normal = |i: usize, k: usize| {
            let d = dir(i, k);
            v3(d.x / r.x, d.y / r.y, d.z / r.z).norm()
        };
        for i in 0..rings {
            for k in 0..sides {
                let q = [(i, k), (i, k + 1), (i + 1, k + 1), (i + 1, k)];
                for t in [[0, 1, 2], [0, 2, 3]] {
                    if (i == 0 && t[1] == 1) || (i + 1 == rings && t[1] == 2) {
                        continue; // degenerate at the poles
                    }
                    let p = t.map(|m: usize| point(q[m].0, q[m].1));
                    if rough > 0.0 {
                        let tint = 0.88 + 0.24 * hashf(hash_u32(seed ^ (i * 977 + k * 31 + t[1]) as u32));
                        self.flat(p, o, c * tint);
                    } else {
                        self.tri(p, t.map(|m: usize| normal(q[m].0, q[m].1)), c);
                    }
                }
            }
        }
    }

    /// Smooth skin over a row of closed rings with equal point counts,
    /// closed at both ends.
    fn loft(&mut self, rings: &[Vec<V3>], c: V3) {
        let m = rings[0].len();
        let centre: Vec<V3> = rings
            .iter()
            .map(|r| r.iter().fold(V3::ZERO, |a, &b| a + b) * (1.0 / m as f32))
            .collect();
        let normal = |i: usize, k: usize| {
            let (a, b) = (rings[i][(k + m - 1) % m], rings[i][(k + 1) % m]);
            let along = rings[(i + 1).min(rings.len() - 1)][k] - rings[i.saturating_sub(1)][k];
            let n = (b - a).cross(along).norm();
            if n.dot(rings[i][k] - centre[i]) < 0.0 {
                -n
            } else {
                n
            }
        };
        for i in 0..rings.len() - 1 {
            for k in 0..m {
                let q = [(i, k), (i, (k + 1) % m), (i + 1, (k + 1) % m), (i + 1, k)];
                for t in [[0, 1, 2], [0, 2, 3]] {
                    self.tri(
                        t.map(|x: usize| rings[q[x].0][q[x].1]),
                        t.map(|x: usize| normal(q[x].0, q[x].1)),
                        c,
                    );
                }
            }
        }
        for (i, inner) in [(0, 1), (rings.len() - 1, rings.len() - 2)] {
            for k in 0..m {
                self.flat([centre[i], rings[i][k], rings[i][(k + 1) % m]], centre[inner], c);
            }
        }
    }
}

// ----------------------------------------------------------------------
// Cars and people
// ----------------------------------------------------------------------

/// Cross-section of a car at `x`: a box with rounded corners.
fn section(x: f32, y0: f32, y1: f32, w: f32) -> Vec<V3> {
    (0..16)
        .map(|k| {
            let t = (k as f32 + 0.5) / 16.0 * TAU;
            let soft = |v: f32| v.signum() * v.abs().powf(0.45);
            v3(
                x,
                lerp(y0, y1, 0.5 + 0.5 * soft(t.sin())),
                // Sides lean in a little towards the top.
                w * soft(t.cos()) * (1.0 - 0.06 * soft(t.sin()).max(0.0)),
            )
        })
        .collect()
}

fn sections(s: &[(f32, f32, f32, f32)]) -> Vec<Vec<V3>> {
    s.iter().map(|&(x, a, b, w)| section(x, a, b, w)).collect()
}

const BODY: [(f32, f32, f32, f32); 9] = [
    (-2.20, 0.42, 0.78, 0.74),
    (-2.10, 0.30, 0.92, 0.86),
    (-1.60, 0.24, 0.97, 0.90),
    (-0.50, 0.22, 0.95, 0.91),
    (0.70, 0.22, 0.94, 0.91),
    (1.20, 0.23, 0.90, 0.90),
    (1.80, 0.25, 0.82, 0.87),
    (2.10, 0.30, 0.74, 0.80),
    (2.21, 0.38, 0.64, 0.68),
];

fn wheels(b: &mut Builder, rim: V3) {
    for x in [-1.38, 1.38] {
        for side in [-1.0, 1.0] {
            let z = 0.80 * side;
            b.mat = M_PLAIN;
            let tyre = v3(0.05, 0.05, 0.06);
            b.tube(v3(x, 0.34, z - 0.11), v3(x, 0.34, z + 0.11), 0.34, 0.34, 14, tyre);
            b.mat = M_PAINT;
            let out = z + 0.115 * side;
            b.tube(v3(x, 0.34, z), v3(x, 0.34, out), 0.2, 0.17, 8, rim);
        }
    }
}

fn car(b: &mut Builder, look: &CarLook) {
    if look.wrecked {
        b.mat = M_PLAIN;
        let burnt = v3(0.11, 0.10, 0.10);
        let body: Vec<_> = BODY.iter().map(|&(x, a, t, w)| (x, a - 0.12, t - 0.14, w)).collect();
        b.loft(&sections(&body), burnt);
        for (x, top) in [(0.85, 0.35), (-0.35, -0.3), (-1.55, -1.05)] {
            for z in [-0.68, 0.68] {
                b.tube(v3(x, 0.75, z), v3(top, 1.22, z * 0.85), 0.04, 0.035, 5, burnt * 0.8);
            }
        }
        b.boxy(v3(-1.1, 1.2, -0.6), v3(0.35, 1.26, 0.6), burnt * 0.9);
        b.mat = M_SNOW;
        b.ball(v3(-0.4, 1.25, 0.05), v3(0.65, 0.07, 0.5), 5, 9, 0.25, SNOW * 0.85);
        return;
    }
    wheels(b, v3(0.38, 0.39, 0.42));
    let paint = look.color;
    b.mat = M_PAINT;
    b.loft(&sections(&BODY), paint);
    if look.police {
        // Blue band along the sides.
        let band = v3(0.08, 0.18, 0.55);
        for side in [-1.0, 1.0] {
            b.boxy(
                v3(-1.7, 0.55, 0.88 * side - 0.035),
                v3(1.3, 0.72, 0.88 * side + 0.035),
                band,
            );
        }
    }
    // Cabin: a glass bubble, body-coloured pillars and roof.
    b.mat = M_GLASS;
    b.loft(
        &sections(&[
            (-1.80, 0.80, 0.93, 0.70),
            (-1.20, 0.80, 1.38, 0.70),
            (-0.40, 0.80, 1.45, 0.71),
            (0.25, 0.80, 1.42, 0.70),
            (1.05, 0.80, 0.94, 0.74),
        ]),
        v3(0.05, 0.07, 0.09),
    );
    b.mat = M_PAINT;
    b.loft(
        &sections(&[
            (-1.25, 1.33, 1.42, 0.62),
            (-0.9, 1.38, 1.49, 0.66),
            (0.0, 1.38, 1.49, 0.66),
            (0.32, 1.33, 1.43, 0.62),
        ]),
        paint,
    );
    for side in [-1.0, 1.0] {
        for (x0, x1, r) in [(1.02, 0.28, 0.035), (-0.35, -0.38, 0.05), (-1.74, -1.18, 0.05)] {
            b.tube(
                v3(x0, 0.9, 0.72 * side),
                v3(x1, 1.4, 0.63 * side),
                r,
                r * 0.8,
                6,
                paint * 0.95,
            );
        }
        // Mirrors.
        b.ball(v3(0.82, 1.0, 0.98 * side), v3(0.07, 0.08, 0.12), 5, 7, 0.0, paint);
    }
    b.mat = M_PLAIN;
    let dark = v3(0.06, 0.06, 0.07);
    b.boxy(v3(2.10, 0.34, -0.5), v3(2.225, 0.48, 0.5), dark);
    b.boxy(v3(-2.215, 0.34, -0.6), v3(-2.1, 0.46, 0.6), dark);
    for x in [2.235, -2.22] {
        b.boxy(
            v3(x - 0.01, 0.44, -0.26),
            v3(x + 0.01, 0.56, 0.26),
            v3(0.92, 0.92, 0.88),
        );
    }
    let on = look.lights_on;
    let tail = if look.braking {
        v3(1.0, 0.10, 0.06)
    } else if on {
        v3(0.55, 0.04, 0.03)
    } else {
        v3(0.40, 0.04, 0.04)
    };
    for side in [-1.0, 1.0] {
        b.mat = if on { M_EMIT } else { M_PAINT };
        b.ball(
            v3(2.07, 0.62, 0.57 * side),
            v3(0.13, 0.075, 0.17),
            6,
            9,
            0.0,
            if on { v3(1.0, 0.97, 0.88) } else { v3(0.85, 0.87, 0.9) },
        );
        b.mat = if look.braking || on { M_EMIT } else { M_PAINT };
        b.ball(v3(-2.12, 0.74, 0.60 * side), v3(0.08, 0.08, 0.2), 6, 9, 0.0, tail);
    }
    if look.roof_snow {
        b.mat = M_SNOW;
        b.ball(v3(-0.45, 1.47, 0.0), v3(0.75, 0.1, 0.6), 6, 12, 0.12, SNOW);
    }
    if look.police {
        for (side, lit, col) in [
            (-1.0, look.flash == 1, v3(1.0, 0.08, 0.06)),
            (1.0, look.flash == 2, v3(0.12, 0.25, 1.0)),
        ] {
            b.mat = if lit { M_EMIT } else { M_PAINT };
            let z = 0.27 * side;
            b.boxy(
                v3(-0.55, 1.49, z - 0.25),
                v3(-0.33, 1.61, z + 0.25),
                if lit { col } else { col * 0.5 },
            );
        }
    }
}

/// The driver's own car from inside: bonnet, dashboard, steering wheel and
/// windscreen pillars. `steer` is -1..1.
pub fn cockpit(b: &mut Builder, stand: &Stand, look: &CarLook, steer: f32) {
    b.at = Place::stand(stand);
    b.id = 0;
    b.mat = M_PAINT;
    b.loft(
        &sections(&[
            (0.90, 0.40, 0.86, 0.86),
            (1.40, 0.40, 0.83, 0.86),
            (1.90, 0.40, 0.76, 0.82),
            (2.16, 0.40, 0.66, 0.70),
        ]),
        look.color,
    );
    b.mat = M_PLAIN;
    let dash = v3(0.10, 0.10, 0.115);
    b.loft(
        &sections(&[
            (0.50, 0.55, 0.88, 0.84),
            (0.72, 0.55, 0.91, 0.85),
            (1.0, 0.55, 0.85, 0.85),
        ]),
        dash,
    );
    for side in [-1.0, 1.0] {
        b.tube(
            v3(0.95, 0.88, 0.80 * side),
            v3(0.18, 1.62, 0.66 * side),
            0.022,
            0.028,
            6,
            dash * 1.4,
        );
    }
    // Steering wheel in front of the driver (who sits on the left).
    let c = v3(0.32, 0.92, -0.35);
    let axis = v3(-0.88, 0.47, 0.0);
    let (across, up) = (v3(0.0, 0.0, 1.0), v3(0.47, 0.88, 0.0));
    let rim = |a: f32| c + across * (a.sin() * 0.18) + up * (a.cos() * 0.18);
    let turn = steer * 1.6;
    let n = 18;
    for k in 0..n {
        let (a0, a1) = (k as f32 / n as f32 * TAU, (k + 1) as f32 / n as f32 * TAU);
        b.tube(rim(a0), rim(a1), 0.014, 0.014, 6, v3(0.05, 0.05, 0.055));
    }
    for a in [PI * 0.5, PI * 1.5, PI] {
        b.tube(c, rim(a + turn), 0.018, 0.012, 5, v3(0.09, 0.09, 0.10));
    }
    b.tube(c, c + axis * 0.02, 0.05, 0.045, 10, v3(0.12, 0.12, 0.13));
}

fn person(b: &mut Builder, look: &PersonLook, pose: &Pose) {
    let pants = v3(0.13, 0.14, 0.20);
    let boots = v3(0.14, 0.09, 0.06);
    let swing = if pose.moving && !pose.down {
        pose.phase.sin()
    } else {
        0.0
    };
    b.mat = M_PLAIN;
    for side in [-1.0, 1.0] {
        let s = swing * side;
        // Thigh and shin; the knee bends on the leg that swings forward.
        let hip = v3(0.0, 0.88, 0.10 * side);
        let a = s * 0.5;
        let knee = hip + v3(a.sin(), -a.cos(), 0.0) * 0.42;
        let bend = a - 0.15 - 0.55 * (-(pose.phase.cos() * side)).max(0.0) * swing.abs().clamp(0.3, 1.0);
        let bend = if pose.moving && !pose.down { bend } else { a };
        let ankle = knee + v3(bend.sin(), -bend.cos(), 0.0) * 0.38;
        b.tube(hip, knee, 0.095, 0.075, 8, pants);
        b.tube(knee, ankle, 0.075, 0.06, 8, pants);
        b.ball(ankle + v3(0.05, -0.02, 0.0), v3(0.15, 0.075, 0.075), 6, 8, 0.0, boots);
        // Arms swing against the legs; the right one is raised to aim.
        let shoulder = v3(0.0, 1.38, 0.235 * side);
        let aiming = side > 0.0 && pose.held != Held::Nothing;
        let (elbow, hand) = if aiming {
            (shoulder + v3(0.24, -0.06, 0.02), shoulder + v3(0.52, -0.02, -0.02))
        } else {
            let a = -s * 0.55;
            let e = shoulder + v3(a.sin() * 0.28, -a.cos() * 0.28, 0.05 * side);
            let f = a + 0.35;
            (e, e + v3(f.sin() * 0.26, -f.cos() * 0.26, 0.0))
        };
        b.ball(shoulder, v3(0.085, 0.085, 0.085), 5, 8, 0.0, look.coat);
        b.tube(shoulder, elbow, 0.075, 0.065, 7, look.coat);
        b.tube(elbow, hand, 0.065, 0.055, 7, look.coat * 0.95);
        b.ball(hand, v3(0.055, 0.055, 0.055), 5, 7, 0.0, look.hat * 0.8);
        if aiming {
            match pose.held {
                Held::Rocket => {
                    // A tube on the shoulder with a red warhead in front.
                    let (back, front) = (shoulder + v3(-0.45, 0.14, 0.04), shoulder + v3(0.75, 0.14, 0.04));
                    let green = v3(0.22, 0.30, 0.16);
                    b.tube(back, front, 0.075, 0.075, 10, green);
                    b.tube(back, back + v3(-0.12, 0.0, 0.0), 0.075, 0.11, 10, green * 0.7);
                    b.tube(front, front + v3(0.2, 0.0, 0.0), 0.085, 0.01, 10, v3(0.7, 0.12, 0.08));
                }
                Held::Snowball => {
                    b.mat = M_SNOW;
                    b.ball(hand + v3(0.07, 0.04, 0.0), v3(0.06, 0.06, 0.06), 5, 7, 0.0, SNOW);
                }
                _ => {
                    b.mat = M_PAINT;
                    let g = hand + v3(0.0, 0.05, 0.0);
                    b.boxy(
                        g + v3(0.0, 0.0, -0.018),
                        g + v3(0.24, 0.05, 0.018),
                        v3(0.08, 0.08, 0.09),
                    );
                }
            }
            b.mat = M_PLAIN;
        }
    }
    // Coat, scarf, head and a woolly hat with a pompom.
    let ring = |y: f32, rx: f32, rz: f32| -> Vec<V3> {
        (0..12)
            .map(|k| {
                let t = k as f32 / 12.0 * TAU;
                v3(rx * t.cos(), y, rz * t.sin())
            })
            .collect()
    };
    b.loft(
        &[
            ring(0.70, 0.18, 0.235),
            ring(0.92, 0.155, 0.205),
            ring(1.20, 0.165, 0.235),
            ring(1.38, 0.135, 0.235),
            ring(1.47, 0.08, 0.12),
        ],
        look.coat,
    );
    b.tube(v3(0.0, 1.43, 0.0), v3(0.0, 1.52, 0.0), 0.105, 0.09, 10, look.hat);
    let head = v3(0.015, 1.63, 0.0);
    b.ball(head, v3(0.115, 0.135, 0.105), 8, 10, 0.0, SKIN);
    b.ball(
        head + v3(0.115, -0.005, 0.0),
        v3(0.02, 0.022, 0.016),
        4,
        6,
        0.0,
        SKIN * 0.92,
    );
    for side in [-1.0, 1.0] {
        let eye = head + v3(0.103, 0.028, 0.042 * side);
        b.ball(eye, v3(0.013, 0.016, 0.013), 4, 6, 0.0, v3(0.05, 0.05, 0.07));
    }
    b.ball(
        head + v3(-0.012, 0.075, 0.0),
        v3(0.128, 0.095, 0.122),
        7,
        10,
        0.0,
        look.hat,
    );
    b.ball(head + v3(-0.012, 0.185, 0.0), v3(0.04, 0.04, 0.04), 5, 7, 0.0, SNOW);
}

/// Everything that makes two moving things need different meshes. Position,
/// heading and colours are given per instance.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum Mesh {
    Car {
        snow: bool,
        lights: bool,
        braking: bool,
        wrecked: bool,
        police: bool,
        flash: u8,
    },
    Person {
        /// Frame of the walking cycle, or `None` when standing.
        step: Option<u8>,
        down: bool,
        held: u8,
    },
    Lamp(u8),
}

/// Pictures per walking cycle.
const STEPS: f32 = 24.0;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct Instance {
    pos: [f32; 3],
    /// Forward and up directions.
    f: [f32; 3],
    u: [f32; 3],
    a: [u8; 4],
    b: [u8; 4],
}

/// Which mesh shows an entity, and how that instance is placed and coloured.
pub fn instance(world: &World, e: &Entity, player: bool) -> (Mesh, Instance) {
    let (mesh, a, b) = match e {
        Entity::Car { look, .. } => (
            Mesh::Car {
                snow: look.roof_snow,
                lights: look.lights_on,
                braking: look.braking,
                wrecked: look.wrecked,
                police: look.police,
                flash: look.flash,
            },
            look.color,
            V3::ZERO,
        ),
        Entity::Person { look, pose, .. } => (
            Mesh::Person {
                step: (pose.moving && !pose.down)
                    .then(|| ((pose.phase / TAU).rem_euclid(1.0) * STEPS) as u8 % STEPS as u8),
                down: pose.down,
                held: pose.held as u8,
            },
            look.coat,
            look.hat,
        ),
        Entity::Signal { phase, .. } => (Mesh::Lamp(*phase as u8), V3::ZERO, V3::ZERO),
    };
    let s = entity_stand(world, e);
    let mut i = Instance {
        pos: [s.pos.x, s.pos.y, s.pos.z],
        f: [s.f.x, s.f.y, s.f.z],
        u: [s.u.x, s.u.y, s.u.z],
        a: colour(a),
        b: colour(b),
    };
    i.a[3] = if player { 255 } else { 0 };
    (mesh, i)
}

/// Build a mesh at the origin, heading east.
pub fn mesh(m: Mesh) -> Vec<Vertex> {
    let mut b = Builder::new();
    match m {
        Mesh::Car {
            snow,
            lights,
            braking,
            wrecked,
            police,
            flash,
        } => car(
            &mut b,
            &CarLook {
                color: TINT_A,
                roof_snow: snow,
                lights_on: lights,
                braking,
                wrecked,
                police,
                flash,
            },
        ),
        Mesh::Person { step, down, held } => {
            if down {
                b.at = Place::lying(v2(0.0, 0.0), 0.0);
            }
            let look = PersonLook {
                coat: TINT_A,
                hat: TINT_B,
            };
            let pose = Pose {
                phase: step.map_or(0.0, |k| k as f32 / STEPS * TAU),
                moving: step.is_some(),
                down,
                held: [Held::Nothing, Held::Snowball, Held::Pistol, Held::Rocket][held as usize],
            };
            person(&mut b, &look, &pose);
        }
        Mesh::Lamp(phase) => {
            b.mat = M_EMIT;
            let phase = [Phase::Green, Phase::Yellow, Phase::Red][phase as usize];
            let (y, col) = signal_lamp(phase);
            b.ball(v3(0.13, y, 0.0), v3(0.05, 0.105, 0.105), 6, 10, 0.0, col);
        }
    }
    b.v
}

/// Soft dark patch under an entity: ambient occlusion where it touches the
/// ground. The normal carries the position inside the patch.
pub fn contact(b: &mut Builder, world: &World, e: &Entity) {
    let (pos, yaw, hl, hw, strength) = match e {
        Entity::Car { pos, yaw, .. } => (*pos, *yaw, CAR_HALF_LEN + 0.55, CAR_HALF_WID + 0.55, 0.75),
        Entity::Person { pos, yaw, pose, .. } if pose.down => (*pos, *yaw, 1.1, 0.5, 0.5),
        Entity::Person { pos, yaw, .. } => (*pos, *yaw, 0.42, 0.42, 0.55),
        Entity::Signal { .. } => return,
    };
    let place = Place::stand(&world.stand(pos, yaw, hl, hw));
    let corners = [(1.0, 1.0), (1.0, -1.0), (-1.0, -1.0), (-1.0, 1.0)];
    // Counter-clockwise seen from above.
    for k in [0, 1, 2, 0, 2, 3] {
        let (x, z) = corners[k];
        let p = place.at(v3(x * hl, 0.05, z * hw));
        b.v.push(Vertex {
            pos: [p.x, p.y, p.z],
            nrm: [(x * 127.0) as i8, (z * 127.0) as i8, 0, 0],
            col: [0, 0, 0, 255],
            info: 0,
            aux: strength,
        });
    }
}

// ----------------------------------------------------------------------
// The static city
// ----------------------------------------------------------------------

fn pine(b: &mut Builder, h: u32, season: Season) {
    let s = 0.8 + 0.5 * hashf(h);
    b.mat = M_PLAIN;
    b.tube(V3::ZERO, v3(0.0, 1.4 * s, 0.0), 0.17, 0.13, 7, v3(0.30, 0.21, 0.14));
    let green = v3(0.10, 0.27, 0.17) * (0.9 + 0.3 * hashf(hash_u32(h)));
    let layers = 5;
    for l in 0..layers {
        let t = l as f32 / layers as f32;
        let (y0, y1) = ((0.8 + t * 4.3) * s, (2.5 + t * 4.0) * s);
        cone(b, y0, y1, lerp(1.75, 0.62, t) * s, 11, h ^ l, green * (0.85 + 0.35 * t));
        if season == Season::Winter {
            // Snow lies on the outer ends of the branches.
            b.mat = M_SNOW;
            cone(
                b,
                lerp(y0, y1, 0.32),
                y1 + 0.03 * s,
                lerp(1.22, 0.45, t) * s,
                9,
                h ^ (l + 50),
                SNOW,
            );
        }
    }
}

/// A cone with a ragged lower edge (a layer of branches).
fn cone(b: &mut Builder, y0: f32, y1: f32, r: f32, sides: usize, h: u32, c: V3) {
    if b.mat != M_SNOW {
        b.mat = M_FOLIAGE;
    }
    let rim = |k: usize| {
        let j = hashf(hash_u32(h ^ ((k % sides) as u32 * 7919 + 13)));
        let a = (k as f32 + 0.35 * j) / sides as f32 * TAU;
        v3(
            a.cos() * r * (0.82 + 0.3 * j),
            y0 + (j - 0.5) * 0.3 * r,
            a.sin() * r * (0.82 + 0.3 * j),
        )
    };
    let inside = v3(0.0, y0, 0.0);
    for k in 0..sides {
        let tint = 0.88 + 0.24 * hashf(hash_u32(h ^ (k as u32 * 131)));
        let (p0, p1) = (rim(k), rim(k + 1));
        b.flat([p0, p1, v3(0.0, y1, 0.0)], inside, c * tint);
        // The underside, seen from the street.
        b.flat(
            [p0, p1, v3(0.0, lerp(y0, y1, 0.25), 0.0)],
            v3(0.0, y1 + 9.0, 0.0),
            c * 0.55,
        );
    }
}

fn oak(b: &mut Builder, h: u32, season: Season) {
    let s = 0.85 + 0.4 * hashf(h);
    let bark = v3(0.28, 0.21, 0.16);
    let rnd = |k: u32| hashf(hash_u32(h ^ k.wrapping_mul(0x9E37_79B9)));
    b.mat = M_PLAIN;
    let top = v3(0.0, 2.5 * s, 0.0);
    b.tube(V3::ZERO, top, 0.24, 0.16, 8, bark);
    let bare = season == Season::Winter;
    for k in 0..6u32 {
        let a = k as f32 * TAU / 6.0 + rnd(k) * 0.8;
        let out = v3(a.cos(), 0.0, a.sin());
        let from = v3(0.0, (1.7 + 0.15 * k as f32) * s, 0.0);
        let mid = from + out * (0.9 * s) + v3(0.0, 1.0 * s, 0.0);
        let end = mid + out * (0.45 * s) + v3(0.0, (0.8 + rnd(k + 9) * 0.6) * s, 0.0);
        b.tube(from, mid, 0.09, 0.055, 5, bark);
        b.tube(mid, end, 0.055, 0.015, 4, bark);
        if bare {
            for j in 0..3u32 {
                let q = a + (j as f32 - 1.0) * 0.9;
                let p = mid.lerp(end, 0.2 + 0.25 * j as f32);
                let tip = p + v3(q.cos() * 0.6, 0.5 + 0.3 * rnd(k * 7 + j), q.sin() * 0.6) * s;
                b.tube(p, tip, 0.03, 0.008, 3, bark * 1.1);
            }
            b.mat = M_SNOW;
            let up = v3(0.0, 0.05, 0.0);
            b.tube(from.lerp(mid, 0.45) + up, mid + up, 0.05, 0.045, 5, SNOW);
            b.mat = M_PLAIN;
        }
    }
    if bare {
        return;
    }
    let leaf = match season {
        Season::Spring => v3(0.42, 0.66, 0.28),
        Season::Summer => v3(0.17, 0.40, 0.13),
        _ => [v3(0.86, 0.44, 0.10), v3(0.74, 0.21, 0.09), v3(0.90, 0.70, 0.17)][h as usize % 3],
    };
    b.mat = M_FOLIAGE;
    b.ball(v3(0.0, 4.2 * s, 0.0), v3(1.6, 1.5, 1.6) * s, 7, 11, 0.35, leaf);
    for k in 0..5u32 {
        let a = k as f32 * TAU / 5.0 + rnd(k + 20);
        let r = (0.75 + 0.35 * rnd(k + 30)) * s;
        let p = v3(a.cos() * 1.25 * s, (3.2 + 1.1 * rnd(k + 40)) * s, a.sin() * 1.25 * s);
        b.ball(p, v3(r, r * 0.85, r), 6, 9, 0.35, leaf * (0.88 + 0.25 * rnd(k + 50)));
    }
    if season == Season::Spring {
        b.mat = M_PLAIN;
        for k in 0..26u32 {
            let a = rnd(k + 60) * TAU;
            let e = rnd(k + 90) * 1.5 - 0.3;
            let p = v3(
                a.cos() * e.cos() * 1.95 * s,
                (4.0 + e.sin() * 1.5) * s,
                a.sin() * e.cos() * 1.95 * s,
            );
            b.ball(p, v3(0.16, 0.13, 0.16), 4, 5, 0.3, v3(0.98, 0.76, 0.86));
        }
    }
}

fn prop(b: &mut Builder, world: &World, pi: usize) {
    let p = &world.props[pi];
    b.at = Place::new(v2(p.x, p.z), p.rot);
    b.at.o.y = world.height(p.x, p.z) - 0.05;
    b.id = 0;
    b.mat = M_PLAIN;
    let h = hash_u32(p.rot.to_bits() ^ p.x.to_bits());
    let season = world.season_at(p.x, p.z);
    let winter = season == Season::Winter;
    let broken = world.prop_broken[pi];
    let wood = v3(0.42, 0.27, 0.16);
    let iron = v3(0.13, 0.14, 0.16);
    let coal = v3(0.06, 0.06, 0.07);
    match p.kind {
        PropKind::Tree => pine(b, h, season),
        PropKind::Oak => oak(b, h, season),
        PropKind::Bush => {
            if broken || winter {
                for k in 0..7 {
                    let a = k as f32 * 0.9;
                    let len = if broken { 0.3 } else { 0.95 };
                    b.tube(
                        V3::ZERO,
                        v3(a.cos() * 0.4, len, a.sin() * 0.4),
                        0.03,
                        0.012,
                        4,
                        v3(0.32, 0.22, 0.14),
                    );
                }
                if !broken {
                    b.mat = M_SNOW;
                    b.ball(v3(0.0, 0.28, 0.0), v3(0.62, 0.42, 0.58), 6, 10, 0.25, SNOW);
                }
                return;
            }
            let (green, flower) = match season {
                Season::Spring => (v3(0.33, 0.58, 0.23), Some(v3(0.98, 0.65, 0.80))),
                Season::Summer => (v3(0.18, 0.42, 0.14), Some(v3(0.98, 0.95, 0.85))),
                _ => (v3(0.60, 0.24, 0.11), None),
            };
            b.mat = M_FOLIAGE;
            b.ball(v3(0.0, 0.5, 0.0), v3(0.68, 0.62, 0.64), 7, 11, 0.35, green);
            b.ball(v3(0.25, 0.8, 0.2), v3(0.4, 0.36, 0.4), 5, 8, 0.35, green * 1.12);
            if let Some(f) = flower {
                b.mat = M_PLAIN;
                for k in 0..12u32 {
                    let (a, e) = (k as f32 * 2.4, 0.25 + 0.95 * hashf(hash_u32(h ^ k)));
                    let q = v3(a.cos() * e.cos() * 0.68, 0.5 + e.sin() * 0.62, a.sin() * e.cos() * 0.64);
                    b.ball(q, v3(0.07, 0.06, 0.07), 4, 5, 0.0, f);
                }
            }
        }
        PropKind::Lamp => {
            if broken {
                b.tube(V3::ZERO, v3(0.0, 0.4, 0.0), 0.1, 0.09, 8, iron);
                let (a, c) = (v3(-0.2, 0.1, 0.1), v3(-4.6, 0.09, 2.6));
                b.tube(a, c, 0.08, 0.06, 8, iron);
                b.ball(
                    c + v3(-0.3, 0.05, 0.2),
                    v3(0.28, 0.1, 0.16),
                    5,
                    8,
                    0.2,
                    v3(0.4, 0.38, 0.35),
                );
                return;
            }
            b.tube(V3::ZERO, v3(0.0, 0.7, 0.0), 0.13, 0.10, 8, iron);
            b.tube(v3(0.0, 0.7, 0.0), v3(0.0, 5.0, 0.0), 0.07, 0.055, 8, iron);
            let arc = |t: f32| v3(1.1 * (t * PI * 0.5).sin(), 5.0 + 0.5 * (1.0 - (1.0 - t).powi(2)), 0.0);
            for k in 0..5 {
                b.tube(arc(k as f32 / 5.0), arc((k + 1) as f32 / 5.0), 0.05, 0.05, 7, iron);
            }
            b.ball(v3(1.15, 5.45, 0.0), v3(0.34, 0.13, 0.19), 6, 10, 0.0, iron);
            b.mat = M_LAMP;
            b.ball(
                v3(1.15, 5.37, 0.0),
                v3(0.26, 0.12, 0.14),
                6,
                10,
                0.0,
                v3(1.0, 0.85, 0.6),
            );
            if winter {
                b.mat = M_SNOW;
                b.ball(v3(1.12, 5.56, 0.0), v3(0.27, 0.06, 0.15), 5, 9, 0.0, SNOW);
            }
        }
        PropKind::Snowman => {
            b.mat = M_SNOW;
            if broken {
                b.ball(v3(0.0, 0.1, 0.0), v3(0.8, 0.28, 0.7), 6, 11, 0.3, SNOW);
                b.ball(v3(0.55, 0.15, 0.35), v3(0.26, 0.22, 0.26), 6, 9, 0.2, SNOW);
                b.mat = M_PLAIN;
                b.tube(v3(-0.8, 0.0, -0.2), v3(-0.75, 0.2, -0.2), 0.17, 0.17, 9, coal);
                b.tube(
                    v3(0.3, 0.03, -0.6),
                    v3(0.55, 0.03, -0.7),
                    0.04,
                    0.005,
                    6,
                    v3(0.95, 0.45, 0.1),
                );
                return;
            }
            b.ball(v3(0.0, 0.42, 0.0), v3(0.52, 0.48, 0.52), 9, 14, 0.0, SNOW);
            b.ball(v3(0.0, 1.08, 0.0), v3(0.37, 0.35, 0.37), 8, 13, 0.0, SNOW);
            b.ball(v3(0.0, 1.56, 0.0), v3(0.25, 0.24, 0.25), 8, 12, 0.0, SNOW);
            b.mat = M_PLAIN;
            b.tube(
                v3(0.0, 1.30, 0.0),
                v3(0.0, 1.41, 0.0),
                0.27,
                0.24,
                12,
                v3(0.75, 0.12, 0.12),
            );
            b.tube(
                v3(0.22, 1.55, 0.0),
                v3(0.52, 1.52, 0.0),
                0.045,
                0.005,
                7,
                v3(0.95, 0.45, 0.1),
            );
            for side in [-1.0, 1.0] {
                b.ball(v3(0.22, 1.64, 0.09 * side), v3(0.03, 0.03, 0.03), 4, 6, 0.0, coal);
                b.tube(
                    v3(0.0, 1.15, 0.33 * side),
                    v3(0.15, 1.5, 0.85 * side),
                    0.025,
                    0.012,
                    4,
                    v3(0.3, 0.2, 0.13),
                );
            }
            for y in [0.95, 1.12, 1.26] {
                b.ball(
                    v3(0.355 - (y - 1.08f32).powi(2), y, 0.0),
                    v3(0.03, 0.03, 0.03),
                    4,
                    6,
                    0.0,
                    coal,
                );
            }
            b.tube(v3(0.0, 1.74, 0.0), v3(0.0, 1.77, 0.0), 0.28, 0.28, 12, coal);
            b.tube(v3(0.0, 1.77, 0.0), v3(0.0, 2.05, 0.0), 0.18, 0.17, 12, coal);
        }
        PropKind::Bench => {
            if broken {
                b.boxy(v3(-0.9, 0.0, -0.1), v3(0.4, 0.06, 0.08), wood);
                b.boxy(v3(-0.3, 0.0, 0.25), v3(0.8, 0.06, 0.42), wood);
                b.tube(v3(0.5, 0.0, -0.3), v3(0.75, 0.4, -0.2), 0.03, 0.03, 5, iron);
                return;
            }
            for x in [-0.75, 0.75] {
                b.tube(v3(x, 0.0, 0.22), v3(x, 0.44, 0.18), 0.03, 0.03, 6, iron);
                b.tube(v3(x, 0.0, -0.25), v3(x, 0.95, -0.3), 0.03, 0.03, 6, iron);
            }
            for k in 0..3 {
                let z = 0.17 - 0.18 * k as f32;
                b.boxy(v3(-0.95, 0.43, z - 0.075), v3(0.95, 0.48, z + 0.075), wood);
                if winter {
                    b.mat = M_SNOW;
                    b.boxy(v3(-0.93, 0.48, z - 0.07), v3(0.93, 0.53, z + 0.07), SNOW);
                    b.mat = M_PLAIN;
                }
            }
            for y in [0.62, 0.8] {
                b.boxy(v3(-0.95, y, -0.32), v3(0.95, y + 0.13, -0.27), wood);
            }
        }
        PropKind::XmasTree => xmas_tree(b, world.seed),
        PropKind::Signal => {
            if broken {
                b.tube(V3::ZERO, v3(0.0, 0.3, 0.0), 0.08, 0.07, 8, iron);
                b.tube(v3(0.1, 0.08, 0.1), v3(2.2, 0.08, 1.9), 0.06, 0.06, 8, iron);
                b.boxy(v3(2.1, 0.0, 1.75), v3(2.9, 0.28, 2.1), iron);
                return;
            }
            b.tube(V3::ZERO, v3(0.0, 0.5, 0.0), 0.11, 0.08, 8, iron);
            b.tube(v3(0.0, 0.5, 0.0), v3(0.0, 2.6, 0.0), 0.06, 0.055, 8, iron);
            b.boxy(v3(-0.1, 2.52, -0.17), v3(0.1, 3.58, 0.17), v3(0.09, 0.10, 0.10));
            for k in 0..3 {
                let y = SIGNAL_TOP - SIGNAL_STEP * k as f32;
                b.mat = M_GLASS;
                b.ball(v3(0.1, y, 0.0), v3(0.04, 0.1, 0.1), 5, 9, 0.0, v3(0.05, 0.05, 0.05));
                b.mat = M_PLAIN;
                // A small visor above each lamp.
                b.boxy(v3(0.1, y + 0.1, -0.11), v3(0.26, y + 0.12, 0.11), v3(0.07, 0.08, 0.08));
            }
            if winter {
                b.mat = M_SNOW;
                b.ball(v3(0.0, 3.58, 0.0), v3(0.12, 0.06, 0.18), 5, 8, 0.0, SNOW);
            }
        }
    }
}

fn xmas_tree(b: &mut Builder, seed: u64) {
    b.tube(V3::ZERO, v3(0.0, 2.0, 0.0), 0.45, 0.4, 10, v3(0.3, 0.2, 0.12));
    b.tube(V3::ZERO, v3(0.0, 0.55, 0.0), 1.7, 1.5, 16, v3(0.55, 0.12, 0.1));
    let green = v3(0.07, 0.27, 0.15);
    let layers = 9;
    for l in 0..layers {
        let t = l as f32 / layers as f32;
        let y0 = 1.1 + t * 11.6;
        let r = lerp(4.6, 0.95, t);
        cone(b, y0, y0 + 2.9, r, 18, l * 77 + 5, green * (0.9 + 0.3 * t));
        b.mat = M_SNOW;
        cone(b, y0 + 1.15, y0 + 2.95, r * 0.70, 18, l * 77 + 5, SNOW * 0.95);
        b.mat = M_PLAIN;
    }
    // Five-pointed star.
    b.mat = M_EMIT;
    let c = v3(0.0, 15.0, 0.0);
    for k in 0..10 {
        let pt = |k: usize| {
            let r = if k.is_multiple_of(2) { 0.8 } else { 0.33 };
            let a = k as f32 * TAU / 10.0;
            c + v3(0.0, a.cos() * r, a.sin() * r)
        };
        for x in [0.18, -0.18] {
            b.flat(
                [pt(k), pt(k + 1), c + v3(x, 0.0, 0.0)],
                c - v3(x, 0.0, 0.0),
                v3(1.0, 0.85, 0.3),
            );
        }
    }
    b.mat = M_XMAS;
    let colors = [
        v3(1.0, 0.16, 0.14),
        v3(0.2, 1.0, 0.25),
        v3(0.25, 0.45, 1.0),
        v3(1.0, 0.8, 0.2),
        v3(1.0, 0.35, 1.0),
    ];
    let mut rng = Rng::new(seed ^ 0xC0FFEE);
    let n = 170;
    for k in 0..n {
        let t = k as f32 / n as f32;
        // Bulbs sit on the ragged surface of the layers.
        let y = 1.6 + t * 12.2;
        let a = t * 62.0;
        let r = lerp(4.35, 0.75, t) * rng.rangef(0.86, 0.98);
        let p = v3(a.cos() * r, y, a.sin() * r);
        b.ball(p, v3(0.13, 0.15, 0.13), 5, 7, 0.0, colors[k % colors.len()]);
    }
}

fn building(b: &mut Builder, world: &World, bi: usize) {
    let bl = &world.buildings[bi];
    let c = building_anchor(bl);
    let season = world.season_at(c.x, c.z);
    let mut tris = Vec::new();
    if world.razed[bi] {
        rubble_mesh(&mut tris, world, bi);
        b.add_tris(&tris);
        b.id = 0;
        b.at = Place::new(c, 0.0);
        b.at.o.y = world.base(bi);
        // Lumps of masonry between the slabs, with snow on some.
        let (hx, hz) = (
            (bl.x1 - bl.x0) as f32 * TILE * 0.45,
            (bl.z1 - bl.z0) as f32 * TILE * 0.45,
        );
        for k in 0..(hx * hz / 3.0) as u32 {
            let r = |q: u32| hashf(hash3(bi as i32 + 7, k as i32, q as i32));
            let p = v3((r(1) * 2.0 - 1.0) * hx, 0.3 + 0.7 * r(2), (r(3) * 2.0 - 1.0) * hz);
            let s = 0.3 + 0.5 * r(4);
            b.mat = if season == Season::Winter && r(5) < 0.3 {
                M_SNOW
            } else {
                M_PLAIN
            };
            let col = if b.mat == M_SNOW {
                SNOW
            } else {
                bl.color * (0.45 + 0.4 * r(6))
            };
            b.ball(p, v3(s, s * 0.7, s), 4, 6, 0.5, col);
        }
        return;
    }
    building_mesh(&mut tris, world, bi, bl, season);
    b.aux = world.base(bi);
    b.top = Some(bl.height.round() as u8);
    b.add_tris(&tris);
    (b.aux, b.top) = (0.0, None);
    b.at = Place::new(v2(0.0, 0.0), 0.0);
    b.at.o.y = world.base(bi);
    let (ax, az) = (bl.x0 as f32 * TILE, bl.z0 as f32 * TILE);
    let (bx, bz) = (bl.x1 as f32 * TILE, bl.z1 as f32 * TILE);
    let h = bl.height;
    let winter = season == Season::Winter;
    let hs = hash_u32(bi as u32 + 1);
    b.id = (bi + 1) as u16;
    // A stone plinth keeps the wall from ending in nothing.
    b.mat = M_PLAIN;
    let ledge = |b: &mut Builder, y0: f32, y1: f32, out: f32, inn: f32, c: V3| {
        b.boxy(v3(ax - out, y0, az - out), v3(bx + out, y1, az + inn), c);
        b.boxy(v3(ax - out, y0, bz - inn), v3(bx + out, y1, bz + out), c);
        b.boxy(v3(ax - out, y0, az + inn), v3(ax + inn, y1, bz - inn), c);
        b.boxy(v3(bx - inn, y0, az + inn), v3(bx + out, y1, bz - inn), c);
    };
    ledge(b, 0.0, 0.45, 0.07, 0.0, bl.color * 0.55);
    if h <= 7.5 {
        // Chimney, with a cap of snow in winter.
        let (cx, cz) = (lerp(ax, bx, 0.3), lerp(az, bz, 0.35));
        let top = h + 2.6 + 0.12 * (bx - ax).min(bz - az);
        b.boxy(
            v3(cx - 0.35, h, cz - 0.35),
            v3(cx + 0.35, top, cz + 0.35),
            v3(0.45, 0.24, 0.18),
        );
        if winter {
            b.mat = M_SNOW;
            b.boxy(v3(cx - 0.4, top, cz - 0.4), v3(cx + 0.4, top + 0.14, cz + 0.4), SNOW);
        }
        return;
    }
    // Parapet around the flat roof.
    ledge(b, h - 0.35, h + 0.55, 0.14, 0.25, bl.color * 0.82);
    if winter {
        b.mat = M_SNOW;
        ledge(b, h + 0.55, h + 0.68, 0.10, 0.22, SNOW);
        b.mat = M_PLAIN;
    }
    // Ventilation boxes and a mast.
    for k in 0..(1 + hs % 3) {
        let r = |n: u32| hashf(hash_u32(hs ^ (k * 97 + n)));
        let (x, z) = (lerp(ax + 1.5, bx - 1.5, r(1)), lerp(az + 1.5, bz - 1.5, r(2)));
        b.boxy(
            v3(x - 0.6, h, z - 0.45),
            v3(x + 0.6, h + 0.8, z + 0.45),
            v3(0.55, 0.57, 0.6),
        );
        if winter {
            b.mat = M_SNOW;
            b.boxy(v3(x - 0.58, h + 0.8, z - 0.43), v3(x + 0.58, h + 0.92, z + 0.43), SNOW);
            b.mat = M_PLAIN;
        }
    }
    if h > 25.0 {
        let m = v3((ax + bx) * 0.5, h, (az + bz) * 0.5);
        b.tube(m, m + v3(0.0, 5.0, 0.0), 0.08, 0.03, 6, v3(0.4, 0.4, 0.43));
        b.mat = M_EMIT;
        b.ball(
            m + v3(0.0, 5.05, 0.0),
            v3(0.12, 0.12, 0.12),
            5,
            7,
            0.0,
            v3(1.0, 0.1, 0.08),
        );
    }
}

/// What is left of a building that is cut away in the isometric view.
pub fn stub(b: &mut Builder, world: &World, id: u16) {
    let mut tris = Vec::new();
    crate::game::building_stub(&mut tris, world, id);
    b.aux = world.base(id as usize - 1);
    b.top = Some(200);
    b.add_tris(&tris);
    (b.aux, b.top) = (0.0, None);
}

/// Detailed meshes of the given chunks, in the same order.
pub fn chunks(world: &World, grid: &ChunkGrid, wanted: &[usize]) -> Vec<Vec<Vertex>> {
    let mut slot = vec![usize::MAX; grid.len()];
    for (k, &ci) in wanted.iter().enumerate() {
        slot[ci] = k;
    }
    let mut out: Vec<Builder> = wanted.iter().map(|_| Builder::new()).collect();
    for (k, &ci) in wanted.iter().enumerate() {
        let mut ground = Vec::new();
        ground_mesh(&mut ground, world, grid, ci);
        out[k].mat = M_GROUND;
        for t in &ground {
            // Smooth normals: hills are round, not made of triangles.
            out[k].world_tri(t.v, t.v.map(|p| world.ground_normal(p.x, p.z)), t.c);
        }
    }
    let mut place = |p: V2, f: &mut dyn FnMut(&mut Builder)| {
        let k = slot[grid.index(p)];
        if k != usize::MAX {
            f(&mut out[k]);
        }
    };
    for (bi, b) in world.buildings.iter().enumerate() {
        place(building_anchor(b), &mut |o| building(o, world, bi));
    }
    for (pi, p) in world.props.iter().enumerate() {
        place(v2(p.x, p.z), &mut |o| prop(o, world, pi));
    }
    for j in 0..world.h {
        for i in 0..world.w {
            if world.tile(i, j).is_road() {
                place(v2((i as f32 + 0.5) * TILE, (j as f32 + 0.5) * TILE), &mut |o| {
                    let mut tris = Vec::new();
                    railings(&mut tris, world, i, j);
                    o.add_tris(&tris);
                });
            }
        }
    }
    out.into_iter().map(|b| b.v).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every triangle must face the way its normals point, or it would be
    /// culled and leave a hole.
    fn check(v: &[Vertex]) {
        assert!(!v.is_empty() && v.len().is_multiple_of(3));
        for t in v.chunks(3) {
            let p = |k: usize| v3(t[k].pos[0], t[k].pos[1], t[k].pos[2]);
            let n = |k: usize| v3(t[k].nrm[0] as f32, t[k].nrm[1] as f32, t[k].nrm[2] as f32);
            let face = (p(1) - p(0)).cross(p(2) - p(0));
            assert!(face.dot(n(0) + n(1) + n(2)) >= -1e-3);
            assert!([p(0), p(1), p(2)].iter().all(|q| q.len().is_finite()));
        }
    }

    #[test]
    fn models_are_closed_and_face_outwards() {
        for (wrecked, police) in [(false, false), (false, true), (true, false)] {
            let v = mesh(Mesh::Car {
                snow: true,
                lights: true,
                braking: true,
                wrecked,
                police,
                flash: 1,
            });
            check(&v);
            let reach = v.iter().map(|v| v2(v.pos[0], v.pos[2]).len()).fold(0.0, f32::max);
            assert!((2.0..2.8).contains(&reach), "fits the collision shape: {reach}");
            assert_eq!(v.iter().any(|v| v.col[3] == 1), !wrecked, "takes the car's colour");
        }
        for down in [false, true] {
            let v = mesh(Mesh::Person {
                step: (!down).then_some(4),
                down,
                held: Held::Pistol as u8,
            });
            check(&v);
            let top = v.iter().map(|v| v.pos[1]).fold(0.0, f32::max);
            assert!(if down { top < 1.0 } else { (1.6..2.0).contains(&top) }, "height {top}");
            assert!(v.iter().any(|v| v.col[3] == 1) && v.iter().any(|v| v.col[3] == 2));
        }
        for phase in 0..3 {
            check(&mesh(Mesh::Lamp(phase)));
        }
    }

    #[test]
    fn city_chunks_have_geometry_for_every_chunk() {
        let w = World::generate(11, 48);
        let grid = ChunkGrid::new(&w);
        let all: Vec<usize> = (0..grid.len()).collect();
        let meshes = chunks(&w, &grid, &all);
        assert_eq!(meshes.len(), grid.len());
        assert!(meshes.iter().all(|m| m.len() >= 6));
        // Rebuilding one chunk gives the same mesh as building everything.
        let one = chunks(&w, &grid, &[7]);
        assert_eq!(one[0].len(), meshes[7].len());
    }
}
