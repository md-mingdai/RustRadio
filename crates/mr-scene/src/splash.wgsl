// Port of public/js/modules/10-shell/03-splash.js (WebGL1 GLSL -> WGSL).
// The composition, timings and colour constants are kept identical so the
// splash can be compared frame-by-frame with the original.

struct Globals {
    resolution: vec2<f32>,
    time: f32,
    _pad: f32,
};

@group(0) @binding(0) var<uniform> g: Globals;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    var p = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 3.0, -1.0),
        vec2<f32>(-1.0,  3.0),
    );
    let xy = p[vi];
    var out: VsOut;
    out.pos = vec4<f32>(xy, 0.0, 1.0);
    // Same vUv convention as the WebGL splash: y = 0 at the bottom.
    out.uv = xy * 0.5 + vec2<f32>(0.5, 0.5);
    return out;
}

fn sq(x: f32) -> f32 {
    return x * x;
}

fn saturate(v: f32) -> f32 {
    return clamp(v, 0.0, 1.0);
}

fn ease(v: f32) -> f32 {
    let t = saturate(v);
    return t * t * (3.0 - 2.0 * t);
}

// Works for reversed edges (edge0 > edge1), which WGSL's smoothstep leaves
// undefined but the original GLSL relies on for the vignette.
fn sstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = clamp((x - edge0) / (edge1 - edge0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn rot(a: f32) -> mat2x2<f32> {
    let c = cos(a);
    let s = sin(a);
    return mat2x2<f32>(c, -s, s, c);
}

fn hash21(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453123);
}

fn vnoise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(hash21(i), hash21(i + vec2<f32>(1.0, 0.0)), u.x),
        mix(hash21(i + vec2<f32>(0.0, 1.0)), hash21(i + vec2<f32>(1.0, 1.0)), u.x),
        u.y,
    );
}

// GLSL mod semantics (result has the sign of the divisor).
fn fmod(x: f32, y: f32) -> f32 {
    return x - y * floor(x / y);
}

