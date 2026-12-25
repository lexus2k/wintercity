//! Small vector / matrix helpers, hashing, noise and a deterministic RNG.

use std::ops::{Add, AddAssign, Mul, Neg, Sub};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct V3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

pub const fn v3(x: f32, y: f32, z: f32) -> V3 {
    V3 { x, y, z }
}

impl V3 {
    pub const ZERO: V3 = v3(0.0, 0.0, 0.0);
    pub const UP: V3 = v3(0.0, 1.0, 0.0);

    pub fn dot(self, o: V3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    pub fn cross(self, o: V3) -> V3 {
        v3(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }
    pub fn len(self) -> f32 {
        self.dot(self).sqrt()
    }
    pub fn norm(self) -> V3 {
        let l = self.len();
        if l > 1e-9 {
            self * (1.0 / l)
        } else {
            self
        }
    }
    pub fn mulv(self, o: V3) -> V3 {
        v3(self.x * o.x, self.y * o.y, self.z * o.z)
    }
    pub fn lerp(self, o: V3, t: f32) -> V3 {
        self + (o - self) * t
    }
    pub fn xz(self) -> V2 {
        v2(self.x, self.z)
    }
}

impl Add for V3 {
    type Output = V3;
    fn add(self, o: V3) -> V3 {
        v3(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}
impl AddAssign for V3 {
    fn add_assign(&mut self, o: V3) {
        *self = *self + o;
    }
}
impl Sub for V3 {
    type Output = V3;
    fn sub(self, o: V3) -> V3 {
        v3(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}
impl Mul<f32> for V3 {
    type Output = V3;
    fn mul(self, s: f32) -> V3 {
        v3(self.x * s, self.y * s, self.z * s)
    }
}
impl Neg for V3 {
    type Output = V3;
    fn neg(self) -> V3 {
        v3(-self.x, -self.y, -self.z)
    }
}

/// A point or direction on the ground plane (x = east, z = south).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct V2 {
    pub x: f32,
    pub z: f32,
}

pub const fn v2(x: f32, z: f32) -> V2 {
    V2 { x, z }
}

impl V2 {
    /// Unit vector for a heading. Yaw 0 points east, +PI/2 points south, so
    /// increasing yaw turns clockwise when the map is seen from above.
    pub fn from_yaw(yaw: f32) -> V2 {
        v2(yaw.cos(), yaw.sin())
    }
    /// The direction 90 degrees to the right of this one.
    pub fn right(self) -> V2 {
        v2(-self.z, self.x)
    }
    pub fn dot(self, o: V2) -> f32 {
        self.x * o.x + self.z * o.z
    }
    pub fn len(self) -> f32 {
        self.dot(self).sqrt()
    }
    pub fn norm(self) -> V2 {
        let l = self.len();
        if l > 1e-9 {
            self * (1.0 / l)
        } else {
            self
        }
    }
    pub fn yaw(self) -> f32 {
        self.z.atan2(self.x)
    }
    pub fn at(self, y: f32) -> V3 {
        v3(self.x, y, self.z)
    }
}

impl Add for V2 {
    type Output = V2;
    fn add(self, o: V2) -> V2 {
        v2(self.x + o.x, self.z + o.z)
    }
}
impl Sub for V2 {
    type Output = V2;
    fn sub(self, o: V2) -> V2 {
        v2(self.x - o.x, self.z - o.z)
    }
}
impl Neg for V2 {
    type Output = V2;
    fn neg(self) -> V2 {
        v2(-self.x, -self.z)
    }
}
impl Mul<f32> for V2 {
    type Output = V2;
    fn mul(self, s: f32) -> V2 {
        v2(self.x * s, self.z * s)
    }
}

/// Row-major 4x4 matrix acting on column vectors (OpenGL conventions).
#[derive(Clone, Copy, Debug)]
pub struct M4(pub [[f32; 4]; 4]);

impl M4 {
    pub fn mul(&self, o: &M4) -> M4 {
        let mut r = [[0.0; 4]; 4];
        for (i, row) in r.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                *cell = (0..4).map(|k| self.0[i][k] * o.0[k][j]).sum();
            }
        }
        M4(r)
    }

    /// Transform a point (w = 1) into homogeneous coordinates.
    #[inline]
    pub fn apply(&self, p: V3) -> [f32; 4] {
        let m = &self.0;
        [
            m[0][0] * p.x + m[0][1] * p.y + m[0][2] * p.z + m[0][3],
            m[1][0] * p.x + m[1][1] * p.y + m[1][2] * p.z + m[1][3],
            m[2][0] * p.x + m[2][1] * p.y + m[2][2] * p.z + m[2][3],
            m[3][0] * p.x + m[3][1] * p.y + m[3][2] * p.z + m[3][3],
        ]
    }

    pub fn look_at(eye: V3, target: V3, up: V3) -> M4 {
        let f = (target - eye).norm();
        let s = f.cross(up).norm();
        let u = s.cross(f);
        M4([
            [s.x, s.y, s.z, -s.dot(eye)],
            [u.x, u.y, u.z, -u.dot(eye)],
            [-f.x, -f.y, -f.z, f.dot(eye)],
            [0.0, 0.0, 0.0, 1.0],
        ])
    }

    pub fn perspective(fovy: f32, aspect: f32, n: f32, f: f32) -> M4 {
        let t = 1.0 / (fovy * 0.5).tan();
        M4([
            [t / aspect, 0.0, 0.0, 0.0],
            [0.0, t, 0.0, 0.0],
            [0.0, 0.0, (f + n) / (n - f), 2.0 * f * n / (n - f)],
            [0.0, 0.0, -1.0, 0.0],
        ])
    }

    pub fn ortho(half_w: f32, half_h: f32, n: f32, f: f32) -> M4 {
        M4([
            [1.0 / half_w, 0.0, 0.0, 0.0],
            [0.0, 1.0 / half_h, 0.0, 0.0],
            [0.0, 0.0, -2.0 / (f - n), -(f + n) / (f - n)],
            [0.0, 0.0, 0.0, 1.0],
        ])
    }
}

pub fn clamp(v: f32, lo: f32, hi: f32) -> f32 {
    v.max(lo).min(hi)
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = clamp((x - e0) / (e1 - e0), 0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn fract(x: f32) -> f32 {
    x - x.floor()
}

/// Move `v` towards `target` by at most `step`.
pub fn approach(v: f32, target: f32, step: f32) -> f32 {
    if v < target {
        (v + step).min(target)
    } else {
        (v - step).max(target)
    }
}

/// Wrap an angle into (-PI, PI].
pub fn wrap_angle(a: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    let mut a = (a + PI) % TAU;
    if a < 0.0 {
        a += TAU;
    }
    a - PI
}

pub fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

pub fn hash2(i: i32, j: i32) -> u32 {
    hash_u32((i as u32).wrapping_mul(0x9E37_79B1) ^ hash_u32((j as u32) ^ 0x85eb_ca6b))
}

pub fn hash3(i: i32, j: i32, k: i32) -> u32 {
    hash_u32(hash2(i, j) ^ (k as u32).wrapping_mul(0xC2B2_AE35))
}

/// Hash to a float in [0, 1).
pub fn hashf(h: u32) -> f32 {
    (h >> 8) as f32 / 16_777_216.0
}

/// Smooth value noise in [0, 1).
pub fn noise2(x: f32, z: f32) -> f32 {
    let ix = x.floor();
    let iz = z.floor();
    let fx = x - ix;
    let fz = z - iz;
    let (ix, iz) = (ix as i32, iz as i32);
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uz = fz * fz * (3.0 - 2.0 * fz);
    let a = hashf(hash2(ix, iz));
    let b = hashf(hash2(ix + 1, iz));
    let c = hashf(hash2(ix, iz + 1));
    let d = hashf(hash2(ix + 1, iz + 1));
    lerp(lerp(a, b, ux), lerp(c, d, ux), uz)
}

/// SplitMix64: small, fast and deterministic, so a seed always gives the same city.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform float in [0, 1).
    pub fn f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / 16_777_216.0
    }
    pub fn rangef(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.f32()
    }
    /// Uniform integer in [lo, hi). Returns `lo` when the range is empty.
    pub fn range(&mut self, lo: i32, hi: i32) -> i32 {
        if hi <= lo {
            return lo;
        }
        lo + (self.next_u64() % (hi - lo) as u64) as i32
    }
    pub fn chance(&mut self, p: f32) -> bool {
        self.f32() < p
    }
    pub fn pick<T: Copy>(&mut self, s: &[T]) -> T {
        s[self.range(0, s.len() as i32) as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaw_right_is_clockwise() {
        // Facing east, right hand points south (+z).
        let r = V2::from_yaw(0.0).right();
        assert!((r.x - 0.0).abs() < 1e-6 && (r.z - 1.0).abs() < 1e-6);
    }

    #[test]
    fn look_at_puts_target_in_front() {
        let eye = v3(0.0, 2.0, 0.0);
        let view = M4::look_at(eye, v3(10.0, 2.0, 0.0), V3::UP);
        let p = view.apply(v3(10.0, 2.0, 0.0));
        assert!(p[2] < 0.0, "camera looks down -z in view space");
        assert!(p[0].abs() < 1e-4 && p[1].abs() < 1e-4);
    }

    #[test]
    fn rng_is_deterministic_and_in_range() {
        let mut a = Rng::new(7);
        let mut b = Rng::new(7);
        for _ in 0..1000 {
            let x = a.range(3, 9);
            assert_eq!(x, b.range(3, 9));
            assert!((3..9).contains(&x));
            let f = a.f32();
            b.f32();
            assert!((0.0..1.0).contains(&f));
        }
    }

    #[test]
    fn wrap_angle_range() {
        for i in -20..20 {
            let a = wrap_angle(i as f32 * 1.3);
            assert!(a > -std::f32::consts::PI - 1e-5 && a <= std::f32::consts::PI + 1e-5);
        }
    }
}
