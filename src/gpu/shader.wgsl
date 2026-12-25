// Scene shader of the 3D window. Surfaces are computed from the world position
// and the tile map, like in render.rs, with finer detail and anti-aliasing.

struct Light { pos: vec4<f32>, col: vec4<f32> };                     // pos.w = radius
struct Spot { pos: vec4<f32>, dir: vec4<f32>, col: vec4<f32> };      // range, cos_in, cos_out
struct Globals {
    vp: mat4x4<f32>,
    light_vp: mat4x4<f32>,
    eye: vec4<f32>,        // w: 1 = isometric
    fwd: vec4<f32>,        // w: tan(fov / 2)
    right: vec4<f32>,      // w: aspect
    up: vec4<f32>,         // w: time
    sun_dir: vec4<f32>,
    sun_col: vec4<f32>,
    moon_dir: vec4<f32>,
    moon_col: vec4<f32>,
    ambient: vec4<f32>,    // w: night
    sky_top: vec4<f32>,    // w: fog density
    sky_hor: vec4<f32>,    // w: fraction of lit windows
    misc: vec4<f32>,       // haze, storm, shadow texel (uv), shadow from the sun (1) or moon (0)
    counts: vec4<u32>,     // lights, spots, hidden buildings, lamps on
    map: vec4<f32>,        // tiles wide, tiles high, season padding, track cell size
    weather: vec4<f32>,    // drift x, drift z, box half size, 1 = inside a car
    centre: vec4<f32>,     // centre of the weather box
    lights: array<Light, 64>,
    spots: array<Spot, 10>,
    hidden: array<vec4<u32>, 16>,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var shadow_map: texture_depth_2d;
@group(0) @binding(2) var shadow_cmp: sampler_comparison;
@group(0) @binding(3) var tiles: texture_2d<u32>;
@group(0) @binding(4) var seasons: texture_2d<u32>;
@group(0) @binding(5) var tracks: texture_2d<f32>;
@group(0) @binding(6) var smooth_samp: sampler;
@group(0) @binding(7) var broken: texture_2d<u32>;

const TILE: f32 = 4.0;
// Tile numbers: `Tile as u8`.
const T_ROADH = 1u; const T_ROADV = 2u; const T_CROSS = 3u; const T_CROSSH = 4u; const T_CROSSV = 5u;
const T_WALK = 6u; const T_BUILDING = 7u; const T_PLAZA = 8u; const T_FIELD = 9u; const T_FOREST = 10u; const T_WATER = 11u; const T_SAND = 12u;
const WINTER = 0u; const SPRING = 1u; const SUMMER = 2u; const AUTUMN = 3u;
// Materials: scene.rs and models.rs.
const M_GROUND = 2u; const M_WALL = 3u; const M_ROOF = 4u; const M_EMIT = 5u; const M_LAMP = 6u; const M_XMAS = 7u;
const M_FOLIAGE = 8u; const M_SNOW = 9u; const M_GLASS = 20u; const M_PAINT = 21u;

const SNOW = vec3<f32>(0.90, 0.93, 0.98);
const ASPHALT = vec3<f32>(0.26, 0.27, 0.30);
const SLUSH = vec3<f32>(0.55, 0.56, 0.60);

// ---------------------------------------------------------------- noise

fn hash1(v: u32) -> u32 {
    var x = v;
    x ^= x >> 16u; x *= 0x7feb352du;
    x ^= x >> 15u; x *= 0x846ca68bu;
    x ^= x >> 16u;
    return x;
}
fn hash2(i: i32, j: i32) -> u32 { return hash1((u32(i) * 0x9E3779B1u) ^ hash1(u32(j) ^ 0x85ebca6bu)); }
fn hash3(i: i32, j: i32, k: i32) -> u32 { return hash1(hash2(i, j) ^ (u32(k) * 0xC2B2AE35u)); }
fn unit(h: u32) -> f32 { return f32(h >> 8u) / 16777216.0; }
fn cell(p: vec2<f32>) -> f32 { let q = vec2<i32>(floor(p)); return unit(hash2(q.x, q.y)); }
fn noise(p: vec2<f32>) -> f32 {
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = mix(unit(hash2(i.x, i.y)), unit(hash2(i.x + 1, i.y)), u.x);
    let b = mix(unit(hash2(i.x, i.y + 1)), unit(hash2(i.x + 1, i.y + 1)), u.x);
    return mix(a, b, u.y);
}

// Coverage of the band |d| < half, softened over `w`.
fn band(d: f32, half: f32, w: f32) -> f32 { return 1.0 - smoothstep(half - w * 0.5, half + w * 0.5, abs(d)); }
// Stripes: 1 in the first `duty` of every period; fades to the average when too fine to see.
fn stripes(x: f32, period: f32, duty: f32, w: f32) -> f32 {
    let t = (fract(x / period) - duty * 0.5) * period;
    let d = min(abs(t), abs(t - period));
    let sharp = 1.0 - smoothstep(-w * 0.5, w * 0.5, d - duty * period * 0.5);
    return mix(sharp, duty, clamp(w / period * 1.5 - 0.5, 0.0, 1.0));
}

// ---------------------------------------------------------------- map

fn tile_at(t: vec2<i32>) -> vec3<u32> { // kind, east half of the road, south half
    let size = vec2<i32>(i32(g.map.x), i32(g.map.y));
    let v = textureLoad(tiles, clamp(t, vec2<i32>(0), size - 1), 0).r;
    // Around the map the sea and its beaches go on; the rest is open ground.
    if ((any(t < vec2<i32>(0)) || any(t >= size)) && (v & 15u) != T_WATER && (v & 15u) != T_SAND) { return vec3<u32>(0u, 1u, 1u); }
    return vec3<u32>(v & 15u, (v >> 4u) & 1u, (v >> 5u) & 1u);
}
fn season_at(p: vec2<f32>) -> u32 {
    let t = vec2<i32>(floor(p / TILE)) + i32(g.map.z);
    return textureLoad(seasons, clamp(t, vec2<i32>(0), vec2<i32>(textureDimensions(seasons)) - 1), 0).r;
}
fn leaf_colour(h: f32) -> vec3<f32> {
    var c = array<vec3<f32>, 5>(vec3(0.86, 0.42, 0.10), vec3(0.72, 0.20, 0.09), vec3(0.88, 0.68, 0.17), vec3(0.50, 0.29, 0.14), vec3(0.80, 0.50, 0.14));
    return c[u32(h * 4.99)];
}

// ---------------------------------------------------------------- surfaces

// What the ASCII look needs to know about a pixel: surface class * 16 + a
// variant that stays with the place (numbers as in term::surf). It goes into
// the alpha channel, which the normal look ignores.
var<private> kind: f32 = 0.0;
fn set_kind(sort: u32, p: vec2<f32>, scale: f32) {
    let q = vec2<i32>(floor(p * scale));
    kind = f32(sort * 16u + (hash2(q.x, q.y) & 15u));
}
const ENTITY = 20u;
const PLAYER = 21u;

struct Surface { alb: vec3<f32>, gloss: f32, bump: vec2<f32> };

fn snow_surface(p: vec2<f32>, fine: f32) -> Surface {
    let n = noise(p * 0.35);
    let m = noise(p * 1.7);
    var s: Surface;
    s.alb = SNOW * (0.95 + 0.04 * n + 0.03 * m);
    // Soft drifts, and glitter close to the camera.
    let e = 0.25;
    s.bump = vec2(noise((p + vec2(e, 0.0)) * 0.8) - noise((p - vec2(e, 0.0)) * 0.8),
                  noise((p + vec2(0.0, e)) * 0.8) - noise((p - vec2(0.0, e)) * 0.8)) * 0.35;
    s.bump += vec2(noise(p * 9.0) - 0.5, noise(p * 9.0 + 31.0) - 0.5) * 0.12 * fine;
    s.alb += vec3(0.25) * step(0.9965, cell(p * 22.0)) * fine;
    s.gloss = 0.08;
    return s;
}
// The snow at this pixel, worked out once in `ground`. Everything that calls
// it repeatedly is copied into the shader each time, and drivers then need
// very long to compile it.
var<private> snow_here: Surface;
fn plain(c: vec3<f32>) -> Surface { return Surface(c, 0.0, vec2(0.0)); }

fn grass(p: vec2<f32>, season: u32, fine: f32) -> Surface {
    if (season == WINTER) { return snow_here; }
    let n = noise(p * 0.25);
    let m = noise(p * 1.3);
    let blade = mix(0.5, noise(p * vec2(14.0, 11.0)), fine);
    let h = cell(p * 2.2);
    let spot = length(fract(p * 2.2) - 0.5);
    var c: vec3<f32>;
    if (season == SPRING) {
        c = vec3(0.33, 0.55, 0.22) * (0.72 + 0.25 * n + 0.1 * m + 0.3 * blade);
        if (h > 0.93 && spot < 0.24) {
            c = mix(vec3(0.95, 0.95, 0.90), mix(vec3(0.98, 0.85, 0.25), vec3(0.95, 0.55, 0.75), step(0.975, h)), step(0.955, h));
        }
    } else if (season == SUMMER) {
        c = mix(vec3(0.20, 0.42, 0.13), vec3(0.52, 0.51, 0.25), smoothstep(0.62, 0.8, n)) * (0.72 + 0.2 * m + 0.35 * blade);
        if (h > 0.975 && spot < 0.2) { c = vec3(0.98, 0.85, 0.25); }
    } else {
        c = vec3(0.40, 0.41, 0.20) * (0.75 + 0.2 * n + 0.3 * blade);
        let l = cell(p * 5.0);
        if (l < noise(p * 0.7) + m * 0.3 - 0.35) { c = leaf_colour(cell(p * 5.0 + 77.0)) * (0.7 + 0.35 * blade); }
    }
    var s = plain(c);
    s.bump = vec2(noise(p * 6.0) - 0.5, noise(p * 6.0 + 17.0) - 0.5) * 0.5 * fine;
    return s;
}

fn field(p: vec2<f32>, season: u32, w: f32, fine: f32) -> Surface {
    let row = stripes(p.y, 0.9, 0.5, w);
    let n = noise(p * 0.3);
    if (season == WINTER) {
        var s = snow_here;
        let stub = step(0.72, cell(vec2(p.x * 4.0, floor(p.y / 0.9)))) * step(0.2, fract(p.x * 4.0)) * step(fract(p.x * 4.0), 0.6);
        s.alb = mix(s.alb, vec3(0.62, 0.56, 0.42), stub * row * fine);
        s.bump.y += (stripes(p.y + 0.2, 0.9, 0.5, w + 0.3) - 0.5) * 0.35 * fine;
        return s;
    }
    var a = vec3(0.40, 0.62, 0.24); var b = vec3(0.30, 0.21, 0.14);
    if (season == SUMMER) { a = vec3(0.48, 0.60, 0.21); b = vec3(0.30, 0.40, 0.15); }
    if (season == AUTUMN) { a = vec3(0.86, 0.70, 0.31); b = vec3(0.58, 0.45, 0.21); }
    let blade = mix(0.5, noise(p * vec2(13.0, 5.0)), fine);
    var s = plain(mix(b, a, row) * (0.7 + 0.2 * n + 0.4 * blade));
    s.bump.y = (stripes(p.y + 0.2, 0.9, 0.5, w + 0.3) - 0.5) * 0.5 * fine;
    return s;
}

fn water(p: vec2<f32>, season: u32, fine: f32) -> Surface {
    let t = g.up.w;
    var s: Surface;
    if (season == WINTER) {
        let crack = band(noise(p * 0.9) - 0.5, 0.012, 0.02) + band(noise(p * 0.4 + 9.0) - 0.5, 0.006, 0.01);
        let snow = smoothstep(0.5, 0.75, noise(p * 0.22 + 3.0));
        s.alb = mix(vec3(0.52, 0.66, 0.78), vec3(0.80, 0.88, 0.95), noise(p * 0.3)) + vec3(0.12) * min(crack, 1.0);
        s.alb = mix(s.alb, SNOW * 0.97, snow);
        s.gloss = 0.7 * (1.0 - snow);
        s.bump = vec2(noise(p * 0.8) - 0.5, noise(p * 0.8 + 5.0) - 0.5) * 0.1;
        return s;
    }
    let q = p * 0.9;
    let w1 = vec2(noise(q + vec2(t * 0.6, 0.0)), noise(q + vec2(7.0, t * 0.5)));
    let w2 = vec2(noise(q * 2.7 - vec2(t * 0.9, t * 0.3)), noise(q * 2.7 + vec2(3.0, -t)));
    s.alb = vec3(0.05, 0.14, 0.20);
    s.bump = (w1 - 0.5) * 0.35 + (w2 - 0.5) * 0.25 * fine;
    s.gloss = 1.0;
    return s;
}

fn beach(p: vec2<f32>, season: u32, fine: f32) -> Surface {
    let n = noise(p * 0.5);
    let grain = mix(0.5, noise(p * 19.0), fine);
    var s = plain(vec3(0.80, 0.70, 0.50) * (0.76 + 0.14 * n + 0.26 * grain));
    s.gloss = 0.02;
    // Ripples left by the wind.
    s.bump = vec2(sin(p.x * 5.0 + noise(p * 0.8) * 9.0), sin(p.y * 3.0 + noise(p * 0.8) * 7.0)) * 0.05 * fine;
    if (season == WINTER) {
        let sn = snow_here;
        let k = smoothstep(0.32, 0.55, n + (grain - 0.5) * 0.2);
        s.alb = mix(s.alb, sn.alb, k);
    }
    return s;
}

// `a` = metres across the road (0..8), `b` = along it.
fn road(p: vec2<f32>, a: f32, b: f32, season: u32, w: f32, fine: f32) -> Surface {
    let n = noise(p * 0.6);
    let grain = mix(0.5, noise(p * 17.0), fine);
    let dash = band(a - 4.0, 0.08, w) * stripes(b, 6.0, 0.5, w);
    if (season == WINTER) {
        var s = snow_here;
        let off = select(a - 6.0, a - 2.0, a < 4.0);
        let wob = (noise(vec2(b * 0.25, a)) - 0.5) * 0.35;
        let rut = band(abs(off + wob) - 0.8, 0.30, 0.22 + w);
        let packed = mix(SLUSH, SNOW, 0.35 + 0.45 * n);
        s.alb = mix(packed * (0.94 + 0.1 * grain), ASPHALT * (0.8 + 0.4 * grain), rut * (0.75 + 0.25 * n));
        s.gloss = mix(0.05, 0.35, rut);
        let edge = min(a, 8.0 - a);
        s.alb = mix(SNOW * (0.90 + 0.08 * grain), s.alb, smoothstep(0.25, 0.75, edge + (n - 0.5) * 0.4));
        s.alb = mix(s.alb, vec3(0.78, 0.70, 0.42), dash * 0.75 * smoothstep(0.35, 0.6, n + 0.2));
        return s;
    }
    var s = plain(ASPHALT * (0.75 + 0.25 * n + 0.35 * grain));
    s.gloss = 0.05;
    if (season == SPRING) {
        s.alb *= 0.75;
        let puddle = smoothstep(0.66, 0.72, noise(p * 0.35 + vec2(5.0, 0.0)));
        s.gloss = mix(0.45, 1.0, puddle);
        s.alb = mix(s.alb, vec3(0.10, 0.11, 0.13), puddle);
        s.bump = vec2(noise(p * 5.0 + g.up.w * 2.0) - 0.5, noise(p * 5.0 - g.up.w * 2.0) - 0.5) * 0.08 * puddle;
    }
    if (season == AUTUMN && cell(p * 3.0) > 0.965 && length(fract(p * 3.0) - 0.5) < 0.35) { s.alb = leaf_colour(cell(p * 3.0 + 9.0)); }
    let lines = max(band(a - 0.62, 0.06, w), band(a - 7.38, 0.06, w));
    s.alb = mix(s.alb, vec3(0.80), lines);
    s.alb = mix(s.alb, vec3(0.86, 0.76, 0.36), dash);
    let kerb = 1.0 - smoothstep(0.30, 0.30 + w, min(a, 8.0 - a));
    s.alb = mix(s.alb, vec3(0.60, 0.60, 0.61) * (0.85 + 0.3 * grain), kerb);
    return s;
}

fn paving(p: vec2<f32>, base: vec3<f32>, season: u32, fine: f32) -> Surface {
    let grain = mix(0.5, noise(p * 13.0), fine);
    var s = plain(base * (0.88 + 0.24 * grain));
    if (season == WINTER) {
        let n = noise(p * 0.8);
        let sn = snow_here;
        let k = max(smoothstep(0.38, 0.62, n + (grain - 0.5) * 0.25), 0.25);
        s.alb = mix(s.alb, sn.alb, k);
        s.bump = sn.bump * k;
    } else if (season == AUTUMN && cell(p * 3.0) > 0.92 && length(fract(p * 3.0) - 0.5) < 0.38) {
        s.alb = leaf_colour(cell(p * 3.0 + 9.0));
    } else if (season == SPRING) {
        s.gloss = 0.3;
        s.alb *= 0.9;
    }
    return s;
}

fn ground(p: vec2<f32>, w: f32) -> Surface {
    let t = vec2<i32>(floor(p / TILE));
    let l = p - vec2<f32>(t) * TILE;
    let k = tile_at(t);
    let fine = clamp(1.3 - w * 9.0, 0.0, 1.0);
    // Ragged borders between districts.
    let season = season_at(p + vec2(noise(p * 0.3) - 0.5, noise(vec2(p.x * 0.3 + 31.0, p.y * 0.3)) - 0.5) * 7.0);
    let ah = f32(k.z) * TILE + l.y;
    let av = f32(k.y) * TILE + l.x;
    if (season == WINTER) { snow_here = snow_surface(p, fine); }
    var s: Surface;
    let on_road = k.x >= T_ROADH && k.x <= T_CROSSV;
    let east = k.x == T_ROADH || k.x == T_CROSSH;
    if (on_road) {
        // Crossings: no centre line (3.5), intersections: no kerbs (2.0).
        let a = select(select(av, ah, east), 2.0, k.x == T_CROSS);
        s = road(p, a, select(3.5, select(p.y, p.x, east), k.x == T_ROADH || k.x == T_ROADV), season, w, fine);
    } else if (k.x != T_WATER && k.x != T_FIELD && k.x != T_SAND && k.x != T_WALK && k.x != T_PLAZA) {
        s = grass(p, season, fine);
    }
    switch (k.x) {
        case T_CROSSH, T_CROSSV: {
            let a = select(av, ah, east);
            let along = select(l.y, l.x, east);
            let z = stripes(a, 1.0, 0.5, w) * band(along - 2.0, 1.4, w) * band(a - 4.0, 3.5, w);
            s.alb = mix(s.alb, vec3(0.88, 0.89, 0.90), z * select(1.0, 0.8, season == WINTER));
        }
        case T_CROSS: {
            if (season == WINTER) { s.alb = mix(ASPHALT, SLUSH, 0.45 + 0.5 * noise(p * 0.5)) * (0.9 + 0.2 * noise(p * 4.0)); s.gloss = 0.15; }
        }
        case T_WALK, T_PLAZA: {
            let plaza = k.x == T_PLAZA;
            let size = select(1.0, 2.0, plaza);
            let duty = select(0.94, 0.97, plaza);
            let joint = max(1.0 - stripes(p.x + 0.03, size, duty, w), 1.0 - stripes(p.y + 0.03, size, duty, w));
            let q = vec2<i32>(floor(p / 2.0));
            let slab = vec3(0.62, 0.63, 0.66) * (0.94 + 0.1 * cell(p));
            let check = select(vec3(0.68, 0.66, 0.66), vec3(0.60, 0.55, 0.53), ((q.x + q.y) & 1) == 0);
            s = paving(p, select(slab, check, plaza) * (1.0 - 0.3 * joint), season, fine);
        }
        case T_FIELD: { s = field(p, season, w, fine); }
        case T_FOREST: {
            if (season == AUTUMN) { s.alb = leaf_colour(cell(p * 5.0)) * (0.5 + 0.35 * noise(p * 0.4)); }
            else if (season != WINTER) { s.alb = vec3(0.17, 0.26, 0.11) * (0.6 + 0.4 * noise(p * 0.4) + 0.4 * noise(p * 6.0)); }
        }
        case T_WATER: { s = water(p, season, fine); }
        case T_SAND: { s = beach(p, season, fine); }
        default: {}
    }
    var sort = 1u; // snow
    if (k.x == T_WATER) { sort = select(5u, 6u, season == WINTER); }
    else if (k.x >= T_ROADH && k.x <= T_CROSSV) { sort = select(7u, 16u, dot(s.alb, vec3(1.0)) > 1.9 && season != WINTER); }
    else if (k.x == T_WALK || k.x == T_PLAZA) { sort = 10u; }
    else if (k.x == T_SAND) { sort = 18u; }
    else if (season == AUTUMN && k.x != T_FIELD) { sort = 3u; }
    else if (season != WINTER) { sort = select(2u, 4u, k.x == T_FIELD); }
    set_kind(sort, p, 1.5);
    // Darker banks where land meets water, and contact shade along walls.
    var ao = 1.0;
    // Distance to the nearest beach, other bank, water and building, looking
    // at all eight neighbours so shores are round at the corners.
    var to = vec4<f32>(9.0);
    for (var i = 0; i < 9; i++) {
        let o = vec2<i32>(i % 3 - 1, i / 3 - 1);
        if (i == 4) { continue; }
        let n = tile_at(t + o).x;
        let d = length(select(select(vec2(0.0), l, o < vec2(0)), TILE - l, o > vec2(0)));
        if (n == T_SAND) { to.x = min(to.x, d); }
        else if (n == T_WATER) { to.z = min(to.z, d); }
        else { to.y = min(to.y, d); }
        if (n == T_BUILDING) { to.w = min(to.w, d); }
    }
    ao = mix(0.55, 1.0, smoothstep(0.0, 1.8, to.w));
    let cold = season == WINTER;
    if (k.x == T_WATER) {
        let wob = noise(p * 0.35);
        if (to.x < 4.0) {
            if (!cold) {
                // Shallow water, and waves that run up the beach.
                let near = 1.0 - smoothstep(0.5, 3.9, to.x);
                s.alb = mix(s.alb, vec3(0.16, 0.42, 0.44), near * 0.8);
                let ph = fract((to.x + wob * 2.2) / 3.2 + g.up.w * 0.22);
                let lace = smoothstep(0.25, 0.6, noise(p * 3.5 + g.up.w * 0.3));
                let foam = smoothstep(0.60, 0.93, ph) * (1.0 - smoothstep(0.93, 1.0, ph)) * near * (0.45 + 0.55 * lace);
                s.alb = mix(s.alb, vec3(0.93, 0.96, 0.98), foam);
                s.gloss *= 1.0 - foam;
            }
            let wash = 1.0 - smoothstep(0.0, 0.35 + 0.25 * sin(g.up.w * 1.3 + wob * 9.0), to.x);
            s.alb = mix(s.alb, select(vec3(0.52, 0.44, 0.31), SNOW * 0.9, cold), wash);
            s.gloss = mix(s.gloss, 0.45, wash);
        }
        let shore = 1.0 - smoothstep(0.1, 0.8, to.y + (wob - 0.5) * 0.8);
        s.alb = mix(s.alb, select(vec3(0.33, 0.29, 0.21), SNOW * 0.9, cold), shore);
        s.gloss *= 1.0 - shore;
    }
    if (k.x == T_SAND) {
        // Wet sand at the water's edge.
        let wetness = 1.0 - smoothstep(0.2, 2.4, to.z);
        s.alb *= mix(1.0, 0.68, wetness);
        s.gloss = max(s.gloss, 0.45 * wetness);
    }
    s.alb *= ao;
    // Tyre tracks and footprints.
    if (k.x != T_WATER) {
        let size = vec2<f32>(textureDimensions(tracks));
        let uv = p / (g.map.w * size);
        if (all(uv > vec2(0.0)) && all(uv < vec2(1.0))) {
            let e = vec2(1.0) / size;
            let tr = textureSampleLevel(tracks, smooth_samp, uv, 0.0).r;
            if (tr > 0.004) {
                let dx = textureSampleLevel(tracks, smooth_samp, uv + vec2(e.x, 0.0), 0.0).r - textureSampleLevel(tracks, smooth_samp, uv - vec2(e.x, 0.0), 0.0).r;
                let dy = textureSampleLevel(tracks, smooth_samp, uv + vec2(0.0, e.y), 0.0).r - textureSampleLevel(tracks, smooth_samp, uv - vec2(0.0, e.y), 0.0).r;
                let depth = smoothstep(0.05, 0.6, tr);
                if (tr > 0.25 && season == WINTER) { set_kind(17u, p, 1.5); }
                let tint = select(vec3(0.62, 0.55, 0.45), vec3(0.66, 0.71, 0.80), season == WINTER);
                s.alb *= mix(vec3(1.0), tint, depth * min(tr * 1.6, 1.0));
                s.bump += vec2(dx, dy) * 0.9;
            }
        }
    }
    return s;
}

// ---------------------------------------------------------------- sky

fn sky(dir: vec3<f32>, bodies: bool) -> vec3<f32> {
    let up = max(dir.y, 0.0);
    let night = g.ambient.w;
    var c = mix(g.sky_hor.rgb, g.sky_top.rgb, pow(up, 0.6));
    let s = dot(dir, g.sun_dir.xyz);
    let sun_up = smoothstep(-0.12, 0.02, g.sun_dir.y);
    c += g.sun_col.rgb * (pow(max(s, 0.0), 8.0) * 0.18 + pow(max(s, 0.0), 90.0) * 0.45) * sun_up;
    if (!bodies) { return c; }
    let clear = 1.0 - g.misc.y;
    if (night > 0.3) {
        let q = dir * 190.0;
        let c3 = vec3<i32>(floor(q));
        let h = unit(hash3(c3.x, c3.y, c3.z));
        let d = length(fract(q) - 0.5);
        c += vec3(0.9, 0.95, 1.1) * step(0.994, h) * smoothstep(0.42, 0.05, d) * (h - 0.99) * 110.0 * smoothstep(0.3, 0.9, night) * smoothstep(0.02, 0.2, dir.y) * clear;
        let m = dot(dir, g.moon_dir.xyz);
        c += vec3(0.95, 0.96, 0.90) * (smoothstep(0.99935, 0.9995, m) * 1.2 + pow(max(m, 0.0), 600.0) * 0.25) * clear;
    }
    // Slow clouds on a flat layer.
    if (dir.y > 0.015) {
        let p = dir.xz / (dir.y + 0.12) * 1.3 + vec2(g.up.w * 0.006, 0.0);
        let n = noise(p) * 0.5 + noise(p * 2.1 + 7.0) * 0.27 + noise(p * 4.3 + 3.0) * 0.15 + noise(p * 9.0) * 0.08;
        let k = smoothstep(0.52, 0.78, n) * smoothstep(0.015, 0.2, dir.y);
        let lit = mix(g.sky_hor.rgb * 1.08, vec3(1.0, 0.99, 0.97), 0.55 * (1.0 - night)) + g.sun_col.rgb * 0.18 * pow(max(s, 0.0), 3.0);
        c = mix(c, lit, k * 0.75);
    }
    c += vec3(6.0, 5.2, 4.0) * smoothstep(0.99925, 0.9995, s) * sun_up * clear;
    return c;
}

// ---------------------------------------------------------------- light

fn shadow(p: vec3<f32>, n: vec3<f32>, ndl: f32) -> f32 {
    let q = g.light_vp * vec4(p + n * (0.05 + 0.10 * (1.0 - ndl)), 1.0);
    let uv = vec2(q.x * 0.5 + 0.5, 0.5 - q.y * 0.5);
    let edge = max(abs(q.x), abs(q.y));
    if (edge > 0.99 || q.z > 1.0) { return 1.0; }
    var s = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            s += textureSampleCompareLevel(shadow_map, shadow_cmp, uv + vec2(f32(x), f32(y)) * g.misc.z * 1.3, q.z - 0.0002);
        }
    }
    return mix(s / 9.0, 1.0, smoothstep(0.85, 0.99, edge));
}

