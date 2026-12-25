// The ASCII look of the 3D window. The scene is drawn with 2 x 2 samples per
// character; `fs_pick` chooses a character and colour for every cell, and
// `fs_text` draws them with the font. Same rules as term::ascii_frame: solid
// cars and people, outlines from the geometry as lines, a sparse texture per
// surface, brightness for the rest.

struct Ascii {
    cell: vec2<f32>,       // size of a character in pixels
    ortho: f32,
    encode: f32,
    dim: f32, pad0: f32, pad1: f32, pad2: f32,
    lines: vec4<u32>,      // font index of | / \ _
    sets: array<vec4<u32>, 88>, // 16 characters for each of 22 surface classes
};
@group(0) @binding(0) var<uniform> A: Ascii;
@group(0) @binding(1) var scene: texture_2d<f32>;
@group(0) @binding(2) var depth: texture_2d<f32>;
@group(0) @binding(3) var cells: texture_2d<f32>;
@group(0) @binding(4) var font: texture_2d<f32>;
@group(0) @binding(5) var samp: sampler;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4(vec2(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0, 0.0, 1.0);
}

fn tone(v: vec3<f32>) -> vec3<f32> {
    let a = 0.72;
    let c = max(v, vec3(0.0));
    let over = max(c - a, vec3(0.0));
    return pow(min(c, vec3(a)) + (1.0 - a) * (1.0 - exp(-over / (1.0 - a))), vec3(0.95));
}

fn load(c: vec2<i32>, o: vec2<i32>) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(scene));
    return textureLoad(scene, clamp(c * 2 + o, vec2(0), size - 1), 0);
}
fn z(c: vec2<i32>) -> f32 {
    let size = vec2<i32>(textureDimensions(depth));
    return textureLoad(depth, clamp(c * 2, vec2(0), size - 1), 0).r;
}
fn class_of(c: vec2<i32>) -> u32 { return u32(load(c, vec2(0)).a) / 16u; }

// Depth is linear across a flat surface in both projections, so a second
// difference that is not zero means an outline or a crease. Only the nearer
// side of a jump counts.
fn edge(c: vec2<i32>) -> bool {
    let m = z(c);
    let bend = max(z(c + vec2(1, 0)) + z(c - vec2(1, 0)), z(c + vec2(0, 1)) + z(c - vec2(0, 1))) - 2.0 * m;
    let limit = select((1.0 - m) * 0.10, 0.0016, A.ortho > 0.5);
    if (bend > limit) { return true; }
    let k = class_of(c);
    let road = k == 7u || k == 16u;
    let right = class_of(c + vec2(1, 0)) == 7u;
    return !road && k < 18u && k != 11u && k != 17u && k != 0u && k != 8u && (right || class_of(c + vec2(0, 1)) == 7u);
}

@fragment
fn fs_pick(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let c = vec2<i32>(at.xy);
    let s = array<vec4<f32>, 4>(load(c, vec2(0, 0)), load(c, vec2(1, 0)), load(c, vec2(0, 1)), load(c, vec2(1, 1)));
    let col = tone((s[0].rgb + s[1].rgb + s[2].rgb + s[3].rgb) * 0.25);
    // Moving things win over the ground behind them.
    let tag = u32(max(max(s[0].a, s[1].a), max(s[2].a, s[3].a)));
    var sort = tag / 16u;
    var pick = tag % 16u;
    if (sort < 20u) { sort = u32(s[0].a) / 16u; pick = u32(s[0].a) % 16u; }
    sort = min(sort, 21u);
    let bright = pow(clamp(dot(col, vec3(0.2126, 0.7152, 0.0722)), 0.0, 1.0), 0.7);
    if (sort == 0u || sort == 20u) { pick = u32(bright * 15.0 + 0.5); }
    var glyph = A.sets[sort * 4u + pick / 4u][pick % 4u];
    if (bright < 0.06 && sort < 20u) { glyph = 0u; }
    if (sort < 20u && edge(c)) {
        let n = edge(c - vec2(0, 1)); let d = edge(c + vec2(0, 1));
        let l = edge(c - vec2(1, 0)); let r = edge(c + vec2(1, 0));
        let ne = edge(c + vec2(1, -1)); let sw = edge(c + vec2(-1, 1));
        let nw = edge(c + vec2(-1, -1)); let se = edge(c + vec2(1, 1));
        if (l && r && !n && !d) { glyph = A.lines.w; }
        else if (n && d) { glyph = A.lines.x; }
        else if ((ne || sw) && !(nw || se)) { glyph = A.lines.y; }
        else if ((nw || se) && !(ne || sw)) { glyph = A.lines.z; }
        else if (n || d) { glyph = A.lines.x; }
        else if (l || r) { glyph = A.lines.w; }
    }
    return vec4(col, f32(glyph) / 255.0);
}

const COLS = 16u;
const GLYPH = vec2<f32>(18.0, 36.0);

@fragment
fn fs_text(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let q = at.xy / A.cell;
    let c = min(vec2<i32>(q), vec2<i32>(textureDimensions(cells)) - 1);
    let v = textureLoad(cells, c, 0);
    let glyph = u32(v.a * 255.0 + 0.5);
    let origin = vec2(f32(glyph % COLS), f32(glyph / COLS)) * GLYPH;
    // Average the font over the pixel: small characters would sparkle.
    let step = GLYPH / A.cell;
    var ink = 0.0;
    for (var y = 0; y < 3; y++) {
        for (var x = 0; x < 3; x++) {
            let o = fract(q) * GLYPH + (vec2(f32(x), f32(y)) - 1.0) * step * 0.33;
            ink += textureSampleLevel(font, samp, (origin + clamp(o, vec2(0.5), GLYPH - 0.5)) / vec2<f32>(textureDimensions(font)), 0.0).r;
        }
    }
    ink = min(ink / 9.0 * 1.35, 1.0);
    let peak = max(max(v.r, max(v.g, v.b)), 0.08);
    let fg = mix(v.rgb, min(v.rgb / peak, vec3(1.0)), 0.75);
    let out = mix(v.rgb * 0.55, fg, ink) * A.dim;
    if (A.encode < 0.5) { return vec4(out, 1.0); }
    return vec4(select(pow((out + 0.055) / 1.055, vec3(2.4)), out / 12.92, out <= vec3(0.04045)), 1.0);
}
