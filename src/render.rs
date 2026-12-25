//! Software renderer: a z-buffered triangle rasteriser that fills a small
//! G-buffer, followed by one deferred lighting pass per pixel. The same code
//! draws the orthographic isometric view and the perspective first-person view.

use crate::math::*;
use crate::scene::*;
use crate::term::surf::{self, tex};
use crate::tracks::Tracks;
use crate::world::*;
use std::collections::HashSet;

/// A coloured particle (debris, sparks, smoke, snow puffs).
#[derive(Clone, Copy, Debug)]
pub struct Point {
    pub pos: V3,
    pub col: V3,
    /// Glows instead of being lit by the environment.
    pub emissive: bool,
    /// Drawn as a 2x2 block instead of a single pixel.
    pub big: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub vp: M4,
    pub eye: V3,
    pub fwd: V3,
    pub right: V3,
    pub up: V3,
    pub ortho: bool,
    pub tan_half: f32,
    pub aspect: f32,
    pub fog: bool,
}

impl Camera {
    pub fn perspective(eye: V3, fwd: V3, fovy: f32, aspect: f32) -> Camera {
        let fwd = fwd.norm();
        let right = fwd.cross(V3::UP).norm();
        let up = right.cross(fwd);
        let view = M4::look_at(eye, eye + fwd, V3::UP);
        let proj = M4::perspective(fovy, aspect, 0.08, 320.0);
        Camera {
            vp: proj.mul(&view),
            eye,
            fwd,
            right,
            up,
            ortho: false,
            tan_half: (fovy * 0.5).tan(),
            aspect,
            fog: true,
        }
    }

    /// Orthographic camera looking at `target` along `dir`; `half_h` metres
    /// are visible above and below the centre of the screen.
    pub fn ortho(target: V3, dir: V3, half_h: f32, aspect: f32) -> Camera {
        let fwd = dir.norm();
        let eye = target - fwd * 300.0;
        let right = fwd.cross(V3::UP).norm();
        let up = right.cross(fwd);
        let view = M4::look_at(eye, target, V3::UP);
        let proj = M4::ortho(half_h * aspect, half_h, 1.0, 700.0);
        Camera {
            vp: proj.mul(&view),
            eye,
            fwd,
            right,
            up,
            ortho: true,
            tan_half: 0.0,
            aspect,
            fog: false,
        }
    }
}

/// Lighting conditions for a time of day.
#[derive(Clone, Copy, Debug)]
pub struct Env {
    pub sun_dir: V3,
    pub sun_col: V3,
    pub moon_col: V3,
    pub ambient: V3,
    /// 0 at noon, 1 in the middle of the night.
    pub night: f32,
    pub sky_top: V3,
    pub sky_horizon: V3,
    pub fog_density: f32,
    /// Fraction of windows with lights on.
    pub lit_windows: f32,
    /// How much a blizzard whitens everything (isometric view).
    pub haze: f32,
}

impl Env {
    pub fn at(hour: f32) -> Env {
        use std::f32::consts::{PI, TAU};
        // Low winter sun: rises ~8:00, sets ~16:00, peaks ~24 degrees.
        let elev = 0.84 * ((hour - 12.0) / 24.0 * TAU).cos() - 0.42;
        let az = PI * (hour - 12.0) / 12.0;
        let sun_dir = v3(-az.sin() * elev.cos(), elev.sin(), az.cos() * elev.cos()).norm();
        let day = smoothstep(-0.14, 0.16, elev);
        let night = 1.0 - day;
        let dusk = (-(elev / 0.13).powi(2)).exp();
        let sun_up = smoothstep(-0.03, 0.08, elev);
        let warm = smoothstep(0.0, 0.3, elev);
        let sun_col = v3(1.0, 0.55, 0.32).lerp(v3(1.0, 0.95, 0.86), warm) * (0.85 * sun_up);
        let ambient = v3(0.06, 0.08, 0.15).lerp(v3(0.55, 0.62, 0.74), day) + v3(0.12, 0.05, 0.02) * dusk;
        let sky_top = v3(0.01, 0.02, 0.06).lerp(v3(0.33, 0.52, 0.82), day);
        let sky_horizon = v3(0.05, 0.06, 0.12)
            .lerp(v3(0.80, 0.86, 0.93), day)
            .lerp(v3(0.95, 0.55, 0.38), dusk * 0.7);
        let late = smoothstep(0.0, 2.0, hour) * (1.0 - smoothstep(4.0, 6.5, hour));
        let lit_windows = lerp(0.04, 0.55, smoothstep(0.2, 0.7, night)) * (1.0 - 0.6 * late);
        Env {
            sun_dir,
            sun_col,
            moon_col: v3(0.10, 0.12, 0.18) * smoothstep(0.3, 0.9, night),
            ambient,
            night,
            sky_top,
            sky_horizon,
            fog_density: lerp(0.010, 0.016, night),
            lit_windows,
            haze: 0.0,
        }
    }

    /// The same time of day in a blizzard of strength `k` (0..1): grey sky,
    /// weak sun and a wall of snow in the distance.
    pub fn stormy(mut self, k: f32) -> Env {
        let grey = v3(0.10, 0.11, 0.14).lerp(v3(0.74, 0.77, 0.82), 1.0 - self.night);
        self.sky_top = self.sky_top.lerp(grey, 0.9 * k);
        self.sky_horizon = self.sky_horizon.lerp(grey, 0.9 * k);
        self.sun_col = self.sun_col * (1.0 - 0.85 * k);
        self.moon_col = self.moon_col * (1.0 - 0.6 * k);
        self.fog_density += 0.045 * k;
        self.haze = 0.3 * k;
        self
    }

    pub fn lamps_on(&self) -> bool {
        self.night > 0.35
    }
}

pub struct Frame<'a> {
    pub cam: Camera,
    pub env: Env,
    pub world: &'a World,
    pub chunks: &'a [Chunk],
    pub dynamic: &'a [Tri],
    /// Drawn again where hidden, as a highlighted silhouette (iso view).
    pub xray: &'a [Tri],
    pub lights: &'a [Light],
    pub spots: &'a [Spot],
    pub snow: &'a [V3],
    pub points: &'a [Point],
    pub broken_windows: &'a HashSet<u64>,
    /// Buildings (index + 1) cut away because they hide the player.
    pub hidden: &'a HashSet<u16>,
    pub time: f32,
    pub tracks: &'a Tracks,
}

#[derive(Clone, Copy)]
struct CV {
    sx: f32,
    sy: f32,
    sz: f32,
    iw: f32,
    /// World position divided by w, for perspective-correct interpolation.
    wp: V3,
}