fn animated_loop(uv_in: vec2<f32>, t: f32, channel: f32) -> f32 {
    var q = rot(0.28 + sin(t * 0.18) * 0.12) * uv_in;
    q.x += 0.055 * sin(t * 0.30 + channel);
    q.y += 0.040 * cos(t * 0.24 + channel * 1.7);
    let ang = atan2(q.y, q.x);
    var angular_shift = sin(ang * 3.0 + t * 0.72 + channel * 1.9) * 0.078;
    angular_shift += sin(ang * 7.0 - t * 0.54 + channel) * 0.020;
    let neon_d = length(q) + angular_shift;
    var warp_d = length(q * vec2<f32>(1.34 + 0.06 * sin(t * 0.25), 0.82 + 0.04 * cos(t * 0.31)));
    warp_d += 0.026 * sin(q.x * 4.4 + t * 0.62) + 0.018 * sin(q.y * 5.2 - t * 0.45);
    let diamond_d = abs(q.x) * 1.20 + abs(q.y) * 0.84;
    var d = mix(warp_d, diamond_d, 0.32);
    d = mix(d, neon_d, 0.20 + 0.04 * sin(t * 0.18 + channel));
    let pattern = fmod(
        (q.x + q.y) * 0.62 + sin(q.x * 5.5 + t) * 0.015 + sin(q.y * 7.0 - t * 0.75) * 0.012,
        0.20,
    );
    var acc = 0.0;
    for (var i = 1; i <= 6; i = i + 1) {
        let fi = f32(i);
        let f = fract(t * 0.152 - channel * 0.018 + 0.011 * fi) * 4.70 - d + pattern;
        acc += 0.00110 * fi * fi / max(abs(f), 0.0065);
    }
    let thread_coord = q.x * 0.92 - q.y * 0.58 + 0.030 * sin(q.x * 5.2 + t * 0.72);
    let thread_lines =
        0.0065 / max(abs(sin((thread_coord + t * 0.10 + channel * 0.035) * 27.0)), 0.070);
    acc += thread_lines * (0.50 + 0.30 * sin(ang * 1.2 + t + channel));
    return min(acc, 1.95);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var p = in.uv * 2.0 - vec2<f32>(1.0, 1.0);
    p.x *= g.resolution.x / max(g.resolution.y, 1.0);
    let t = g.time;
    let intro = ease(t / 0.72);
    let bloom_in = ease((t - 0.10) / 1.10);
    let climax = exp(-sq((t - 3.62) / 0.58));
    let pre_climax = ease((t - 2.15) / 1.25) * (1.0 - ease((t - 3.86) / 0.72));
    let afterglow = exp(-sq((t - 4.14) / 0.62));
    let calm = 1.0 - 0.22 * ease((t - 4.75) / 0.70);
    let settle = 1.0 - 0.34 * ease((t - 5.05) / 0.52);
    var uv = p * (0.98 + 0.05 * sin(t * 0.25)) + vec2<f32>(0.0, -0.025);
    let flow_axis = normalize(vec2<f32>(0.86, -0.50));
    let cross_axis = vec2<f32>(-flow_axis.y, flow_axis.x);
    let lane = dot(p, flow_axis);
    let cross_lane = dot(p, cross_axis);
    let sync_wave = sin(cross_lane * 5.4 + lane * 1.1 - t * 1.85);
    uv += flow_axis * sync_wave * 0.055 * climax;
    uv += cross_axis * sin(lane * 7.2 + t * 1.25) * 0.034 * climax;
    uv *= 1.0 + 0.045 * pre_climax - 0.020 * climax;
    let ch1 = vec3<f32>(1.00, 0.13, 0.31);
    let ch2 = vec3<f32>(0.16, 1.00, 0.86);
    let ch3 = vec3<f32>(1.00, 0.76, 0.28);
    let a = animated_loop(uv, t, 0.0);
    let b = animated_loop(uv * 1.018 + vec2<f32>(0.012, -0.008), t + 0.18, 1.0);
    let c = animated_loop(uv * 0.986 + vec2<f32>(-0.010, 0.010), t + 0.35, 2.0);
    var col = ch1 * a + ch2 * b + ch3 * c;
    let tunnel = animated_loop(
        uv * 1.42 + vec2<f32>(sin(t * 0.2) * 0.08, cos(t * 0.17) * 0.05),
        t * 1.12 + 1.7,
        2.7,
    );
    col += mix(ch2, ch3, 0.35 + 0.25 * sin(t)) * tunnel * (0.30 + 0.24 * pre_climax);
    let sync_band = exp(-sq((lane + 0.08 * sin(t * 0.72)) / 0.62));
    let thread1 = pow(0.5 + 0.5 * sin(cross_lane * 13.5 + lane * 2.2 - t * 3.1), 8.0);
    let thread2 = pow(0.5 + 0.5 * sin(cross_lane * 9.0 - lane * 5.4 + t * 2.4), 10.0);
    var climax_col = (mix(ch2, ch3, 0.36) * thread1 + ch1 * thread2 * 0.52) * sync_band * climax;
    let after_band = exp(-sq((lane - 0.34) / 0.72));
    climax_col += mix(ch1, ch2, in.uv.x) * after_band * afterglow * 0.13;
    let beam = exp(-abs(p.y + 0.005 * sin(t * 3.0)) * 24.0)
        * (0.14 + 0.52 * exp(-sq((t - 0.74) / 0.34)));
    let blade_mask = sstep(-1.55, -0.08, p.x) * (1.0 - sstep(0.08, 1.55, p.x));
    let blade = mix(ch1, ch2, in.uv.x) * beam * blade_mask * (0.40 + 0.28 * climax);
    let flare = exp(-dot(p, p) * 3.6) * exp(-sq((t - 0.88) / 0.40));
    col = vec3<f32>(0.002, 0.004, 0.005) + col * (0.56 + 0.46 * bloom_in) * calm * settle;
    col += climax_col * 0.22;
    let glint = exp(-sq(lane * 1.2 + cross_lane * 0.10) / 0.030) * climax;
    col += blade
        + vec3<f32>(1.0, 0.78, 0.42) * flare * 0.18
        + vec3<f32>(1.0, 0.86, 0.58) * glint * 0.07;
    let scan = 0.92 + 0.08 * sin((in.uv.y * g.resolution.y + t * 52.0) * 0.72);
    let grain = vnoise(in.uv * g.resolution * 0.52 + vec2<f32>(t * 17.0)) - 0.5;
    col *= scan;
    col += vec3<f32>(grain * 0.018);
    col *= intro;
    col = max(col - vec3<f32>(0.010, 0.012, 0.012), vec3<f32>(0.0));
    col = vec3<f32>(1.0) - exp(-max(col, vec3<f32>(0.0)) * (0.62 + 0.18 * climax));
    let vignette = sstep(1.52, 0.20, length(p * vec2<f32>(0.78, 1.04)));
    col *= 0.38 + 0.86 * vignette;
    col += vec3<f32>(0.020, 0.010, 0.014) * (1.0 - vignette);
    return vec4<f32>(col, 1.0);
}