fn light(p: vec3<f32>, n: vec3<f32>, v: vec3<f32>, alb: vec3<f32>, gloss: f32) -> vec3<f32> {
    let power = mix(12.0, 220.0, gloss);
    let sky_part = 0.5 + 0.5 * n.y;
    // Light from above is the sky's; from below, a little bounces off the ground.
    var diff = g.ambient.rgb * mix(0.62, 1.0, sky_part);
    var spec = vec3(0.0);
    let sun = max(dot(n, g.sun_dir.xyz), 0.0);
    let moon = max(dot(n, g.moon_dir.xyz), 0.0);
    let by_sun = g.misc.w > 0.5;
    let sh = shadow(p, n, select(moon, sun, by_sun));
    let sun_c = g.sun_col.rgb * select(1.0, sh, by_sun);
    let moon_c = g.moon_col.rgb * select(sh, 1.0, by_sun);
    diff += sun_c * sun * 1.25 + moon_c * moon * 1.3;
    if (gloss > 0.0) {
        let h = normalize(g.sun_dir.xyz + v);
        spec += sun_c * pow(max(dot(n, h), 0.0), power) * gloss * 3.0 * step(0.0, sun);
    }
    for (var i = 0u; i < g.counts.x; i++) {
        let l = g.lights[i];
        let d = l.pos.xyz - p;
        let d2 = dot(d, d);
        let r2 = l.pos.w * l.pos.w;
        if (d2 >= r2) { continue; }
        let dir = d / max(sqrt(d2), 1e-3);
        let att = (1.0 - d2 / r2) * (1.0 - d2 / r2);
        diff += l.col.rgb * att * max(dot(n, dir), 0.0);
        if (gloss > 0.2) { spec += l.col.rgb * att * pow(max(dot(n, normalize(dir + v)), 0.0), power * 0.6) * gloss * 1.5; }
    }
    for (var i = 0u; i < g.counts.y; i++) {
        let l = g.spots[i];
        let d = l.pos.xyz - p;
        let dist = length(d);
        if (dist >= l.pos.w) { continue; }
        let dir = d / max(dist, 1e-3);
        let cone = smoothstep(l.col.w, l.dir.w, -dot(dir, l.dir.xyz));
        let att = (1.0 - dist / l.pos.w) * (1.0 - dist / l.pos.w) * cone;
        diff += l.col.rgb * att * max(dot(n, dir), 0.0);
        if (gloss > 0.2) { spec += l.col.rgb * att * pow(max(dot(n, normalize(dir + v)), 0.0), power * 0.6) * gloss; }
    }
    return alb * diff + spec;
}