pub struct Renderer {
    pub w: usize,
    pub h: usize,
    depth: Vec<f32>,
    pos: Vec<V3>,
    nrm: Vec<V3>,
    alb: Vec<V3>,
    mat: Vec<u8>,
    id: Vec<u16>,
    xray: Vec<bool>,
    /// 0 = static scene, 1 = car or person, 2 = the player.
    kind: Vec<u8>,
    /// Distance from the camera (scratch for the edge pass).
    dist: Vec<f32>,
    pub out: Vec<[u8; 3]>,
    /// Surface value per pixel for the character modes (see `term::surf`).
    pub tex: Vec<u16>,
    /// Triangles that survived culling in the last frame (for stats/tests).
    pub tri_count: usize,
    threads: usize,
}

impl Renderer {
    pub fn new(w: usize, h: usize) -> Renderer {
        let mut r = Renderer {
            w: 0,
            h: 0,
            depth: Vec::new(),
            pos: Vec::new(),
            nrm: Vec::new(),
            alb: Vec::new(),
            mat: Vec::new(),
            id: Vec::new(),
            xray: Vec::new(),
            kind: Vec::new(),
            dist: Vec::new(),
            out: Vec::new(),
            tex: Vec::new(),
            tri_count: 0,
            threads: std::thread::available_parallelism().map_or(1, |n| n.get().min(8)),
        };
        r.resize(w, h);
        r
    }

    pub fn resize(&mut self, w: usize, h: usize) {
        let n = w * h;
        self.w = w;
        self.h = h;
        self.depth = vec![f32::INFINITY; n];
        self.pos = vec![V3::ZERO; n];
        self.nrm = vec![V3::UP; n];
        self.alb = vec![V3::ZERO; n];
        self.mat = vec![M_NONE; n];
        self.id = vec![0; n];
        self.xray = vec![false; n];
        self.kind = vec![0; n];
        self.dist = vec![0.0; n];
        self.out = vec![[0, 0, 0]; n];
        self.tex = vec![0; n];
    }

    pub fn render(&mut self, f: &Frame) {
        self.depth.fill(f32::INFINITY);
        self.mat.fill(M_NONE);
        self.xray.fill(false);
        self.tri_count = 0;
        for c in f.chunks {
            if !box_visible(&f.cam, c.min, c.max) {
                continue;
            }
            for t in &c.tris {
                if t.id != 0 && !f.hidden.is_empty() && f.hidden.contains(&t.id) {
                    continue;
                }
                self.draw_tri(t, &f.cam, false, 0);
            }
        }
        for t in f.dynamic {
            let kind = if t.mat == M_SHADOW || (t.id != 0 && t.id != PLAYER_ID) {
                0
            } else if t.id == PLAYER_ID {
                2
            } else {
                1
            };
            self.draw_tri(t, &f.cam, false, kind);
        }
        for t in f.xray {
            self.draw_tri(t, &f.cam, true, 0);
        }
        self.shade(f);
        self.mark_edges(&f.cam);
        self.draw_snow(f);
    }

    fn draw_tri(&mut self, t: &Tri, cam: &Camera, xray: bool, kind: u8) {
        let facing = if cam.ortho {
            -t.n.dot(cam.fwd)
        } else {
            t.n.dot(cam.eye - t.v[0])
        };
        if facing <= 0.0 {
            return;
        }
        let c = [cam.vp.apply(t.v[0]), cam.vp.apply(t.v[1]), cam.vp.apply(t.v[2])];
        let all = |f: &dyn Fn(&[f32; 4]) -> bool| c.iter().all(f);
        if all(&|p| p[0] > p[3])
            || all(&|p| p[0] < -p[3])
            || all(&|p| p[1] > p[3])
            || all(&|p| p[1] < -p[3])
            || all(&|p| p[2] < -p[3])
            || all(&|p| p[2] > p[3])
        {
            return;
        }
        self.tri_count += 1;
        // Clip against the near plane (z >= -w).
        let mut poly: [([f32; 4], V3); 4] = [([0.0; 4], V3::ZERO); 4];
        let mut n = 0;
        for i in 0..3 {
            let (a, wa) = (c[i], t.v[i]);
            let (b, wb) = (c[(i + 1) % 3], t.v[(i + 1) % 3]);
            let da = a[2] + a[3];
            let db = b[2] + b[3];
            if da >= 0.0 {
                poly[n] = (a, wa);
                n += 1;
            }
            if (da >= 0.0) != (db >= 0.0) {
                let s = da / (da - db);
                let p = [
                    a[0] + (b[0] - a[0]) * s,
                    a[1] + (b[1] - a[1]) * s,
                    a[2] + (b[2] - a[2]) * s,
                    a[3] + (b[3] - a[3]) * s,
                ];
                poly[n] = (p, wa + (wb - wa) * s);
                n += 1;
            }
        }
        if n < 3 {
            return;
        }
        let (w, h) = (self.w as f32, self.h as f32);
        let mut sv = [CV {
            sx: 0.0,
            sy: 0.0,
            sz: 0.0,
            iw: 0.0,
            wp: V3::ZERO,
        }; 4];
        for i in 0..n {
            let (p, wp) = poly[i];
            let iw = 1.0 / p[3].max(1e-6);
            sv[i] = CV {
                sx: (p[0] * iw * 0.5 + 0.5) * w,
                sy: (0.5 - p[1] * iw * 0.5) * h,
                sz: p[2] * iw,
                iw,
                wp: wp * iw,
            };
        }
        for k in 1..n - 1 {
            self.raster(sv[0], sv[k], sv[k + 1], t, xray, kind);
        }
    }

