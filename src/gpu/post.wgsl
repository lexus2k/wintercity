// Bloom, tone curve and the flat interface on top.

struct Post { texel: vec2<f32>, bloom: f32, encode: f32, dim: f32, pad0: f32, pad1: f32, pad2: f32 };
@group(0) @binding(0) var<uniform> P: Post;
@group(0) @binding(1) var src: texture_2d<f32>;
@group(0) @binding(2) var glow: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;

struct VOut { @builtin(position) clip: vec4<f32>, @location(0) uv: vec2<f32> };

@vertex
fn vs(@builtin(vertex_index) i: u32) -> VOut {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return VOut(vec4(p * 2.0 - 1.0, 0.0, 1.0), vec2(p.x, 1.0 - p.y));
}

@fragment
fn fs_bright(i: VOut) -> @location(0) vec4<f32> {
    var s = vec3(0.0);
    for (var y = 0; y < 2; y++) {
        for (var x = 0; x < 2; x++) {
            let o = (vec2(f32(x), f32(y)) - 0.5) * 2.0 * P.texel;
            let c = min(textureSampleLevel(src, samp, i.uv + o, 0.0).rgb, vec3(6.0));
            s += c * smoothstep(1.25, 2.0, max(c.r, max(c.g, c.b)));
        }
    }
    return vec4(s * 0.25, 1.0);
}

fn blur(uv: vec2<f32>, d: vec2<f32>) -> vec4<f32> {
    var w = array<f32, 5>(0.13, 0.115, 0.09, 0.06, 0.035);
    var s = textureSampleLevel(src, samp, uv, 0.0).rgb * 0.14;
    for (var k = 0; k < 5; k++) {
        let o = d * (f32(k) * 2.0 + 1.5);
        s += (textureSampleLevel(src, samp, uv + o, 0.0).rgb + textureSampleLevel(src, samp, uv - o, 0.0).rgb) * w[k];
    }
    return vec4(s, 1.0);
}
@fragment
fn fs_blur_x(i: VOut) -> @location(0) vec4<f32> { return blur(i.uv, vec2(P.texel.x, 0.0)); }
@fragment
fn fs_blur_y(i: VOut) -> @location(0) vec4<f32> { return blur(i.uv, vec2(0.0, P.texel.y)); }

// The game's colours are chosen as display values, like in the terminal. A
// surface that converts from linear needs them converted back first.
fn output(c: vec3<f32>) -> vec3<f32> {
    if (P.encode < 0.5) { return c; }
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

@fragment
fn fs_final(i: VOut) -> @location(0) vec4<f32> {
    let c = textureSampleLevel(src, samp, i.uv, 0.0).rgb + textureSampleLevel(glow, samp, i.uv, 0.0).rgb * P.bloom;
    let q = i.uv - 0.5;
    return vec4(output(tone(c) * pow((1.0 - dot(q, q) * 0.25) * P.dim, 0.95)), 1.0);
}

fn tone(v: vec3<f32>) -> vec3<f32> {
    // Linear up to `a`, then a soft shoulder so snow and lamps don't clip.
    let a = 0.72;
    let c = max(v, vec3(0.0));
    let over = max(c - a, vec3(0.0));
    return pow(min(c, vec3(a)) + (1.0 - a) * (1.0 - exp(-over / (1.0 - a))), vec3(0.95));
}

struct UiOut { @builtin(position) clip: vec4<f32>, @location(0) uv: vec2<f32>, @location(1) col: vec4<f32>, @location(2) @interpolate(flat) kind: u32 };
@vertex
fn vs_ui(@location(0) pos: vec2<f32>, @location(1) uv: vec2<f32>, @location(2) col: vec4<f32>, @location(3) kind: u32) -> UiOut {
    return UiOut(vec4(pos, 0.0, 1.0), uv, col, kind);
}
// kind 0 = plain colour, 1 = a character of the font (src), 2 = picture (glow).
@fragment
fn fs_ui(i: UiOut) -> @location(0) vec4<f32> {
    let glyph = textureSampleLevel(src, samp, i.uv, 0.0).r;
    let pic = textureSampleLevel(glow, samp, i.uv, 0.0);
    var c = i.col;
    if (i.kind == 1u) { c.a *= glyph; }
    if (i.kind == 2u) { c = pic; }
    return vec4(output(c.rgb), c.a);
}