fn finish(col: vec3<f32>, p: vec3<f32>) -> vec4<f32> {
    if (g.eye.w > 0.5) { return vec4(mix(col, g.sky_hor.rgb, g.misc.x), kind); }
    let d = p - g.eye.xyz;
    let dist = length(d);
    let k = exp(-dist * g.sky_top.w);
    let fog = sky(normalize(vec3(d.x, 0.02 * dist, d.z)), false);
    return vec4(mix(fog, col, k), kind);
}

// ---------------------------------------------------------------- walls

fn is_broken(key: vec2<u32>) -> bool {
    let size = textureDimensions(broken);
    var at = hash1(key.x ^ hash1(key.y));
    for (var i = 0; i < 24; i++) {
        let k = at % (size.x * size.y);
        let v = textureLoad(broken, vec2(k % size.x, k / size.x), 0).rg;
        if (v.y == 0u) { return false; }
        if (all(v == key)) { return true; }
        at = k + 1u;
    }
    return false;
}

// What a pixel is made of. Light and reflections are added in one place.
struct Material {
    alb: vec3<f32>,
    gloss: f32,
    glow: vec3<f32>,   // light of its own
    mirror: f32,       // how much of the sky it reflects
};
fn matt(alb: vec3<f32>) -> Material { return Material(alb, 0.0, vec3(0.0), 0.0); }