    fn raster(&mut self, a: CV, b: CV, c: CV, t: &Tri, xray: bool, kind: u8) {
        let area = (b.sx - a.sx) * (c.sy - a.sy) - (b.sy - a.sy) * (c.sx - a.sx);
        if area.abs() < 1e-8 {
            return;
        }
        let inv = 1.0 / area;
        let minx = a.sx.min(b.sx).min(c.sx).floor().max(0.0) as i32;
        let maxx = a.sx.max(b.sx).max(c.sx).ceil().min(self.w as f32 - 1.0) as i32;
        let miny = a.sy.min(b.sy).min(c.sy).floor().max(0.0) as i32;
        let maxy = a.sy.max(b.sy).max(c.sy).ceil().min(self.h as f32 - 1.0) as i32;
        if minx > maxx || miny > maxy {
            return;
        }
        // Barycentric weights are affine in screen space: w = A*x + B*y + C.
        let edge = |p: &CV, q: &CV| {
            let ea = (p.sy - q.sy) * inv;
            let eb = (q.sx - p.sx) * inv;
            let ec = (p.sx * q.sy - p.sy * q.sx) * inv;
            (ea, eb, ec)
        };
        let (a0, b0, c0) = edge(&b, &c); // weight of a
        let (a1, b1, c1) = edge(&c, &a); // weight of b
        const EPS: f32 = -1e-5;
        for y in miny..=maxy {
            let py = y as f32 + 0.5;
            let row = y as usize * self.w;
            for x in minx..=maxx {
                let px = x as f32 + 0.5;
                let l0 = a0 * px + b0 * py + c0;
                let l1 = a1 * px + b1 * py + c1;
                let l2 = 1.0 - l0 - l1;
                if l0 < EPS || l1 < EPS || l2 < EPS {
                    continue;
                }
                let z = l0 * a.sz + l1 * b.sz + l2 * c.sz;
                let i = row + x as usize;
                if xray {
                    if z > self.depth[i] + 1e-4 {
                        self.xray[i] = true;
                    }
                    continue;
                }
                if z >= self.depth[i] {
                    continue;
                }
                self.depth[i] = z;
                let iw = l0 * a.iw + l1 * b.iw + l2 * c.iw;
                self.pos[i] = (a.wp * l0 + b.wp * l1 + c.wp * l2) * (1.0 / iw);
                self.nrm[i] = t.n;
                self.alb[i] = t.c;
                self.mat[i] = t.mat;
                self.id[i] = t.id;
                self.kind[i] = kind;
            }
        }
    }

    /// Light every pixel. Rows are shared out between threads.
    fn shade(&mut self, f: &Frame) {
        if self.w == 0 || self.h == 0 {
            return;
        }
        let mut out = std::mem::take(&mut self.out);
        let mut tex = std::mem::take(&mut self.tex);
        // Small pictures are done before a thread would have started.
        let threads = if self.w * self.h < 6000 { 1 } else { self.threads };
        let rows = self.h.div_ceil(threads);
        let parts = out.chunks_mut(rows * self.w).zip(tex.chunks_mut(rows * self.w));
        let this = &*self;
        std::thread::scope(|s| {
            for (k, (out, tex)) in parts.enumerate() {
                let mut work = move || this.shade_rows(f, k * rows, out, tex);
                if threads == 1 {
                    work();
                } else {
                    s.spawn(work);
                }
            }
        });
        self.out = out;
        self.tex = tex;
    }

    /// Shade the rows from `y0` on into slices that hold just those rows.
    fn shade_rows(&self, f: &Frame, y0: usize, out: &mut [[u8; 3]], tex_out: &mut [u16]) {
        let env = &f.env;
        let cam = &f.cam;
        let lamps_on = env.lamps_on();
        let moon_dir = v3(-env.sun_dir.x, (-env.sun_dir.y).max(0.25), -env.sun_dir.z).norm();
        let fog_col = env.sky_horizon;
        let sunny = env.sun_col.x > 0.05;
        for y in y0..y0 + out.len() / self.w {
            for x in 0..self.w {
                let i = y * self.w + x;
                let mat = self.mat[i];
                let mut surface = surf::PLAIN;
                let col = if mat == M_NONE {
                    let (c, t) = self.background(f, x, y);
                    surface = t;
                    c
                } else {
                    let p = self.pos[i];
                    let mut n = self.nrm[i];
                    if mat == M_GROUND || mat == M_SHADOW {
                        // Rounded hills instead of visible triangles.
                        n = f.world.ground_normal(p.x, p.z);
                    }
                    let (albedo, emissive) = match mat {
                        M_GROUND => {
                            let (a, t) = tracked(f, p, ground_albedo(f.world, p, f.time));
                            surface = t;
                            (a, V3::ZERO)
                        }
                        M_SHADOW => {
                            let (a, t) = ground_albedo(f.world, p, f.time);
                            surface = t;
                            (a * 0.45, V3::ZERO)
                        }
                        M_FOLIAGE | M_SNOW => {
                            let class = if mat == M_FOLIAGE { surf::FOLIAGE } else { surf::SNOW };
                            let h = hash3(
                                (p.x * 2.0).floor() as i32,
                                (p.y * 2.0).floor() as i32,
                                (p.z * 2.0).floor() as i32,
                            );
                            surface = tex(class, h);
                            (self.alb[i], V3::ZERO)
                        }
                        M_WALL => wall(f.world, env, f.broken_windows, p, n, self.id[i], self.alb[i]),
                        M_EMIT => (V3::ZERO, self.alb[i]),
                        M_LAMP => {
                            if lamps_on {
                                (V3::ZERO, self.alb[i] * 1.3)
                            } else {
                                (v3(0.6, 0.6, 0.62), V3::ZERO)
                            }
                        }
                        M_XMAS => {
                            let tw = hashf(hash3((p.x * 3.0) as i32, (p.y * 3.0) as i32, (f.time * 2.0) as i32));
                            let k = lerp(0.35, 1.2, env.night) * if tw < 0.25 { 0.4 } else { 1.0 };
                            (self.alb[i] * 0.3, self.alb[i] * k)
                        }
                        _ => (self.alb[i], V3::ZERO),
                    };
                    let mut light = env.ambient * (0.8 + 0.2 * n.y);
                    let sun = n.dot(env.sun_dir);
                    if sunny && sun > 0.0 && !f.world.in_shade(p + n * 0.1, env.sun_dir) {
                        light += env.sun_col * sun;
                    }
                    light += env.moon_col * n.dot(moon_dir).max(0.0);
                    for l in f.lights {
                        let d = l.pos - p;
                        let d2 = d.dot(d);
                        let r2 = l.radius * l.radius;
                        if d2 >= r2 {
                            continue;
                        }
                        let dist = d2.sqrt().max(1e-3);
                        let ndl = (n.dot(d) / dist).max(0.0);
                        let att = (1.0 - d2 / r2).powi(2);
                        light += l.col * (att * ndl);
                    }
                    for s in f.spots {
                        let d = s.pos - p;
                        let d2 = d.dot(d);
                        if d2 >= s.range * s.range {
                            continue;
                        }
                        let dist = d2.sqrt().max(1e-3);
                        let l = d * (1.0 / dist);
                        let cone = smoothstep(s.cos_out, s.cos_in, -l.dot(s.dir));
                        if cone <= 0.0 {
                            continue;
                        }
                        let ndl = n.dot(l).max(0.0);
                        let att = (1.0 - dist / s.range).powi(2);
                        light += s.col * (cone * att * ndl);
                    }
                    let mut c = albedo.mulv(light) + emissive;
                    if cam.fog {
                        let dist = (p - cam.eye).len();
                        let k = (-dist * env.fog_density).exp();
                        c = fog_col.lerp(c, k);
                    } else if env.haze > 0.0 {
                        c = c.lerp(fog_col, env.haze);
                    }
                    c
                };
                let c = if self.xray[i] {
                    surface = surf::PLAIN;
                    col.lerp(v3(1.0, 0.62, 0.2), 0.55)
                } else {
                    col
                };
                out[i - y0 * self.w] = to_rgb(c);
                tex_out[i - y0 * self.w] = surface
                    | match self.kind[i] {
                        0 => 0,
                        1 => surf::ENTITY,
                        _ => surf::ENTITY | surf::PLAYER,
                    };
            }
        }
    }

