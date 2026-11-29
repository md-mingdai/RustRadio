// Album background + star field. Stands in for the original DOM album
// background and the 1400-point background star river; the star formula is
// based on the original (6 spiral lanes + twinkle), evaluated per pixel here.
struct Globals {
    resolution: vec2<f32>,
    time: f32,
    bass: f32,
    treble: f32,
    beat: f32,
    opacity: f32,
    _pad0: f32,
    _pad1: f32,
};

@group(0) @binding(0) var<uniform> g: Globals;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

fn hash21(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453123);
}

fn noise21(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(hash21(i), hash21(i + vec2<f32>(1.0, 0.0)), u.x),
        mix(hash21(i + vec2<f32>(0.0, 1.0)), hash21(i + vec2<f32>(1.0, 1.0)), u.x),
        u.y,
    );
}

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
    out.uv = xy * 0.5 + vec2<f32>(0.5, 0.5);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let uv = in.uv;
    let aspect = g.resolution.x / max(g.resolution.y, 1.0);
    var p = uv * 2.0 - vec2<f32>(1.0, 1.0);
    p.x *= aspect;

    // Deep, slightly cool album background.
    var col = mix(vec3<f32>(0.006, 0.008, 0.014), vec3<f32>(0.020, 0.026, 0.040), uv.y);
    col += vec3<f32>(0.020, 0.030, 0.045) * (1.0 - length(p)) * 0.35;

    // Soft nebula bands.
    let n1 = noise21(vec2<f32>(p.x * 1.6 + g.time * 0.010, p.y * 1.2 - g.time * 0.006));
    let n2 = noise21(vec2<f32>(p.x * 3.1 - 4.0, p.y * 2.4 + g.time * 0.008));
    let neb = smoothstep(0.45, 0.95, n1 * 0.65 + n2 * 0.35);
    col += mix(vec3<f32>(0.02, 0.10, 0.12), vec3<f32>(0.10, 0.04, 0.13), n2)
        * neb * (0.10 + g.bass * 0.10);

    // Star field: hash-grid, six spiral lanes, twinkle.
    let grid = vec2<f32>(320.0, 200.0);
    let sp = uv * grid + vec2<f32>(g.time * 1.6, 0.0);
    let cell = floor(sp);
    let f = fract(sp) - vec2<f32>(0.5, 0.5);
    let h = hash21(cell);
    let lane_n = fract(h * 6.0) / 6.0;
    let lane = smoothstep(0.0, 0.16, 1.0 - abs(uv.y - (0.16 + lane_n * 0.68)));
    let star = smoothstep(0.9955, 0.9999, h) * exp(-dot(f, f) * 26.0);
    let twinkle = 0.55 + 0.45 * sin(g.time * (0.22 + h * 0.44) + h * 9.0);
    let star_col = mix(vec3<f32>(0.62, 0.82, 1.0), vec3<f32>(1.0, 0.92, 0.74), h);
    col += star_col * star * twinkle * (0.45 + g.treble * 0.55 + g.beat * 0.25)
        * (0.45 + 0.55 * lane) * g.opacity;

    // Sparse bright dust.
    let dust = smoothstep(0.9990, 1.0, hash21(cell * 1.7 + vec2<f32>(3.0)));
    col += vec3<f32>(0.55, 0.78, 1.0) * dust * 0.35 * g.opacity;

    let vignette = 1.0 - smoothstep(0.45, 1.35, length(p * vec2<f32>(0.78, 1.0)));
    col *= 0.55 + 0.65 * vignette;
    return vec4<f32>(col, 1.0);
}