// Facade: brickwork with a grid of windows (same layout as render::window_key).
fn wall(p: vec3<f32>, n: vec3<f32>, v: vec3<f32>, id: u32, floor0: f32, height: f32, base: vec3<f32>, w: f32) -> Material {
    let y = p.y - floor0;  // above the ground floor
    let side_x = abs(n.x) > 0.5;
    let u = select(p.x, p.z, side_x);
    if (y < 0.0) {
        // Stone foundation on the downhill side.
        let b = vec2(u + floor(y * 2.0) * 0.5, y * 2.0);
        let gap = max(1.0 - stripes(b.x, 1.0, 0.94, w), 1.0 - stripes(b.y, 1.0, 0.90, w * 2.0));
        return matt(mix(base, vec3(0.42, 0.42, 0.44), 0.7) * (0.62 + 0.2 * cell(b)) * (1.0 - 0.35 * gap));
    }
    let f = vec2(fract(u / 2.5), fract(y / 3.0));
    let near = clamp(1.2 - w * 12.0, 0.0, 1.0);
    let brick = vec2(u * 2.0 + floor(y * 4.0) * 0.5, y * 4.0);
    let mortar = max(1.0 - stripes(brick.x, 1.0, 0.92, w * 2.0), 1.0 - stripes(brick.y, 1.0, 0.86, w * 4.0));
    var alb = base * (1.0 - 0.14 * mortar * near) * (0.95 + 0.1 * mix(0.5, cell(brick), near));
    alb *= 1.0 - 0.13 * band(f.y - 0.04, 0.04, w / 3.0);
    alb *= mix(0.72, 1.0, smoothstep(0.0, 2.2, y)); // grime and shade near the street
    // Distance inside the window opening, in metres (negative = outside).
    let half = vec2(0.70, 0.675);
    let c = (f - vec2(0.5, 0.575)) * vec2(2.5, 3.0);
    let inside = min(half.x - abs(c.x), half.y - abs(c.y));
    if (y >= height - 1.2 || inside < -0.14) { return matt(alb); }
    let frame = vec3(0.80, 0.80, 0.78);
    let sill = c.y < -half.y + 0.02 && inside < 0.02;
    if (inside < 0.0) { return matt(mix(alb, frame, select(0.55, 0.95, sill))); }
    var side = 4u;
    if (n.x > 0.5) { side = 1u; } else if (n.x < -0.5) { side = 2u; } else if (n.z > 0.5) { side = 3u; }
    let key = vec2((side << 28u) | ((u32(floor(y / 3.0)) & 0xFFFu) << 16u) | (u32(i32(floor(u / 2.5))) & 0xFFFFu), id);
    let bars = max(1.0 - smoothstep(0.05, 0.05 + w, inside), max(band(c.x, 0.03, w), band(c.y - 0.2, 0.025, w)));
    if (g.counts.w > 1u && is_broken(key)) {
        // A dark hole with shards left in the frame.
        let shard = step(inside, 0.22 * cell(vec2(atan2(c.y, c.x) * 3.0, 1.0) + f32(id)));
        return Material(mix(vec3(0.02), vec3(0.35, 0.42, 0.48), shard * 0.6), shard * 0.5, vec3(0.0), 0.0);
    }
    let h = hash1(key.x ^ hash1(key.y));
    // Glass mirrors the sky and the houses across the street.
    let mirror = 0.12 + 0.6 * pow(1.0 - max(dot(n, v), 0.0), 3.0);
    var glow = vec3(0.0);
    if (unit(h) < g.sky_hor.w) {
        var tint = vec3(1.0, 0.80, 0.48);
        if (h % 7u == 0u) { tint = vec3(0.65, 0.78, 1.0); } else if (h % 7u == 1u) { tint = vec3(1.0, 0.60, 0.35); }
        let on = smoothstep(0.1, 0.6, g.ambient.w) * (0.65 + 0.35 * unit(hash1(h)));
        // Curtains at the sides, brighter towards the lamp on the ceiling.
        let curtain = smoothstep(0.35, 0.6, abs(c.x)) * step(0.4, unit(hash1(h + 5u)));
        glow = tint * on * (0.75 + 0.45 * (c.y + 0.6)) * (1.0 - 0.45 * curtain);
    }
    return Material(mix(vec3(0.05, 0.06, 0.08), frame, bars), 0.6 * (1.0 - bars), glow * (1.0 - bars), mirror * (1.0 - bars));
}