    /// Sky colour and its surface class (stars, sun and moon are `STAR`).
    fn background(&self, f: &Frame, x: usize, y: usize) -> (V3, u16) {
        let sky = self.sky(f, x, y);
        (sky.0, if sky.1 { surf::STAR } else { surf::SKY })
    }

    fn sky(&self, f: &Frame, x: usize, y: usize) -> (V3, bool) {
        let env = &f.env;
        let cam = &f.cam;
        if cam.ortho {
            return (env.sky_horizon * 0.8, false);
        }
        let nx = (x as f32 + 0.5) / self.w as f32 * 2.0 - 1.0;
        let ny = 1.0 - (y as f32 + 0.5) / self.h as f32 * 2.0;
        let dir = (cam.fwd + cam.right * (nx * cam.tan_half * cam.aspect) + cam.up * (ny * cam.tan_half)).norm();
        if dir.y <= 0.0 {
            return (env.sky_horizon, false);
        }
        let t = dir.y.powf(0.6);
        let mut c = env.sky_horizon.lerp(env.sky_top, t);
        let s = dir.dot(env.sun_dir);
        if env.sun_dir.y > -0.05 && s > 0.9985 {
            return (v3(1.0, 0.95, 0.8), true);
        } else if env.sun_dir.y > -0.05 {
            c += env.sun_col * ((s - 0.97).max(0.0) * 6.0);
        }
        if env.night > 0.4 {
            let moon = v3(-env.sun_dir.x, (-env.sun_dir.y).max(0.25), -env.sun_dir.z).norm();
            if dir.dot(moon) > 0.9992 {
                return (v3(0.9, 0.92, 0.85), true);
            }
            let q = dir * 140.0;
            let h = hashf(hash3(q.x.floor() as i32, q.y.floor() as i32, q.z.floor() as i32));
            if h > 0.996 {
                let b = (h - 0.996) / 0.004 * smoothstep(0.4, 0.9, env.night) * smoothstep(0.02, 0.2, dir.y);
                return (c.lerp(v3(1.0, 1.0, 1.0), b), b > 0.3);
            }
        }
        (c, false)
    }

    /// Mark object outlines and creases from the geometry, for the character
    /// modes: a pixel is an edge when a neighbour lies clearly behind it
    /// (silhouette), when its right or lower neighbour faces another way
    /// (crease), belongs to another object, or is on the other side of a kerb.
    fn mark_edges(&mut self, cam: &Camera) {
        let (w, h) = (self.w, self.h);
        for i in 0..w * h {
            self.dist[i] = if self.mat[i] == M_NONE {
                f32::INFINITY
            } else if cam.ortho {
                (self.pos[i] - cam.eye).dot(cam.fwd)
            } else {
                (self.pos[i] - cam.eye).len()
            };
        }
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if self.mat[i] == M_NONE || self.xray[i] {
                    continue;
                }
                let d = self.dist[i];
                let gap = (d * 0.04).max(0.6);
                let mut edge = false;
                let neighbours = [
                    (x > 0).then(|| i - 1),
                    (x + 1 < w).then(|| i + 1),
                    (y > 0).then(|| i - w),
                    (y + 1 < h).then(|| i + w),
                ];
                for j in neighbours.into_iter().flatten() {
                    // Behind us and off our plane: a silhouette. (Flat ground
                    // seen at a grazing angle also jumps in depth, but stays
                    // on its plane.)
                    let off_plane =
                        self.mat[j] == M_NONE || self.nrm[i].dot(self.pos[j] - self.pos[i]).abs() > 0.25 + 0.01 * d;
                    if self.dist[j] > d + gap && off_plane {
                        edge = true;
                    }
                }
                for j in [neighbours[1], neighbours[3]].into_iter().flatten() {
                    if edge || self.mat[j] == M_NONE || (self.dist[j] - d).abs() > gap {
                        continue;
                    }
                    // Leaves and snow are lumpy: only their silhouettes count.
                    let soft = |m: u8| m == M_FOLIAGE || m == M_SNOW || m == M_XMAS;
                    let crease = self.nrm[i].dot(self.nrm[j]) < 0.8 && !(soft(self.mat[i]) && soft(self.mat[j]));
                    let object = self.kind[i] != self.kind[j];
                    let kerb = (self.tex[i] ^ self.tex[j]) & surf::ROADWAY != 0;
                    edge = crease || object || kerb;
                }
                if edge {
                    self.tex[i] |= surf::EDGE;
                }
            }
        }
    }

    /// Weather follows the district: snow in winter, rain in spring, falling
    /// leaves in autumn and clear skies in summer.
    fn draw_snow(&mut self, f: &Frame) {
        let bright = clamp(f.env.ambient.y * 1.4 + 0.28, 0.0, 1.0);
        let flake = to_rgb(v3(0.95, 0.96, 1.0) * bright);
        let rain = to_rgb(v3(0.62, 0.68, 0.80) * bright);
        let lit = clamp(f.env.ambient.y * 1.3 + 0.3, 0.0, 1.0);
        for (k, p) in f.snow.iter().enumerate() {
            let h = hash_u32(k as u32);
            match f.world.season_at(p.x, p.z) {
                Season::Winter => self.draw_point(f, *p, flake, false, tex(surf::FLAKE, h)),
                Season::Spring => {
                    self.draw_point(f, *p, rain, false, tex(surf::RAIN, h));
                    self.draw_point(f, *p + v3(0.0, 0.35, 0.0), rain, false, tex(surf::RAIN, h));
                }
                Season::Summer => {}
                Season::Autumn => {
                    let col = LEAF_COLORS[h as usize % LEAF_COLORS.len()] * lit;
                    self.draw_point(f, *p, to_rgb(col), false, tex(surf::LEAF, h >> 3));
                }
            }
        }
        for p in f.points {
            let col = if p.emissive { p.col } else { p.col * lit };
            self.draw_point(f, p.pos, to_rgb(col), p.big, surf::PLAIN);
        }
    }

    fn draw_point(&mut self, f: &Frame, p: V3, col: [u8; 3], force_big: bool, surface: u16) {
        {
            let c = f.cam.vp.apply(p);
            if c[3] <= 0.2 {
                return;
            }
            let iw = 1.0 / c[3];
            let sx = (c[0] * iw * 0.5 + 0.5) * self.w as f32;
            let sy = (0.5 - c[1] * iw * 0.5) * self.h as f32;
            let sz = c[2] * iw;
            if sx < 0.0 || sy < 0.0 || sx >= self.w as f32 || sy >= self.h as f32 || sz < -1.0 {
                return;
            }
            let big = force_big || (!f.cam.ortho && c[3] < 2.5);
            let (x, y) = (sx as usize, sy as usize);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)].iter().take(if big { 4 } else { 1 }) {
                let (px, py) = (x + dx, y + dy);
                if px < self.w && py < self.h {
                    let i = py * self.w + px;
                    if sz < self.depth[i] {
                        self.out[i] = col;
                        self.tex[i] = surface;
                    }
                }
            }
        }
    }
}

