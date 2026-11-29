// Port of the "emily / silk" cover-particle material from
// public/js/modules/02-visual/00-pointer-cover-particles.js (preset 0).
// Other presets are added later behind the same pipeline.

struct Globals {
    view_proj: mat4x4<f32>,
    resolution: vec2<f32>,
    time: f32,
    pixel: f32,
    bass: f32,
    mid: f32,
    treble: f32,
    beat: f32,
    energy: f32,
    intensity: f32,
    depth: f32,
    point_scale: f32,
    speed: f32,
    twist: f32,
    color_boost: f32,
    scatter: f32,
    cover_res: f32,
    bg_fade: f32,
    color_mix: f32,
    has_cover: f32,
    has_depth: f32,
    edge_enabled: f32,
    particle_dim: f32,
    alpha: f32,
    backdrop_adapt: f32,
    ripple_count: f32,
    tint_strength: f32,
    _pad0: f32,
    tint: vec4<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var t_cover: texture_2d<f32>;
@group(0) @binding(2) var t_prev: texture_2d<f32>;
@group(0) @binding(3) var t_edge: texture_2d<f32>;
@group(0) @binding(4) var t_dot: texture_2d<f32>;
@group(0) @binding(5) var s_tex: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) rand: f32,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec3<f32>,
    @location(1) bright: f32,
    @location(2) alpha: f32,
    @location(3) source_lum: f32,
    @location(4) corner: vec2<f32>,
};

fn hash11(p: f32) -> f32 {
    return fract(sin(p * 127.1) * 43758.5453123);
}

fn hash31(p: vec3<f32>) -> f32 {
    return fract(sin(dot(p, vec3<f32>(127.1, 311.7, 74.7))) * 43758.5453123);
}

fn noise3(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let n000 = hash31(i + vec3<f32>(0.0, 0.0, 0.0));
    let n100 = hash31(i + vec3<f32>(1.0, 0.0, 0.0));
    let n010 = hash31(i + vec3<f32>(0.0, 1.0, 0.0));
    let n110 = hash31(i + vec3<f32>(1.0, 1.0, 0.0));
    let n001 = hash31(i + vec3<f32>(0.0, 0.0, 1.0));
    let n101 = hash31(i + vec3<f32>(1.0, 0.0, 1.0));
    let n011 = hash31(i + vec3<f32>(0.0, 1.0, 1.0));
    let n111 = hash31(i + vec3<f32>(1.0, 1.0, 1.0));
    let nx00 = mix(n000, n100, u.x);
    let nx10 = mix(n010, n110, u.x);
    let nx01 = mix(n001, n101, u.x);
    let nx11 = mix(n011, n111, u.x);
    let nxy0 = mix(nx00, nx10, u.y);
    let nxy1 = mix(nx01, nx11, u.y);
    return mix(nxy0, nxy1, u.z);
}

fn snoise(p: vec3<f32>) -> f32 {
    return noise3(p) * 2.0 - 1.0;
}

fn safe_cover_uv(uv: vec2<f32>) -> vec2<f32> {
    return clamp(uv, vec2<f32>(0.0012), vec2<f32>(0.9988));
}