// ---------------------------------------------------------------- entry points

struct VIn {
    @location(0) pos: vec3<f32>,
    @location(1) nrm: vec4<f32>,
    @location(2) col: vec4<f32>,
    @location(3) info: u32,
    @location(4) aux: f32,
};
struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) pos: vec3<f32>,
    @location(1) nrm: vec3<f32>,
    @location(2) col: vec3<f32>,
    @location(3) @interpolate(flat) info: u32,
    @location(4) @interpolate(flat) aux: f32,
    @location(5) @interpolate(flat) top: f32,  // walls: height of the building
};

fn is_hidden(id: u32) -> bool {
    for (var i = 0u; i < g.counts.z; i++) {
        if (g.hidden[i / 4u][i % 4u] == id) { return true; }
    }
    return false;
}

@vertex
fn vs_static(v: VIn) -> VOut {
    var o: VOut;
    o.clip = g.vp * vec4(v.pos, 1.0);
    let id = v.info >> 8u;
    if (id != 0u && g.counts.z > 0u && is_hidden(id)) { o.clip = vec4(2.0, 2.0, 2.0, 1.0); }
    o.pos = v.pos; o.nrm = v.nrm.xyz; o.col = v.col.rgb; o.info = v.info; o.aux = v.aux; o.top = v.col.a * 255.0;
    return o;
}
@vertex
fn vs_dynamic(v: VIn) -> VOut {
    var o: VOut;
    o.clip = g.vp * vec4(v.pos, 1.0);
    o.pos = v.pos; o.nrm = v.nrm.xyz; o.col = v.col.rgb; o.info = v.info; o.aux = v.aux; o.top = v.col.a * 255.0;
    return o;
}
@vertex
fn vs_shadow(@location(0) pos: vec3<f32>) -> @builtin(position) vec4<f32> { return g.light_vp * vec4(pos, 1.0); }