/// Ground with tyre tracks and footprints pressed into it.
fn tracked(f: &Frame, p: V3, (a, t): (V3, u16)) -> (V3, u16) {
    let k = f.tracks.at(p.x, p.z);
    if k < 0.08 {
        return (a, t);
    }
    let dark = a.mulv(v3(0.55, 0.59, 0.68));
    let class = if t & surf::CLASS == surf::SNOW {
        surf::TRACK
    } else {
        t & surf::CLASS
    };
    (a.lerp(dark, (k * 1.3).min(1.0)), (t & !surf::CLASS) | class)
}

fn to_rgb(c: V3) -> [u8; 3] {
    let q = |v: f32| (clamp(v, 0.0, 1.0).powf(0.92) * 255.0 + 0.5) as u8;
    [q(c.x), q(c.y), q(c.z)]
}

/// Can a sphere be seen at all? (Used to skip cars and people.)
pub fn sphere_visible(cam: &Camera, c: V3, r: f32) -> bool {
    let e = v3(r, r, r);
    box_visible(cam, c - e, c + e)
}

pub fn box_visible(cam: &Camera, min: V3, max: V3) -> bool {
    let mut out = [true; 6];
    for k in 0..8 {
        let p = v3(
            if k & 1 == 0 { min.x } else { max.x },
            if k & 2 == 0 { min.y } else { max.y },
            if k & 4 == 0 { min.z } else { max.z },
        );
        let c = cam.vp.apply(p);
        out[0] &= c[0] > c[3];
        out[1] &= c[0] < -c[3];
        out[2] &= c[1] > c[3];
        out[3] &= c[1] < -c[3];
        out[4] &= c[2] < -c[3];
        out[5] &= c[2] > c[3];
    }
    !out.iter().any(|&o| o)
}

// ----------------------------------------------------------------------
// Procedural surfaces
// ----------------------------------------------------------------------

const SNOW: V3 = v3(0.90, 0.93, 0.98);
const ASPHALT: V3 = v3(0.30, 0.31, 0.34);
const SLUSH: V3 = v3(0.55, 0.56, 0.60);
const LEAF_COLORS: [V3; 5] = [
    v3(0.90, 0.45, 0.10),
    v3(0.80, 0.22, 0.10),
    v3(0.92, 0.72, 0.18),
    v3(0.55, 0.32, 0.15),
    v3(0.85, 0.55, 0.15),
];

/// Position hash for the character variant of a ground pixel.
fn var(p: V3, scale: f32) -> u32 {
    hash2((p.x * scale).floor() as i32, (p.z * scale).floor() as i32)
}

/// Season with a small wobble so borders between districts look ragged.
pub fn season_px(world: &World, p: V3) -> Season {
    let wx = (noise2(p.x * 0.3, p.z * 0.3) - 0.5) * 7.0;
    let wz = (noise2(p.x * 0.3 + 31.0, p.z * 0.3) - 0.5) * 7.0;
    world.season_at(p.x + wx, p.z + wz)
}

fn snow_albedo(p: V3) -> V3 {
    let n = noise2(p.x * 0.35, p.z * 0.35) * 0.06 + noise2(p.x * 1.7, p.z * 1.7) * 0.03;
    let sparkle = hashf(hash2((p.x * 6.0).floor() as i32, (p.z * 6.0).floor() as i32));
    let s = if sparkle > 0.993 { 0.08 } else { 0.0 };
    SNOW * (0.93 + n) + v3(s, s, s)
}

fn snow(p: V3) -> (V3, u16) {
    (snow_albedo(p), tex(surf::SNOW, var(p, 1.5)))
}

/// Open ground: snow, grass with flowers, summer grass or fallen leaves.
fn grass(p: V3, season: Season) -> (V3, u16) {
    let n = noise2(p.x * 0.25, p.z * 0.25);
    let fine = noise2(p.x * 1.3, p.z * 1.3);
    let h = hashf(hash2((p.x * 2.0).floor() as i32, (p.z * 2.0).floor() as i32));
    let v = var(p, 1.5);
    match season {
        Season::Winter => snow(p),
        Season::Spring => {
            if h > 0.94 {
                let col = [v3(0.95, 0.95, 0.90), v3(0.98, 0.85, 0.25), v3(0.95, 0.55, 0.75)][(h * 1000.0) as usize % 3];
                return (col, tex(surf::FLOWERS, v));
            }
            (
                v3(0.36, 0.60, 0.24) * (0.82 + 0.25 * n + 0.1 * fine),
                tex(surf::GRASS, v),
            )
        }
        Season::Summer => {
            if h > 0.975 {
                return (v3(0.98, 0.85, 0.25), tex(surf::FLOWERS, v));
            }
            let dry = smoothstep(0.62, 0.8, n);
            let c = v3(0.22, 0.46, 0.15).lerp(v3(0.55, 0.54, 0.26), dry) * (0.85 + 0.2 * fine);
            (c, tex(surf::GRASS, v))
        }
        Season::Autumn => {
            if noise2(p.x * 0.7, p.z * 0.7) + fine * 0.3 > 0.62 {
                let col = LEAF_COLORS[(h * 1000.0) as usize % LEAF_COLORS.len()] * (0.8 + 0.2 * fine);
                return (col, tex(surf::LEAVES, v));
            }
            (v3(0.42, 0.44, 0.22) * (0.85 + 0.2 * n), tex(surf::GRASS, v))
        }
    }
}