@vertex
fn vs_main(in: VsIn, @builtin(vertex_index) vi: u32) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-0.5, -0.5),
        vec2<f32>( 0.5, -0.5),
        vec2<f32>(-0.5,  0.5),
        vec2<f32>(-0.5,  0.5),
        vec2<f32>( 0.5, -0.5),
        vec2<f32>( 0.5,  0.5),
    );
    let corner = corners[vi];

    let t = g.time * g.speed;
    let sample_uv = safe_cover_uv(in.uv);
    let new_col = textureSampleLevel(t_cover, s_tex, sample_uv, 0.0).rgb;
    let prev_col = textureSampleLevel(t_prev, s_tex, sample_uv, 0.0).rgb;
    let cover_col = mix(prev_col, new_col, clamp(g.color_mix, 0.0, 1.0));
    let edge = textureSampleLevel(t_edge, s_tex, sample_uv, 0.0);
    let depth_val = edge.r;
    let edge_val = edge.g;
    let fg_mask = edge.b;
    let lum_val = edge.a;

    let default_col = mix(
        vec3<f32>(0.36, 0.28, 0.72),
        mix(vec3<f32>(0.85, 0.55, 0.95), vec3<f32>(0.45, 0.78, 0.95), in.uv.x),
        in.uv.y,
    );
    var color = mix(default_col, cover_col, g.has_cover);
    var v_alpha = 1.0;

    // Silk preset: two-octave mid noise + treble jitter + bass breath + depth.
    let k = g.intensity * 1.6;
    var pos = in.pos;
    let mid_n = snoise(vec3<f32>(pos.x * 1.4, pos.y * 1.4, t * 0.55)) * 0.6
        + snoise(vec3<f32>(pos.x * 2.8 + 5.0, pos.y * 2.8 - 3.0, t * 0.85)) * 0.4;
    let mid_mask = 0.55 + 0.45 * snoise(vec3<f32>(pos.x * 0.4, pos.y * 0.4, t * 0.18));
    let mid_disp = mid_n * g.mid * 0.55 * mid_mask * k;
    let treble_j = snoise(vec3<f32>(pos.x * 6.5, pos.y * 6.5, t * 3.5 + in.rand * 4.0))
        * g.treble * 0.18 * k;
    let bass_breath = snoise(vec3<f32>(pos.x * 0.35, pos.y * 0.35, t * 0.4))
        * g.bass * 0.42 * k;
    let depth_z = (depth_val - 0.5) * g.has_depth * g.depth * 1.4;
    pos.z = mid_disp + treble_j + bass_breath + depth_z;

    if (g.twist > 0.001) {
        let ta = g.twist * pos.z * 0.6;
        let cs = cos(ta);
        let sn = sin(ta);
        pos = vec3<f32>(pos.x * cs - pos.y * sn, pos.x * sn + pos.y * cs, pos.z);
    }
    let jdir = vec2<f32>(cos(in.rand * 6.2831), sin(in.rand * 6.2831));
    pos += vec3<f32>(jdir.x, jdir.y, 0.0) * g.scatter * (0.05 + g.treble * 0.10);

    let source_lum = dot(max(color, vec3<f32>(0.0)), vec3<f32>(0.299, 0.587, 0.114));
    let black_guard = 1.0 - smoothstep(0.025, 0.115, source_lum);
    let edge_boost = g.edge_enabled * edge_val * (1.0 - black_guard);

    color = pow(max(color, vec3<f32>(0.0)), vec3<f32>(1.0 / max(0.35, g.color_boost)));
    let edge_mix = edge_boost * 0.50 * (1.0 - black_guard);
    color = mix(color, color + vec3<f32>(0.20), edge_mix);
    let tint_lum = max(max(color.r, color.g), color.b);
    let tinted = g.tint.rgb * max(0.24, tint_lum * 1.12);
    color = mix(color, tinted, clamp(g.tint_strength, 0.0, 1.0) * (1.0 - black_guard));

    var bright = 0.82 + g.bass * 0.10 + edge_boost * 0.30 + g.energy * 0.05;
    if (g.has_depth > 0.5) {
        let bg_mul = mix(1.0, 0.55, g.bg_fade * (1.0 - fg_mask));
        bright *= bg_mul;
    }

    var clip = g.view_proj * vec4<f32>(pos, 1.0);
    let depth_size = 36.0 / max(0.5, clip.w);
    let audio_boost = 1.0 + edge_boost * 0.55 + g.beat * 0.30;
    let sz_px = clamp(depth_size * audio_boost, 1.05, 4.95) * g.pixel * g.point_scale;
    var out: VsOut;
    let offset = corner * (sz_px * 2.0 / max(g.resolution, vec2<f32>(1.0, 1.0))) * clip.w;
    clip = vec4<f32>(clip.x + offset.x, clip.y + offset.y, clip.z, clip.w);
    out.clip = clip;
    out.color = color;
    out.bright = bright;
    out.alpha = v_alpha;
    out.source_lum = source_lum;
    out.corner = corner;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let uv = in.corner + vec2<f32>(0.5, 0.5);
    let tex = textureSample(t_dot, s_tex, uv);
    if (tex.a < 0.02) {
        discard;
    }
    var col = in.color * in.bright;
    let keep_black = 1.0 - smoothstep(0.025, 0.115, in.source_lum);
    let non_black = 1.0 - keep_black;
    let dot_dist = length(in.corner) * 2.0;
    let readable_rim = smoothstep(0.44, 0.94, dot_dist)
        * (1.0 - smoothstep(0.94, 1.08, dot_dist)) * tex.a;
    let out_lum = dot(col, vec3<f32>(0.299, 0.587, 0.114));
    let light_particle = smoothstep(0.50, 0.82, out_lum) * non_black;
    let dark_particle = (1.0 - smoothstep(0.20, 0.50, out_lum)) * non_black;
    let adapt = clamp(g.backdrop_adapt, 0.0, 1.0);
    if (adapt > 0.001) {
        col = mix(col, vec3<f32>(0.0), readable_rim * light_particle * (0.38 + adapt * 0.30));
        col = mix(col, vec3<f32>(1.0), readable_rim * dark_particle * (0.20 + adapt * 0.12));
    }
    col = clamp(col, vec3<f32>(0.0), vec3<f32>(1.6));
    return vec4<f32>(col, tex.a * g.alpha * g.particle_dim * in.alpha);
}