// Cars and people: a shared mesh, placed and coloured per instance.
struct Inst {
    @location(5) pos: vec3<f32>, @location(6) f: vec3<f32>, @location(7) u: vec3<f32>,
    @location(8) a: vec4<f32>, @location(9) b: vec4<f32>,
};
fn turn(p: vec3<f32>, f: vec3<f32>, u: vec3<f32>) -> vec3<f32> { return f * p.x + u * p.y + cross(f, u) * p.z; }

@vertex
fn vs_inst(v: VIn, i: Inst) -> VOut {
    var o: VOut;
    o.pos = turn(v.pos, i.f, i.u) + i.pos;
    o.clip = g.vp * vec4(o.pos, 1.0);
    o.nrm = turn(v.nrm.xyz, i.f, i.u);
    let slot = u32(v.col.a * 255.0 + 0.5);
    o.col = v.col.rgb;
    if (slot == 1u) { o.col *= i.a.rgb; }
    if (slot == 2u) { o.col *= i.b.rgb; }
    // Bit 30 marks things that move; the player's instance has a.a = 1.
    o.info = v.info | 0x40000000u | select(0u, 0x80000000u, i.a.a > 0.5);
    o.aux = v.aux;
    return o;
}
@vertex
fn vs_shadow_inst(@location(0) pos: vec3<f32>, @location(5) at: vec3<f32>, @location(6) f: vec3<f32>, @location(7) u: vec3<f32>) -> @builtin(position) vec4<f32> {
    return g.light_vp * vec4(turn(pos, f, u) + at, 1.0);
}