fn forest_floor(p: V3, season: Season) -> (V3, u16) {
    let n = noise2(p.x * 0.4, p.z * 0.4);
    let v = var(p, 1.5);
    match season {
        Season::Winter => (snow_albedo(p) * 0.9, tex(surf::SNOW, v)),
        Season::Autumn => {
            let h = hashf(hash2((p.x * 2.0).floor() as i32, (p.z * 2.0).floor() as i32));
            let col = LEAF_COLORS[(h * 1000.0) as usize % LEAF_COLORS.len()] * (0.6 + 0.3 * n);
            (col, tex(surf::LEAVES, v))
        }
        _ => (v3(0.20, 0.32, 0.14) * (0.75 + 0.35 * n), tex(surf::GRASS, v)),
    }
}

/// Crop rows running east-west.
fn field(p: V3, season: Season) -> (V3, u16) {
    let row = fract(p.z / 0.9) < 0.5;
    let n = noise2(p.x * 0.3, p.z * 0.3);
    let v = var(p, 1.5);
    match season {
        Season::Winter => {
            // Stubble pokes through the snow along the rows.
            let stubble = row && hashf(hash2((p.x * 3.0).floor() as i32, (p.z / 0.9).floor() as i32)) > 0.75;
            let c = if stubble { v3(0.62, 0.56, 0.42) } else { snow_albedo(p) };
            (c, tex(surf::SNOW, v))
        }
        Season::Spring => {
            if row {
                (v3(0.42, 0.66, 0.25) * (0.85 + 0.2 * n), tex(surf::FIELD, v))
            } else {
                (v3(0.30, 0.21, 0.14), surf::PLAIN)
            }
        }
        Season::Summer => {
            let c = if row {
                v3(0.50, 0.64, 0.22)
            } else {
                v3(0.36, 0.48, 0.18)
            };
            (c * (0.85 + 0.2 * n), tex(surf::FIELD, v))
        }
        Season::Autumn => {
            let c = if row {
                v3(0.88, 0.72, 0.32)
            } else {
                v3(0.70, 0.55, 0.26)
            };
            (c * (0.85 + 0.2 * n), tex(surf::FIELD, v))
        }
    }
}

/// Beach: warm sand, wet and dark towards the water; snowy in winter.
fn sand(p: V3, season: Season) -> (V3, u16) {
    let n = noise2(p.x * 0.5, p.z * 0.5);
    let fine = noise2(p.x * 2.3, p.z * 2.3);
    if season == Season::Winter && n > 0.4 {
        return snow(p);
    }
    let c = v3(0.80, 0.71, 0.52) * (0.86 + 0.14 * n + 0.08 * fine);
    (c, tex(surf::SAND, var(p, 1.5)))
}

/// Waves breaking on the beach: white lines that run up the shore. `d` is the
/// distance to the sand.
fn surf_foam(p: V3, d: f32, time: f32) -> f32 {
    let wob = noise2(p.x * 0.35, p.z * 0.35) * 2.2;
    let phase = fract((d + wob) / 3.2 + time * 0.22);
    smoothstep(0.78, 0.92, phase) * (1.0 - smoothstep(0.92, 1.0, phase)) * (1.0 - smoothstep(1.5, 3.8, d))
}

/// Sea, rivers and ponds; frozen over in winter.
fn water(p: V3, season: Season, time: f32) -> (V3, u16) {
    if season == Season::Winter {
        let crack = (noise2(p.x * 0.9, p.z * 0.9) - 0.5).abs() < 0.02;
        let c = v3(0.70, 0.80, 0.90) * (0.92 + 0.1 * noise2(p.x * 0.3, p.z * 0.3));
        return (if crack { c * 0.8 } else { c }, tex(surf::ICE, var(p, 1.2)));
    }
    let ripple = noise2(p.x * 0.8 + time * 0.6, p.z * 0.8 - time * 0.4);
    let c = v3(0.09, 0.22, 0.36) + v3(0.10, 0.12, 0.12) * smoothstep(0.55, 0.9, ripple);
    let wave = hash2((p.x * 1.2 + time * 1.5).floor() as i32, (p.z * 1.5).floor() as i32);
    (c, tex(surf::WATER, wave))
}

/// Winter road: dark wheel tracks in packed snow, dashed centre line and snow
/// banks at the kerbs. `a` = metres across the road (0..8), `b` = along.
fn winter_road(p: V3, a: f32, b: f32) -> (V3, u16) {
    let lane_off = if a < 4.0 { a - 2.0 } else { a - 6.0 };
    let track = (lane_off.abs() - 0.8).abs() < 0.32;
    let n = noise2(p.x * 0.6, p.z * 0.6);
    let v = var(p, 1.5);
    if !(0.45..=7.55).contains(&a) {
        return (SNOW * 0.9, tex(surf::SNOW, v));
    }
    if (a - 4.0).abs() < 0.12 && fract(b / 6.0) < 0.5 {
        return (v3(0.82, 0.75, 0.45), surf::MARK);
    }
    if track {
        (ASPHALT * (0.85 + 0.3 * n), tex(surf::ROAD, v))
    } else {
        (SLUSH.lerp(SNOW, 0.35 + 0.35 * n), tex(surf::SNOW, v))
    }
}

/// Bare asphalt with markings; wet with puddles in spring.
fn clear_road(p: V3, a: f32, b: f32, season: Season) -> (V3, u16) {
    let n = noise2(p.x * 0.6, p.z * 0.6);
    if !(0.35..=7.65).contains(&a) {
        return (v3(0.62, 0.62, 0.63), surf::PLAIN); // kerb
    }
    if (a - 4.0).abs() < 0.12 && fract(b / 6.0) < 0.5 {
        return (v3(0.85, 0.75, 0.35), surf::MARK);
    }
    if (a - 0.6).abs() < 0.08 || (a - 7.4).abs() < 0.08 {
        return (v3(0.80, 0.80, 0.80), surf::MARK);
    }
    let mut c = v3(0.26, 0.27, 0.29) * (0.9 + 0.2 * n);
    if season == Season::Spring {
        c = c * 0.8;
        if noise2(p.x * 0.35 + 5.0, p.z * 0.35) > 0.72 {
            c = v3(0.30, 0.36, 0.45); // puddle reflecting the sky
        }
    }
    if season == Season::Autumn && hashf(hash2((p.x * 2.0).floor() as i32, (p.z * 2.0).floor() as i32)) > 0.97 {
        return (
            LEAF_COLORS[(n * 50.0) as usize % LEAF_COLORS.len()],
            tex(surf::LEAVES, var(p, 1.5)),
        );
    }
    (c, tex(surf::ROAD, var(p, 1.5)))
}