@fragment
fn fs_main(i: VOut) -> @location(0) vec4<f32> {
    let w = max(length(vec2(dpdx(i.pos.x), dpdy(i.pos.x))), length(vec2(dpdx(i.pos.z), dpdy(i.pos.z))));
    let wy = max(w, length(vec2(dpdx(i.pos.y), dpdy(i.pos.y))));
    let p = i.pos;
    var n = normalize(i.nrm);
    let v = select(normalize(g.eye.xyz - p), -g.fwd.xyz, g.eye.w > 0.5);
    let night = g.ambient.w;
    var m = matt(i.col);
    let facing = 1.0 - max(dot(n, v), 0.0);
    switch (i.info & 255u) {
        case M_GROUND: {
            let s = ground(p.xz, w);
            n = normalize(n + vec3(-s.bump.x, 0.0, -s.bump.y));
            m.alb = s.alb;
            m.gloss = s.gloss;
            if (s.gloss > 0.25) {
                let fres = 0.04 + 0.96 * pow(1.0 - max(dot(n, v), 0.0), 5.0);
                m.mirror = (fres + 0.10 * s.gloss) * s.gloss;
            }
        }
        case M_WALL: { m = wall(p, n, v, i.info >> 8u, i.aux, i.top, i.col, wy); }
        case M_ROOF: {
            let t = stripes(p.y + (p.x + p.z) * 0.02, 0.35, 0.85, wy);
            m.alb *= (0.75 + 0.25 * t) * (0.92 + 0.16 * noise(p.xz * 1.5));
            m.gloss = 0.05;
        }
        case M_EMIT: { m.glow = i.col * 2.2; m.alb = vec3(0.0); }
        case M_LAMP: {
            if ((g.counts.w & 1u) == 1u) { m.glow = i.col * 3.2; m.alb = vec3(0.0); }
            else { m.alb = vec3(0.7); m.gloss = 0.4; }
        }
        case M_XMAS: {
            let q = vec3<i32>(floor(p * 2.0));
            let tw = unit(hash3(q.x, q.y + q.z * 31, i32(g.up.w * 1.5)));
            m.glow = i.col * mix(0.8, 2.8, night) * select(1.0, 0.3, tw < 0.25);
            m.alb = i.col * 0.3;
            m.gloss = 0.5;
        }
        case M_FOLIAGE: {
            let leaf = noise(vec2(p.x + p.y * 0.7, p.z - p.y * 0.6) * 5.0);
            set_kind(8u, vec2(p.x + p.y, p.z - p.y), 2.0);
            m.alb *= mix(1.0, 0.72 + 0.56 * leaf, clamp(1.4 - wy * 9.0, 0.0, 1.0));
            // Light shining through the leaves.
            m.glow = i.col * g.sun_col.rgb * max(dot(-n, g.sun_dir.xyz), 0.0) * 0.2;
        }
        case M_SNOW: { set_kind(1u, p.xz, 1.5); m.alb *= 0.96 + 0.06 * noise(p.xz * 2.0); m.gloss = 0.06; }
        case M_GLASS: { m.gloss = 0.9; m.mirror = 0.05 + 0.6 * pow(facing, 4.0); }
        case M_PAINT: { m.gloss = 0.55; m.mirror = 0.03 + 0.36 * pow(facing, 4.0); }
        default: {}
    }
    var c = light(p, n, v, m.alb, m.gloss) + m.glow;
    if (m.mirror > 0.0) {
        // The sky above the horizon, dark street or water below it.
        var r = reflect(-v, n);
        if ((i.info & 255u) == M_GROUND) { r.y = abs(r.y); }
        c += mix(g.ambient.rgb * 0.32, sky(r, false), smoothstep(-0.08, 0.2, r.y)) * m.mirror;
    }
    if ((i.info & 0x40000000u) != 0u) { kind = f32(select(ENTITY, PLAYER, (i.info & 0x80000000u) != 0u) * 16u); }
    return finish(c, p);
}