fn road(p: V3, a: f32, b: f32, season: Season) -> (V3, u16) {
    if season == Season::Winter {
        winter_road(p, a, b)
    } else {
        clear_road(p, a, b, season)
    }
}

/// Paving (sidewalks, plazas): patchy snow in winter, a few leaves in autumn.
fn paving(p: V3, base: V3, season: Season) -> (V3, u16) {
    match season {
        Season::Winter => {
            let n = noise2(p.x * 0.8, p.z * 0.8);
            if n > 0.5 {
                (base.lerp(SNOW, 0.6 + 0.3 * n), tex(surf::SNOW, var(p, 1.5)))
            } else {
                (base.lerp(SNOW, 0.2), tex(surf::PAVE, var(p, 1.0)))
            }
        }
        Season::Autumn if hashf(hash2((p.x * 2.0).floor() as i32, (p.z * 2.0).floor() as i32)) > 0.92 => {
            let k = hash2((p.x * 2.0).floor() as i32 + 7, (p.z * 2.0).floor() as i32) as usize;
            (LEAF_COLORS[k % LEAF_COLORS.len()], tex(surf::LEAVES, var(p, 1.5)))
        }
        _ => (base, tex(surf::PAVE, var(p, 1.0))),
    }
}

/// Albedo of the ground at `p` and its surface byte for the character modes.
pub fn ground_albedo(world: &World, p: V3, time: f32) -> (V3, u16) {
    let i = (p.x / TILE).floor() as i32;
    let j = (p.z / TILE).floor() as i32;
    let lx = p.x - i as f32 * TILE;
    let lz = p.z - j as f32 * TILE;
    let (sx, sz) = world.road_sub(i, j);
    let season = season_px(world, p);
    let zebra = |a: f32, l: f32| fract(a) < 0.5 && (0.6..3.4).contains(&l) && (0.5..7.5).contains(&a);
    let (base, surface) = match world.tile(i, j) {
        Tile::Ground | Tile::Building => grass(p, season),
        Tile::Forest => forest_floor(p, season),
        Tile::Field => field(p, season),
        Tile::Water => water(p, season, time),
        Tile::Sand => sand(p, season),
        Tile::RoadH => road(p, sz as f32 * TILE + lz, p.x, season),
        Tile::RoadV => road(p, sx as f32 * TILE + lx, p.z, season),
        Tile::CrossH => {
            let a = sz as f32 * TILE + lz;
            if zebra(a, lx) {
                (v3(0.88, 0.89, 0.9), surf::MARK)
            } else {
                road(p, a, p.x, season)
            }
        }
        Tile::CrossV => {
            let a = sx as f32 * TILE + lx;
            if zebra(a, lz) {
                (v3(0.88, 0.89, 0.9), surf::MARK)
            } else {
                road(p, a, p.z, season)
            }
        }
        Tile::Cross => {
            let n = noise2(p.x * 0.5, p.z * 0.5);
            if season == Season::Winter {
                let c = ASPHALT.lerp(SLUSH, 0.6 + 0.35 * n);
                (c, tex(if n > 0.55 { surf::SNOW } else { surf::ROAD }, var(p, 1.5)))
            } else {
                (v3(0.26, 0.27, 0.29) * (0.9 + 0.2 * n), tex(surf::ROAD, var(p, 1.5)))
            }
        }
        Tile::Sidewalk => {
            let joint = fract(p.x / 1.0) < 0.06 || fract(p.z / 1.0) < 0.06;
            let c = v3(0.66, 0.67, 0.70) * if joint { 0.88 } else { 1.0 };
            paving(p, c, season)
        }
        Tile::Plaza => {
            let tile = ((p.x / 2.0).floor() as i32 + (p.z / 2.0).floor() as i32) & 1;
            let c = if tile == 0 {
                v3(0.66, 0.62, 0.60)
            } else {
                v3(0.72, 0.70, 0.70)
            };
            paving(p, c, season)
        }
    };
    // Soft contact shadow along building walls.
    let mut ao: f32 = 1.0;
    let sea = world.tile(i, j) == Tile::Water && season != Season::Winter;
    let mut beach = f32::INFINITY;
    for dj in -1..=1 {
        for di in -1..=1 {
            // Distance from the point to that neighbour.
            let away = |d: i32, l: f32| match d {
                -1 => l,
                1 => TILE - l,
                _ => 0.0,
            };
            match world.tile(i + di, j + dj) {
                Tile::Building if (di, dj) != (0, 0) => {
                    let d = v2(away(di, lx), away(dj, lz)).len();
                    ao = ao.min(lerp(0.6, 1.0, smoothstep(0.0, 1.8, d)));
                }
                Tile::Sand if sea => beach = beach.min(v2(away(di, lx), away(dj, lz)).len()),
                _ => {}
            }
        }
    }
    let foam = if beach < 4.0 { surf_foam(p, beach, time) } else { 0.0 };
    let roadway = if world.tile(i, j).is_road() { surf::ROADWAY } else { 0 };
    (base.lerp(v3(0.92, 0.95, 0.97), foam) * ao, surface | roadway)
}

/// Identifies the window at point `p` on the wall of building `id` (index + 1)
/// with outward normal `n`, or `None` if `p` is on brickwork.
pub fn window_key(world: &World, p: V3, n: V3, id: u16) -> Option<u64> {
    let height = world
        .buildings
        .get((id as usize).wrapping_sub(1))
        .map_or(10.0, |b| b.height);
    if world.razed.get((id as usize).wrapping_sub(1)) == Some(&true) {
        return None;
    }
    // Floors are counted from the building's own base, not from sea level.
    let y = p.y - world.base((id as usize).wrapping_sub(1));
    let u = if n.x.abs() > 0.5 { p.z } else { p.x };
    let fy = fract(y / 3.0);
    let fu = fract(u / 2.5);
    if y >= height - 1.2 || y < 0.0 || !(0.35..0.8).contains(&fy) || !(0.22..0.78).contains(&fu) {
        return None;
    }
    let side: u64 = if n.x > 0.5 {
        1
    } else if n.x < -0.5 {
        2
    } else if n.z > 0.5 {
        3
    } else {
        4
    };
    let floor = (y / 3.0).floor() as u64;
    let col = (u / 2.5).floor() as i64 as u64 & 0xFFFF;
    Some((id as u64) << 32 | side << 28 | (floor & 0xFFF) << 16 | col)
}

/// Building facade with a grid of windows; some are lit at night.
fn wall(world: &World, env: &Env, broken: &HashSet<u64>, p: V3, n: V3, id: u16, base: V3) -> (V3, V3) {
    let Some(key) = window_key(world, p, n, id) else {
        // Banding between floors makes the facade read better from far away.
        let y = p.y - world.base((id as usize).wrapping_sub(1));
        if y < 0.0 {
            // Stone foundation on the downhill side.
            return (base.lerp(v3(0.42, 0.42, 0.44), 0.7) * 0.75, V3::ZERO);
        }
        let band = if fract(y / 3.0) < 0.08 { 0.85 } else { 1.0 };
        return (base * band, V3::ZERO);
    };
    if !broken.is_empty() && broken.contains(&key) {
        return (v3(0.03, 0.03, 0.04), V3::ZERO);
    }
    let h = hash_u32(key as u32 ^ hash_u32((key >> 32) as u32));
    let glass = v3(0.16, 0.19, 0.25);
    if hashf(h) < env.lit_windows {
        let tint = match h % 7 {
            0 => v3(0.7, 0.8, 1.0),
            1 => v3(1.0, 0.65, 0.4),
            _ => v3(1.0, 0.85, 0.55),
        };
        let k = smoothstep(0.1, 0.6, env.night) * (0.65 + 0.35 * hashf(hash_u32(h)));
        (glass, tint * k)
    } else {
        (glass, V3::ZERO)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame<'a>(world: &'a World, cam: Camera, dynamic: &'a [Tri]) -> Frame<'a> {
        Frame {
            cam,
            env: Env::at(12.0),
            world,
            chunks: &[],
            dynamic,
            xray: &[],
            lights: &[],
            spots: &[],
            snow: &[],
            points: &[],
            broken_windows: Box::leak(Box::default()),
            hidden: Box::leak(Box::default()),
            time: 0.0,
            tracks: Box::leak(Box::new(Tracks::new(v2(8.0, 8.0)))),
        }
    }

    fn wall_in_front() -> Vec<Tri> {
        let mut tris = Vec::new();
        let mut m = Mesh {
            out: &mut tris,
            mat: M_PLAIN,
            id: 0,
        };
        // Quad facing the camera (-x), 5m ahead, from far left to far right
        // and passing behind the camera to exercise near clipping.
        m.quad(
            v3(5.0, 0.0, -3.0),
            v3(5.0, 0.0, 3.0),
            v3(5.0, 3.0, 3.0),
            v3(5.0, 3.0, -3.0),
            v3(-1.0, 0.0, 0.0),
            v3(1.0, 0.0, 0.0),
        );
        m.quad(
            v3(-5.0, 0.0, 1.0),
            v3(5.0, 0.0, 1.0),
            v3(5.0, 3.0, 1.0),
            v3(-5.0, 3.0, 1.0),
            v3(0.0, 0.0, -1.0),
            v3(0.0, 1.0, 0.0),
        );
        tris
    }

    #[test]
    fn ground_shows_its_season() {
        let p = v3(13.3, 0.0, 27.9);
        let class = |t: (V3, u16)| t.1 & surf::CLASS;
        assert_eq!(class(grass(p, Season::Winter)), surf::SNOW);
        assert!([surf::GRASS, surf::FLOWERS].contains(&class(grass(p, Season::Summer))));
        assert_eq!(class(water(p, Season::Winter, 0.0)), surf::ICE);
        assert_eq!(class(water(p, Season::Summer, 0.0)), surf::WATER);
        // Snow is white, summer grass is green.
        let (snow, _) = grass(p, Season::Winter);
        assert!(snow.x > 0.8 && snow.z > 0.8);
        let (g, t) = grass(p, Season::Summer);
        if t & 15 == surf::GRASS {
            assert!(g.y > g.x && g.y > g.z);
        }
        // Winter roads have snow between the wheel tracks; others are bare.
        assert_eq!(class(road(p, 4.0 - 0.3, 1.0, Season::Winter)), surf::SNOW);
        assert_eq!(class(road(p, 4.0 - 0.3, 1.0, Season::Summer)), surf::ROAD);
    }

    #[test]
    fn perspective_draws_and_clips() {
        let world = World::generate(1, 40);
        let tris = wall_in_front();
        let mut r = Renderer::new(64, 48);
        let cam = Camera::perspective(v3(0.0, 1.5, 0.0), v3(1.0, 0.0, 0.0), 1.1, 64.0 / 48.0);
        r.render(&frame(&world, cam, &tris));
        let center = r.out[24 * 64 + 32];
        assert!(center[0] > center[2], "red wall in the middle: {center:?}");
        // Right half shows the green side wall that crosses the near plane.
        let right = r.out[24 * 64 + 60];
        assert!(right[1] > right[0], "green side wall on the right: {right:?}");
    }

    #[test]
    fn threads_give_the_same_picture_and_buildings_cast_shadows() {
        let world = World::generate(1, 40);
        let (_, chunks) = build_static(&world);
        let c = world.size_m() * 0.5;
        let cam = Camera::ortho(world.above(c, 0.0), v3(-0.6, -0.6, -0.6), 40.0, 1.5);
        let shot = |threads: usize, world: &World| {
            let mut r = Renderer::new(150, 100);
            r.threads = threads;
            r.render(&Frame {
                chunks: &chunks,
                ..frame(world, cam, &[])
            });
            r.out
        };
        let one = shot(1, &world);
        assert!(one == shot(7, &world), "threads change the picture");
        // Taking the skyline away removes all shadows: more light overall.
        let mut open = World::generate(1, 40);
        open.skyline = 0.0;
        let sum = |p: &[[u8; 3]]| p.iter().map(|c| c[0] as u64).sum::<u64>();
        assert!(sum(&shot(1, &open)) > sum(&one) * 102 / 100);
    }

    #[test]
    fn backfaces_are_culled() {
        let world = World::generate(1, 40);
        let tris = wall_in_front();
        let mut r = Renderer::new(32, 24);
        // Behind the red wall looking the same way: its back faces us.
        let cam = Camera::perspective(v3(8.0, 1.5, -2.0), v3(1.0, 0.0, 0.0), 1.1, 32.0 / 24.0);
        r.render(&frame(&world, cam, &tris));
        assert_eq!(r.mat.iter().filter(|&&m| m != M_NONE).count(), 0);
    }

    #[test]
    fn day_is_brighter_than_night() {
        let day = Env::at(12.0);
        let night = Env::at(0.0);
        assert!(day.night < 0.1 && night.night > 0.9);
        assert!(day.ambient.y > night.ambient.y * 3.0);
        assert!(night.lamps_on() && !day.lamps_on());
    }
}