// The part of the player hidden behind something (isometric view).
@fragment
fn fs_xray(i: VOut) -> @location(0) vec4<f32> { return vec4(1.0, 0.62, 0.2, 0.5); }

// Soft contact shade; the normal holds the position inside the patch.
@fragment
fn fs_contact(i: VOut) -> @location(0) vec4<f32> {
    let q = i.nrm.xy;
    let d = pow(pow(abs(q.x), 3.0) + pow(abs(q.y), 3.0), 1.0 / 3.0);
    return vec4(0.0, 0.0, 0.0, i.aux * (1.0 - smoothstep(0.35, 1.0, d)));
}

struct SkyOut { @builtin(position) clip: vec4<f32>, @location(0) ndc: vec2<f32> };
@vertex
fn vs_sky(@builtin(vertex_index) i: u32) -> SkyOut {
    let p = vec2(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0;
    return SkyOut(vec4(p, 1.0, 1.0), p);
}
@fragment
fn fs_sky(i: SkyOut) -> @location(0) vec4<f32> {
    if (g.eye.w > 0.5) { return vec4(g.sky_hor.rgb * 0.8, 176.0); }
    let dir = normalize(g.fwd.xyz + g.right.xyz * i.ndc.x * g.fwd.w * g.right.w + g.up.xyz * i.ndc.y * g.fwd.w);
    let k = clamp(1.0 - g.misc.y * 0.9, 0.0, 1.0);
    return vec4(mix(g.sky_hor.rgb, sky(dir, true), k), 176.0);
}

struct POut { @builtin(position) clip: vec4<f32>, @location(0) uv: vec2<f32>, @location(1) col: vec4<f32> };

fn corner(i: u32) -> vec2<f32> {
    var q = array<vec2<f32>, 6>(vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, 1.0));
    return q[i];
}

// Sparks, smoke, snowballs: billboards from the game's particles.
@vertex
fn vs_point(@builtin(vertex_index) i: u32, @location(0) pos: vec3<f32>, @location(1) size: f32, @location(2) col: vec4<f32>) -> POut {
    let q = corner(i);
    var o: POut;
    o.clip = g.vp * vec4(pos + (g.right.xyz * q.x + g.up.xyz * q.y) * size, 1.0);
    o.uv = q;
    // The colour's alpha is 1 for things that glow by themselves.
    let lit = (g.ambient.rgb + g.sun_col.rgb * 0.4) * 1.1;
    o.col = vec4(col.rgb * mix(lit, vec3(2.5), col.a), 1.0);
    return o;
}

// Snow, rain and leaves: a box of particles around the camera that wraps
// around, computed from the instance number and the time alone.
@vertex
fn vs_weather(@builtin(vertex_index) i: u32, @builtin(instance_index) n: u32) -> POut {
    let r = vec4(unit(hash1(n * 4u + 1u)), unit(hash1(n * 4u + 2u)), unit(hash1(n * 4u + 3u)), unit(hash1(n * 4u + 4u)));
    let t = g.up.w;
    let half = g.weather.z;
    let tall = 26.0;
    var o: POut;
    o.clip = vec4(2.0, 2.0, 2.0, 1.0);
    let sway = vec2(sin(t * 0.9 + r.x * 60.0), cos(t * 0.7 + r.y * 60.0));
    var q = r.xy * 2.0 * half + g.weather.xy * (0.8 + 0.4 * r.w) + sway * 0.35;
    q = g.centre.xz + (fract((q - g.centre.xz) / (2.0 * half)) * 2.0 - 1.0) * half;
    let season = season_at(q);
    if (season == SUMMER) { return o; }
    var fall = 1.0 + 0.8 * r.w + g.misc.y * 2.5;
    if (season == SPRING) { fall = 10.0 + 3.0 * r.w; }
    if (season == AUTUMN) { fall = 0.7 + 0.5 * r.w; if (r.z > 0.09) { return o; } }
    let y = fract(r.z * 97.0 + r.x - t * fall / tall) * tall;
    let p = vec3(q.x, y + g.centre.y - 7.0, q.y);
    if (distance(p, g.eye.xyz) < select(0.7, 2.2, g.weather.w > 0.5)) { return o; }
    let c = corner(i);
    let lit = clamp(g.ambient.rgb * 1.1 + vec3(0.30), vec3(0.0), vec3(1.0));
    var size = 0.028 + 0.028 * r.w;
    if (g.eye.w > 0.5) { size = 0.07 + 0.05 * r.w; }
    var up = g.up.xyz;
    var side = g.right.xyz * size;
    var col = vec4(0.97, 0.98, 1.0, 0.9);
    if (season == SPRING) { up = vec3(-0.06, 1.0, 0.0) * 0.38; side *= 0.28; col = vec4(0.70, 0.76, 0.88, 0.45); }
    else if (season == AUTUMN) {
        size *= select(1.9, 1.6, g.eye.w > 0.5);
        let a = t * (1.0 + 2.0 * r.w) + r.x * 50.0;
        side = (g.right.xyz * cos(a) + g.up.xyz * sin(a)) * size;
        up = (g.up.xyz * cos(a) - g.right.xyz * sin(a)) * size * sin(t * 2.0 + r.y * 40.0);
        col = vec4(leaf_colour(r.w), 1.0);
    } else { up *= size; }
    o.clip = g.vp * vec4(p + side * c.x + up * c.y, 1.0);
    o.uv = c;
    o.col = vec4(col.rgb * lit, col.a);
    return o;
}

@fragment
fn fs_point(i: POut) -> @location(0) vec4<f32> {
    return vec4(i.col.rgb, i.col.a * (1.0 - smoothstep(0.55, 1.0, length(i.uv))));
}
