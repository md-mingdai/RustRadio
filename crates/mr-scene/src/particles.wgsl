// Cover-particle material — WGSL port of
// public/js/modules/02-visual/00-pointer-cover-particles.js
// (vertex shader lines 376-977, fragment shader lines 980-1007).
//
// Presets are selected by g.preset and follow the original uPreset numbering:
//   0  SILK      — emily / silk (the previous Rust port, maths unchanged)
//   1  TUNNEL    — tunnel + slow spin
//   2  ORBIT     — sculpted orbit planet
//   3  VOID      — invisible (custom background)
//   4  VINYL     — vinyl record
//   5  WALLPAPER — wallpaper pulse. The original branch is `uPreset < 8.5`, so
//                  values 6/7/8 land here too (7/8 are mapped to the same
//                  branch on purpose; 6 shows the wallpaper fallback because
//                  the skull point cloud is a separate system).
//   9  HALO      — eclipse halo
//   10 RAIN      — neon drizzle
//   11 FLOCK     — prism flock
//   12 BLOOM     — abyssal bloom
//
// Ripples: the ripple texture is gone. `maxRippleAmp` is still computed per
// preset exactly like the original (every preset authors its own pulse term
// into it); the ripple sum that preset 0 used to add is treated as 0, i.e. the
// original uRippleCount == 0 case.
//
// Uniform buffer layout (std140-style 16-byte groups, byte offsets).
// Keep in sync with `ParticleUniform` in lib.rs:
//   0    mat4x4<f32> view_proj
//   64   vec2 resolution | f32 time | f32 pixel
//   80   bass | mid | treble | beat
//   96   energy | intensity | depth | point_scale
//   112  speed | twist | color_boost | scatter
//   128  cover_res | bg_fade | color_mix | has_cover
//   144  has_depth | edge_enabled | particle_dim | alpha
//   160  backdrop_adapt | ripple_count | tint_strength | _pad0
//   176  vec4 tint
//   192  preset | burst | vinyl_spin | ai_boost
//   208  vec2 mouse_xy | mouse_active | hand_active
//   224  vec2 hand_xy | gesture_grip | _pad1
//   240  vec4 particle_spin (group rotation x/y radians, original
//        `particles.rotation`; z/w reserved)
//   total 256 bytes (multiple of 16)

struct Globals {
    view_proj: mat4x4<f32>,     // offset 0
    resolution: vec2<f32>,      // offset 64
    time: f32,                  // offset 72
    pixel: f32,                 // offset 76
    bass: f32,                  // offset 80
    mid: f32,                   // offset 84
    treble: f32,                // offset 88
    beat: f32,                  // offset 92
    energy: f32,                // offset 96
    intensity: f32,             // offset 100
    depth: f32,                 // offset 104
    point_scale: f32,           // offset 108
    speed: f32,                 // offset 112
    twist: f32,                 // offset 116
    color_boost: f32,           // offset 120
    scatter: f32,               // offset 124
    cover_res: f32,             // offset 128
    bg_fade: f32,               // offset 132
    color_mix: f32,             // offset 136
    has_cover: f32,             // offset 140
    has_depth: f32,             // offset 144
    edge_enabled: f32,          // offset 148
    particle_dim: f32,          // offset 152
    alpha: f32,                 // offset 156
    backdrop_adapt: f32,        // offset 160
    ripple_count: f32,          // offset 164 (unused: ripples treated as zero)
    tint_strength: f32,         // offset 168
    _pad0: f32,                 // offset 172
    tint: vec4<f32>,            // offset 176
    preset: f32,                // offset 192
    burst: f32,                 // offset 196 (preset-switch pulse 0..1)
    vinyl_spin: f32,            // offset 200 (radians, wrapped to 2*PI)
    ai_boost: f32,              // offset 204 (silk depth gain, original 0..1)
    mouse_xy: vec2<f32>,        // offset 208
    mouse_active: f32,          // offset 216
    hand_active: f32,           // offset 220
    hand_xy: vec2<f32>,         // offset 224
    gesture_grip: f32,          // offset 232
    _pad1: f32,                 // offset 236
    particle_spin: vec4<f32>,   // offset 240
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
    @location(5) edge_boost: f32,
    @location(6) ripple: f32,
};

struct ParticleOut {
    pos: vec3<f32>,
    color: vec3<f32>,
    alpha: f32,
    amp: f32,
};

const PI: f32 = 3.14159265359;
const LUM: vec3<f32> = vec3<f32>(0.299, 0.587, 0.114);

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

// Vertex-stage cover fetch (textureSampleLevel is the only sampling form
// allowed outside the fragment stage).
fn sample_new(uv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(t_cover, s_tex, safe_cover_uv(uv), 0.0).rgb;
}

fn sample_prev(uv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(t_prev, s_tex, safe_cover_uv(uv), 0.0).rgb;
}

fn cover_at(uv: vec2<f32>) -> vec3<f32> {
    let u = safe_cover_uv(uv);
    let nc = textureSampleLevel(t_cover, s_tex, u, 0.0).rgb;
    let pc = textureSampleLevel(t_prev, s_tex, u, 0.0).rgb;
    return mix(pc, nc, clamp(g.color_mix, 0.0, 1.0));
}

fn default_color(uv: vec2<f32>) -> vec3<f32> {
    return mix(
        vec3<f32>(0.36, 0.28, 0.72),
        mix(vec3<f32>(0.85, 0.55, 0.95), vec3<f32>(0.45, 0.78, 0.95), uv.x),
        uv.y,
    );
}

// Equivalent to the original GLSL `mat2(c, -s, s, c) * v` (column-major).
fn rotate2(v: vec2<f32>, a: f32) -> vec2<f32> {
    let c = cos(a);
    let s = sin(a);
    return vec2<f32>(c * v.x + s * v.y, -s * v.x + c * v.y);
}

// ---------------------------------------------------------------------------
// Preset 0: SILK. Identical maths to the previous single-preset port (the
// ripple term is zero because ripples are no longer fed in).
// ---------------------------------------------------------------------------
fn preset_silk(
    base_pos: vec3<f32>,
    uv: vec2<f32>,
    rand: f32,
    t: f32,
    base_cover: vec3<f32>,
    depth_val: f32,
) -> ParticleOut {
    let k = g.intensity * 1.6;
    var pos = base_pos;
    let mid_n = snoise(vec3<f32>(pos.x * 1.4, pos.y * 1.4, t * 0.55)) * 0.6
        + snoise(vec3<f32>(pos.x * 2.8 + 5.0, pos.y * 2.8 - 3.0, t * 0.85)) * 0.4;
    let mid_mask = 0.55 + 0.45 * snoise(vec3<f32>(pos.x * 0.4, pos.y * 0.4, t * 0.18));
    let mid_disp = mid_n * g.mid * 0.55 * mid_mask * k;
    let treble_j = snoise(vec3<f32>(pos.x * 6.5, pos.y * 6.5, t * 3.5 + rand * 4.0))
        * g.treble * 0.18 * k;
    let bass_breath = snoise(vec3<f32>(pos.x * 0.35, pos.y * 0.35, t * 0.4))
        * g.bass * 0.42 * k;
    let depth_z = (depth_val - 0.5) * g.ai_boost * g.depth * 1.4 * g.has_depth;
    pos = vec3<f32>(pos.x, pos.y, mid_disp + treble_j + bass_breath + depth_z);
    let color = mix(default_color(uv), base_cover, g.has_cover);
    return ParticleOut(pos, color, 1.0, 0.0);
}

// ---------------------------------------------------------------------------
// Preset 1: TUNNEL.
// ---------------------------------------------------------------------------
fn preset_tunnel(uv: vec2<f32>, t: f32) -> ParticleOut {
    let k = g.intensity * 1.6;
    let spin = t * 0.12;
    let angle = uv.x * 2.0 * PI + spin;
    var flow = uv.y - t * 0.08 * (1.0 + g.bass * 0.55);
    flow = fract(flow);
    let z_pos = (flow - 0.5) * 9.0;
    let base_r = 2.0 - g.bass * 0.28 * k;
    let rip_g = sin(angle * 5.0 + z_pos * 1.4 + t * 2.2) * 0.10 * (g.mid + g.treble) * k;
    let r = base_r + rip_g;
    let pos = vec3<f32>(cos(angle) * r, sin(angle) * r, z_pos);

    // Re-sample the cover with the flowing tunnel coordinates.
    let cc = cover_at(vec2<f32>(uv.x, flow));
    var color = mix(default_color(uv), cc, g.has_cover);
    let depth_fade = smoothstep(-4.5, 4.5, z_pos);
    color = color * (0.4 + depth_fade * 0.7);
    return ParticleOut(pos, color, 1.0, 0.0);
}

// ---------------------------------------------------------------------------
// Preset 2: ORBIT.
// ---------------------------------------------------------------------------
fn preset_orbit(uv: vec2<f32>, t: f32, base_cover: vec3<f32>) -> ParticleOut {
    let k = g.intensity * 1.6;
    let theta = uv.x * 2.0 * PI;
    let phi = (uv.y - 0.5) * PI;
    let base_r = 2.2;
    let treb_flare = snoise(vec3<f32>(theta * 1.5, phi * 1.5, t * 0.7)) * g.treble * 0.85 * k;
    let bass_expand = g.bass * 0.35 * k;
    let r = base_r * (1.0 + bass_expand) + treb_flare;

    let px = r * cos(phi) * cos(theta);
    let py = r * sin(phi);
    let pz = r * cos(phi) * sin(theta);
    let yaw = t * 0.18;
    let xz = rotate2(vec2<f32>(px, pz), yaw);
    let pos = vec3<f32>(xz.x, py, xz.y);
    let color = mix(default_color(uv), base_cover, g.has_cover);
    return ParticleOut(pos, color, 1.0, 0.0);
}

// ---------------------------------------------------------------------------
// Preset 3: VOID — alpha zero, far behind the stage.
// ---------------------------------------------------------------------------
fn preset_void(uv: vec2<f32>) -> ParticleOut {
    let pos = vec3<f32>((uv.x - 0.5) * 0.01, (uv.y - 0.5) * 0.01, -90.0);
    return ParticleOut(pos, vec3<f32>(0.0), 0.0, 0.0);
}

// ---------------------------------------------------------------------------
// Preset 4: VINYL — cover in the middle, grooves outside, white rim.
// ---------------------------------------------------------------------------
fn preset_vinyl(uv: vec2<f32>, rand: f32, base_cover: vec3<f32>) -> ParticleOut {
    let k = g.intensity * 1.6;
    let bass_drive = smoothstep(0.08, 0.78, g.bass + g.beat * 0.82);
    let high_drive = smoothstep(0.05, 0.46, g.treble);
    let hi_res = smoothstep(1.08, 1.55, g.cover_res);
    let edge_guard = mix(1.0, 0.38, hi_res);
    let depth_guard = mix(1.0, 0.44, hi_res);
    let groove_guard = mix(1.0, 0.48, hi_res);
    let beat_guard = mix(1.0, 0.36, hi_res);

    let p = (uv - vec2<f32>(0.5, 0.5)) * 5.12;
    let rp = rotate2(p, g.vinyl_spin);
    let d = length(p);
    let angle0 = atan2(p.y, p.x);
    let record_r = 2.46;
    let cover_r = 1.18;
    let record_alpha = 1.0 - smoothstep(record_r - 0.02, record_r + 0.05, d);
    let cover_mask = 1.0 - smoothstep(cover_r - 0.012, cover_r + 0.018, d);
    let border_q = (d - cover_r) / 0.064;
    let border = exp(-(border_q * border_q)) * edge_guard;
    let rim_q = (d - (record_r - 0.050)) / 0.055;
    let outer_rim = exp(-(rim_q * rim_q)) * edge_guard;
    let vinyl_n = clamp((d - cover_r) / max(0.001, record_r - cover_r), 0.0, 1.0);

    let wobble = 1.0 + bass_drive * 0.012 * beat_guard + g.beat * 0.026 * beat_guard;
    var pos = vec3<f32>(rp.x * wobble, rp.y * wobble, 0.0);
    var color = base_cover;
    var amp = 0.0;

    if (cover_mask > 0.02) {
        let cover_uv = p / (cover_r * 2.0) + vec2<f32>(0.5, 0.5);
        var cc = cover_at(cover_uv);
        if (hi_res > 0.001) {
            let sx = vec2<f32>(0.0026, 0.0);
            let sy = vec2<f32>(0.0, 0.0026);
            let soft_new = (sample_new(cover_uv + sx) + sample_new(cover_uv - sx)
                + sample_new(cover_uv + sy) + sample_new(cover_uv - sy)) * 0.25;
            let soft_prev = (sample_prev(cover_uv + sx) + sample_prev(cover_uv - sx)
                + sample_prev(cover_uv + sy) + sample_prev(cover_uv - sy)) * 0.25;
            cc = mix(cc, mix(soft_prev, soft_new, clamp(g.color_mix, 0.0, 1.0)), hi_res * 0.42);
        }
        color = mix(default_color(uv), cc, g.has_cover);
        let cover_shade = 1.02 + 0.10 * (1.0 - smoothstep(0.0, cover_r, d));
        color = color * cover_shade;
        color = mix(color, vec3<f32>(1.0), border * 0.54);
        pos = vec3<f32>(pos.x, pos.y, 0.040 + border * 0.026 * depth_guard + g.beat * 0.018 * beat_guard);
        amp = max(amp, border * 0.30 + bass_drive * 0.075 * beat_guard + g.beat * 0.075 * beat_guard);
    } else {
        let groove = 0.5 + 0.5 * sin((d - cover_r) * mix(98.0, 58.0, hi_res));
        let fine_groove = 0.5 + 0.5 * sin((d - cover_r) * mix(170.0, 92.0, hi_res) + rand * 3.0);
        let tick_cell = floor((angle0 + PI) * 38.0) + floor(d * 72.0) * 2.1;
        let tick = smoothstep(0.82, 0.995, hash11(tick_cell));
        var vinyl = vec3<f32>(0.052, 0.054, 0.058)
            + vec3<f32>(0.052 * groove_guard) * groove
            + vec3<f32>(0.026 * groove_guard) * fine_groove;
        vinyl = mix(vinyl, base_cover * 0.32, 0.18 * (1.0 - vinyl_n));
        let white_ring = max(border * 0.92, outer_rim * 0.26);
        color = mix(vinyl, vec3<f32>(0.92, 0.94, 0.94), white_ring);
        color = mix(color, vec3<f32>(1.0), tick * high_drive * (0.06 + border * 0.12) * groove_guard);
        let z = groove * 0.010 * groove_guard
            + border * 0.024 * depth_guard
            + bass_drive * vinyl_n * 0.016 * k * beat_guard
            + tick * high_drive * 0.010 * groove_guard;
        pos = vec3<f32>(rp.x * wobble, rp.y * wobble, z);
        amp = max(amp, border * 0.32 + outer_rim * 0.12
            + bass_drive * vinyl_n * 0.11 * beat_guard
            + tick * high_drive * 0.10 * groove_guard
            + g.beat * vinyl_n * 0.08 * beat_guard);
    }
    return ParticleOut(pos, color, record_alpha, amp);
}

// ---------------------------------------------------------------------------
// Preset 5 (and 6/7/8): WALLPAPER PULSE.
// ---------------------------------------------------------------------------
fn preset_wallpaper(uv: vec2<f32>, rand: f32, t: f32, base_cover: vec3<f32>) -> ParticleOut {
    let bass_glow = smoothstep(0.07, 0.78, g.bass) * 0.34 + g.beat * 0.014;
    let mid_glow = smoothstep(0.07, 0.62, g.mid) * 0.42;
    let high_glow = smoothstep(0.04, 0.46, g.treble) * 0.46;
    let lane = uv.y;
    let transition = clamp(g.burst, 0.0, 1.0);

    var pos = vec3<f32>(0.0, 0.0, 0.0);
    var color = base_cover;
    var alpha = 1.0;
    var amp = 0.0;

    if (lane < 0.80) {
        // Aurora ribbons.
        let lane_warp = snoise(vec3<f32>(uv.x * 0.42, lane * 1.7, t * 0.026)) * 0.11
            + (hash11(rand * 73.1) - 0.5) * 0.045;
        let warped_lane = clamp(lane + lane_warp, 0.0, 0.80);
        let band_coord = warped_lane / 0.80 * 5.65
            + snoise(vec3<f32>(uv.x * 0.82, lane * 2.25, t * 0.032)) * 0.62;
        let band = floor(band_coord);
        let ridge_local = fract(band_coord + hash11(band * 9.13 + rand * 2.4) * 0.18);
        let band_n = clamp((band + 0.5) / 5.65, 0.0, 1.0);
        let seed = hash11(band * 19.17 + rand * 31.0);
        let flow = fract(uv.x + t * (0.0034 + band_n * 0.0038 + seed * 0.0022) + seed * 0.53);
        let arc = (flow - 0.5) * PI * (1.35 + band_n * 0.72 + seed * 0.24);
        let arm_curve = sin(arc + band_n * 2.2 + seed * 5.3);
        let spiral_radius = 9.2 + band_n * 11.8 + seed * 6.0 + ridge_local * 2.9;
        let x = cos(arc * 0.72 + band_n * 0.92 + seed * 1.3) * spiral_radius
            + (flow - 0.5) * (13.5 + band_n * 9.5);
        let ribbon_phase = flow * PI * 2.0 * (0.55 + band_n * 0.24 + seed * 0.10)
            + t * (0.010 + band_n * 0.007) + seed * 5.7;
        let broad_wave = sin(ribbon_phase) * 0.92;
        let fine_wave = sin(ribbon_phase * (1.36 + seed * 0.62) - t * 0.044 + seed * 5.0) * 0.045;
        let y_base = (band_n - 0.5) * 13.2
            + arm_curve * (2.3 + band_n * 1.6)
            + (seed - 0.5) * 1.85
            + snoise(vec3<f32>(band_n * 2.0, flow * 0.62, seed)) * 0.92;
        let ridge_center = 0.43 + (seed - 0.5) * 0.18;
        let ridge_q = (ridge_local - ridge_center) / (0.25 + seed * 0.04);
        let ridge = exp(-(ridge_q * ridge_q));
        let soft_mask = smoothstep(0.010, 0.12, lane) * (1.0 - smoothstep(0.72, 0.81, lane));
        let ribbon_noise = snoise(vec3<f32>(flow * 1.18 + seed, band_n * 2.0, t * 0.018)) * 0.74;
        let z_layer = mix(-23.5, 15.5, band_n) + (seed - 0.5) * 6.0;

        pos = vec3<f32>(
            x + ribbon_noise * 1.40 + sin(t * 0.012 + seed * 8.0) * 0.22,
            y_base + broad_wave + fine_wave + (ridge_local - 0.5) * (0.58 + ridge * 0.14),
            z_layer + broad_wave * 1.35 + ribbon_noise * 1.85,
        );

        let pulse_line = 0.5 + 0.5 * sin(ribbon_phase * (1.7 + seed * 0.9) - t * 0.32 + seed * 6.0);
        var aurora = mix(vec3<f32>(0.52, 0.86, 1.0), vec3<f32>(0.70, 0.58, 1.0), band_n);
        aurora = mix(aurora, vec3<f32>(0.96, 0.98, 0.92), bass_glow * 0.05);
        alpha = (0.18 + ridge * 0.78 + pulse_line * high_glow * 0.035 + bass_glow * 0.025)
            * soft_mask * (0.96 + transition * 0.02);
        color = mix(base_cover, aurora, 0.62 + ridge * 0.22)
            * (0.76 + ridge * 0.86 + pulse_line * high_glow * 0.05 + bass_glow * 0.04);
        amp = max(amp, ridge * (0.12 + mid_glow * 0.05)
            + pulse_line * high_glow * 0.045 + bass_glow * 0.030);
    } else {
        // Depth sparks.
        let q = (lane - 0.80) / 0.20;
        let seed = hash11(rand * 917.0 + floor(q * 130.0));
        let dust_depth = mix(-32.0, 18.0, seed);
        let drift = fract(uv.x + t * (0.0014 + seed * 0.0048) + seed * 0.63);
        let cluster = snoise(vec3<f32>(seed * 2.0, q * 3.2, t * 0.007));
        let x = (drift - 0.5) * (45.0 + seed * 22.0) + cluster * 3.4;
        let y = (hash11(rand * 331.0 + seed * 5.0) - 0.5) * 22.0
            + sin(t * (0.018 + seed * 0.028) + seed * 7.0) * 0.86;
        let z = dust_depth + sin(t * (0.020 + seed * 0.032) + rand * 8.0) * 1.05;
        let twinkle = pow(0.5 + 0.5 * sin(t * (0.24 + seed * 0.42) + rand * 17.0), 5.0);
        let dust = smoothstep(0.22, 0.98, hash11(rand * 661.0 + floor(q * 160.0)));

        pos = vec3<f32>(x, y, z);
        alpha = dust * (0.16 + twinkle * 0.46 + high_glow * 0.025 + bass_glow * 0.018)
            * (1.0 - q * 0.06);
        color = mix(base_cover, vec3<f32>(0.92, 0.97, 1.0), 0.62 + twinkle * 0.14)
            * (0.72 + twinkle * 0.62 + bass_glow * 0.025);
        amp = max(amp, twinkle * high_glow * 0.055 + dust * bass_glow * 0.030);
    }

    if (transition > 0.001) {
        let bloom = smoothstep(0.0, 1.0, transition);
        let burst_vec = vec2<f32>(pos.x, pos.y)
            + vec2<f32>(hash11(rand * 31.0) - 0.5, hash11(rand * 47.0) - 0.5) * 0.75;
        let burst_dir = burst_vec / max(length(burst_vec), 0.001);
        pos = vec3<f32>(pos.x + burst_dir.x * bloom * 0.026,
            pos.y + burst_dir.y * bloom * 0.026, pos.z);
        let jx = snoise(vec3<f32>(rand, t * 0.014, 1.0));
        let jy = snoise(vec3<f32>(rand, t * 0.014, 5.0));
        pos = vec3<f32>(pos.x + jx * bloom * 0.06, pos.y + jy * bloom * 0.06, pos.z);
        let grow = 1.0 + bloom * 0.014;
        pos = vec3<f32>(pos.x * grow, pos.y * grow,
            pos.z + (hash11(rand * 123.0) - 0.5) * bloom * 0.18);
        alpha = alpha * (0.86 + bloom * 0.22);
        amp = max(amp, bloom * 0.10);
    }
    return ParticleOut(pos, color, alpha, amp);
}

// ---------------------------------------------------------------------------
// Preset 9: ECLIPSE HALO.
// ---------------------------------------------------------------------------
fn preset_halo(uv: vec2<f32>, t: f32, base_cover: vec3<f32>) -> ParticleOut {
    let ring_index = floor(uv.y * 8.0);
    let ring_local = fract(uv.y * 8.0);
    let ring_n = (ring_index + 0.5) / 8.0;
    let ring_seed = hash11(ring_index * 19.73 + 2.1);
    let theta = uv.x * 2.0 * PI + ring_index * 0.47 + t * (0.035 + ring_n * 0.026);
    let eclipse_drive = smoothstep(0.06, 0.76, g.bass) * 0.17 + g.beat * 0.08;
    let ridge_q = (ring_local - 0.5) / (0.17 + ring_seed * 0.045);
    let ridge = exp(-(ridge_q * ridge_q));
    let radius = 0.92 + ring_n * 3.18 + (ring_local - 0.5) * 0.24
        + eclipse_drive * (0.18 + ring_n * 0.34);
    let eccentric = 0.49 + ring_n * 0.20;
    let xh = cos(theta) * radius * (1.18 + ring_n * 0.10);
    let yh = sin(theta) * radius * eccentric;
    let zh = (ring_n - 0.5) * 1.34 + sin(theta * 2.0 + ring_seed * 6.0) * (0.10 + ring_n * 0.09);
    let tilt = -0.34 + ring_n * 0.72;
    let ct = cos(tilt);
    let st = sin(tilt);
    let pos = vec3<f32>(xh, yh * ct - zh * st, yh * st + zh * ct);

    let cold_rim = vec3<f32>(0.48, 0.82, 1.0);
    let antique_gold = vec3<f32>(0.93, 0.72, 0.38);
    var halo = mix(cold_rim, antique_gold, smoothstep(0.18, 0.84, ring_n + sin(theta) * 0.08));
    halo = mix(halo, vec3<f32>(0.98, 0.96, 0.88), ridge * (0.28 + g.treble * 0.18));
    let color = mix(base_cover * 0.72, halo, 0.62 + ridge * 0.20);
    let corona = pow(0.5 + 0.5 * sin(theta * (13.0 + ring_index) - t * 0.52 + ring_seed * 9.0), 8.0);
    let alpha = (0.18 + ridge * 0.74 + corona * (0.08 + g.treble * 0.18))
        * smoothstep(0.02, 0.14, uv.y) * (1.0 - smoothstep(0.93, 1.0, uv.y));
    let amp = ridge * (0.12 + eclipse_drive * 0.20) + corona * g.treble * 0.13;
    return ParticleOut(pos, color, alpha, amp);
}

// ---------------------------------------------------------------------------
// Preset 10: NEON DRIZZLE.
// ---------------------------------------------------------------------------
fn preset_rain(uv: vec2<f32>, t: f32, base_cover: vec3<f32>) -> ParticleOut {
    let column = floor(uv.x * 52.0);
    let column_n = (column + 0.5) / 52.0;
    let column_local = fract(uv.x * 52.0);
    let rain_seed = hash11(column * 41.17 + floor(column_local * 5.0) * 7.9);
    let rain_speed = 0.026 + rain_seed * 0.052 + smoothstep(0.08, 0.76, g.bass) * 0.014;
    let fall = fract(1.0 - uv.y + t * rain_speed + rain_seed * 0.87);
    let x_rain = (column_n - 0.5) * 11.8 + (column_local - 0.5) * 0.11;
    let y_rain = (0.5 - fall) * 8.8;
    let city_depth = mix(-3.8, 2.6, hash11(column * 11.3 + 0.7));
    let wind = sin(t * 0.17 + column * 0.63 + fall * 3.4) * (0.08 + rain_seed * 0.12);
    let perspective = 0.76 + smoothstep(-3.8, 2.6, city_depth) * 0.34;
    let pos = vec3<f32>(
        (x_rain + wind) * perspective,
        y_rain,
        city_depth + sin(fall * PI * 2.0 + rain_seed * 7.0) * 0.05,
    );

    let dash = pow(0.5 + 0.5 * sin(fall * (52.0 + rain_seed * 38.0) - t * 0.32), 10.0);
    let drop_head = pow(0.5 + 0.5 * sin(fall * 17.0 + rain_seed * 12.0), 18.0);
    let neon_a = vec3<f32>(0.20, 0.88, 1.0);
    let neon_b = vec3<f32>(1.0, 0.26, 0.63);
    let neon_c = vec3<f32>(1.0, 0.72, 0.30);
    var rain_color = mix(neon_a, neon_b, smoothstep(0.18, 0.78, rain_seed));
    rain_color = mix(rain_color, neon_c, smoothstep(0.84, 0.99, rain_seed));
    let color = mix(base_cover * 0.82, rain_color, 0.58 + dash * 0.18);
    let alpha = (0.09 + dash * 0.40 + drop_head * (0.22 + g.treble * 0.30))
        * (0.58 + perspective * 0.42);
    let amp = dash * g.mid * 0.10 + drop_head * (0.10 + g.treble * 0.22);

    let wind_push = drop_head * sin(t * 0.8 + rain_seed * 8.0) * g.treble * 0.055;
    return ParticleOut(
        vec3<f32>(pos.x + wind_push, pos.y, pos.z),
        color,
        alpha,
        amp,
    );
}

// ---------------------------------------------------------------------------
// Preset 11: PRISM FLOCK.
// ---------------------------------------------------------------------------
fn preset_flock(uv: vec2<f32>, t: f32, base_cover: vec3<f32>) -> ParticleOut {
    let flock_index = floor(uv.y * 12.0);
    let wing_y = fract(uv.y * 12.0) * 2.0 - 1.0;
    let wing_x = uv.x * 2.0 - 1.0;
    let flock_seed = hash11(flock_index * 23.73 + 4.0);
    let gx = (flock_index % 4.0) - 1.5;
    let gy = floor(flock_index / 4.0) - 1.0;
    let migrate = t * (0.018 + flock_seed * 0.018);
    let center = vec2<f32>(
        gx * 2.42 + sin(migrate + flock_seed * 8.0) * 0.48,
        gy * 2.10 + cos(migrate * 0.83 + flock_seed * 9.0) * 0.36,
    );
    let ax = abs(wing_x);
    let wing_mask = 1.0 - smoothstep(0.72, 1.18, abs(wing_y) + ax * 0.38);
    let body_q = wing_x / 0.075;
    let body_mask = exp(-(body_q * body_q)) * (1.0 - smoothstep(0.62, 1.0, abs(wing_y)));
    let flap = sin(t * (0.72 + flock_seed * 0.35) + flock_index * 1.7)
        * (0.34 + g.mid * 0.42 + g.beat * 0.16);
    let lx = sign(wing_x) * (0.12 + pow(ax, 0.76) * 0.88);
    let ly = wing_y * (0.48 + (1.0 - ax) * 0.22);
    let lz = ax * (0.42 + flap) + (1.0 - abs(wing_y)) * 0.08;
    let heading = -0.20 + (flock_seed - 0.5) * 0.70;
    let folded = rotate2(vec2<f32>(lx, ly), heading);
    let pos = vec3<f32>(
        center.x + folded.x,
        center.y + folded.y,
        (flock_seed - 0.5) * 3.4 + lz,
    );

    let prism_left = vec3<f32>(0.42, 0.94, 0.82);
    let prism_right = vec3<f32>(0.96, 0.62, 0.92);
    var prism = mix(prism_left, prism_right, smoothstep(-0.8, 0.8, wing_x));
    prism = mix(prism, vec3<f32>(1.0, 0.91, 0.64), smoothstep(0.72, 1.0, ax));
    let color = mix(base_cover * 0.78, prism, 0.60 + wing_mask * 0.18);
    let alpha = wing_mask * (0.22 + (1.0 - ax) * 0.42 + g.treble * 0.16) + body_mask * 0.68;
    let amp = wing_mask * (0.07 + abs(flap) * 0.12) + body_mask * g.bass * 0.12;
    return ParticleOut(pos, color, alpha, amp);
}

// ---------------------------------------------------------------------------
// Preset 12: ABYSSAL BLOOM.
// ---------------------------------------------------------------------------
fn preset_bloom(uv: vec2<f32>, t: f32, base_cover: vec3<f32>) -> ParticleOut {
    let bloom_r = pow(uv.y, 0.72);
    let bloom_theta = uv.x * 2.0 * PI + bloom_r * 0.72 + t * 0.018;
    let petal_wave = 0.5 + 0.5 * cos(bloom_theta * 9.0 - bloom_r * 3.8);
    let bloom_drive = smoothstep(0.06, 0.74, g.bass) * 0.26 + g.beat * 0.10;
    let radius_bloom = bloom_r * (3.30 + bloom_drive) * (0.78 + petal_wave * 0.34);
    let petal_fold = sin(bloom_theta * 9.0 - bloom_r * 5.4 + t * 0.13);
    let bowl = (1.0 - bloom_r) * 1.12 - bloom_r * bloom_r * 0.52;
    let px = cos(bloom_theta) * radius_bloom;
    let py = sin(bloom_theta) * radius_bloom * 0.82;
    let pz = bowl + petal_fold * (0.13 + bloom_r * 0.47)
        + sin(bloom_theta * 3.0 + t * 0.07) * 0.08;
    let yz = rotate2(vec2<f32>(py, pz), -0.30);
    let pos = vec3<f32>(px, yz.x, yz.y);

    let abyss = vec3<f32>(0.12, 0.58, 0.56);
    let violet = vec3<f32>(0.38, 0.32, 0.95);
    let pearl = vec3<f32>(0.82, 1.0, 0.94);
    var bloom_color = mix(abyss, violet, smoothstep(0.18, 0.88, bloom_r + petal_wave * 0.10));
    let luminous_edge = smoothstep(0.64, 0.98, bloom_r) * (0.55 + petal_wave * 0.45);
    bloom_color = mix(bloom_color, pearl, luminous_edge * (0.32 + g.treble * 0.22));
    let color = mix(base_cover * 0.72, bloom_color, 0.68);
    let filament = pow(0.5 + 0.5 * sin(bloom_theta * 18.0 + bloom_r * 19.0 - t * 0.26), 7.0);
    let alpha = (0.16 + petal_wave * 0.31 + filament * 0.26 + luminous_edge * 0.30)
        * smoothstep(0.01, 0.10, bloom_r);
    let amp = petal_wave * bloom_drive * 0.18 + filament * g.treble * 0.17
        + luminous_edge * g.mid * 0.09;
    return ParticleOut(pos, color, alpha, amp);
}

@vertex
fn vs_main(vin: VsIn, @builtin(vertex_index) vi: u32) -> VsOut {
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
    let sample_uv = safe_cover_uv(vin.uv);
    let cover_col = cover_at(sample_uv);
    let edge = textureSampleLevel(t_edge, s_tex, sample_uv, 0.0);
    let depth_val = edge.r;
    let edge_val = edge.g;
    let fg_mask = edge.b;

    // ---- preset bodies -----------------------------------------------------
    var pr = ParticleOut(vec3<f32>(0.0), vec3<f32>(0.0), 0.0, 0.0);
    if (g.preset < 0.5) {
        pr = preset_silk(vin.pos, vin.uv, vin.rand, t, cover_col, depth_val);
    } else if (g.preset < 1.5) {
        pr = preset_tunnel(vin.uv, t);
    } else if (g.preset < 2.5) {
        pr = preset_orbit(vin.uv, t, cover_col);
    } else if (g.preset < 3.5) {
        pr = preset_void(vin.uv);
    } else if (g.preset < 4.5) {
        pr = preset_vinyl(vin.uv, vin.rand, cover_col);
    } else if (g.preset < 8.5) {
        pr = preset_wallpaper(vin.uv, vin.rand, t, cover_col);
    } else if (g.preset < 9.5) {
        pr = preset_halo(vin.uv, t, cover_col);
    } else if (g.preset < 10.5) {
        pr = preset_rain(vin.uv, t, cover_col);
    } else if (g.preset < 11.5) {
        pr = preset_flock(vin.uv, t, cover_col);
    } else {
        pr = preset_bloom(vin.uv, t, cover_col);
    }

    var pos = pr.pos;
    var color = pr.color;
    var v_alpha = pr.alpha;
    var max_ripple_amp = pr.amp;

    // ---- pointer / hand interaction (original lines 850-884) ---------------
    if (g.mouse_active > 0.5 && g.preset < 0.5) {
        let md = length(vec2<f32>(pos.x, pos.y) - g.mouse_xy);
        if (md < 1.0) {
            // The reference reads as a dent: particles recede away from the
            // camera under the pointer (our eye sits at +z, so -z is away).
            let push = (1.0 - md) * (1.0 - md);
            pos = vec3<f32>(pos.x, pos.y, pos.z - push * 0.55);
        }
    }
    if (g.hand_active > 0.01) {
        let delta = vec2<f32>(pos.x, pos.y) - g.hand_xy;
        let hd = length(delta);
        let rad = 1.55;
        if (hd < rad) {
            let push = ((rad - hd) / rad) * ((rad - hd) / rad) * g.hand_active;
            let out_dir = delta / max(hd, 0.001);
            pos = vec3<f32>(pos.x + out_dir.x * push * 0.28,
                pos.y + out_dir.y * push * 0.28,
                pos.z + push * 1.10);
        }
    }
    if (g.gesture_grip > 0.001) {
        let grip = clamp(g.gesture_grip, 0.0, 1.0);
        let grip_wave = 0.5 + 0.5 * sin(g.time * 2.2 + vin.rand * 6.2831);
        let grip_scale = mix(1.0, 0.66 + grip_wave * 0.035, grip);
        pos = vec3<f32>(pos.x * grip_scale, pos.y * grip_scale,
            pos.z + grip * (0.18 + g.bass * 0.22 + grip_wave * 0.10));
    }

    // ---- generic scatter / twist (original lines 889-897) ------------------
    if (g.scatter > 0.001) {
        let jdir = vec2<f32>(cos(vin.rand * 6.2831), sin(vin.rand * 6.2831));
        let sc = g.scatter * (0.05 + g.treble * 0.10);
        pos = vec3<f32>(pos.x + jdir.x * sc, pos.y + jdir.y * sc, pos.z);
    }
    if (g.twist > 0.001 && g.preset < 0.5) {
        // Keep the previous Rust port's silk twist direction/behaviour.
        let ta = g.twist * pos.z * 0.6;
        let cs = cos(ta);
        let sn = sin(ta);
        pos = vec3<f32>(pos.x * cs - pos.y * sn, pos.x * sn + pos.y * cs, pos.z);
    }

    // ---- shared colour treatment (original lines 899-910) ------------------
    let vinyl_hi = smoothstep(1.08, 1.55, g.cover_res)
        * step(3.5, g.preset) * (1.0 - step(4.5, g.preset));
    let edge_boost_raw = g.edge_enabled * edge_val * mix(1.0, 0.42, vinyl_hi);
    let source_lum = dot(max(color, vec3<f32>(0.0)), LUM);
    let black_guard = 1.0 - smoothstep(0.025, 0.115, source_lum);
    let v_edge_boost = edge_boost_raw * select(1.0, 0.22, g.preset > 3.5) * (1.0 - black_guard);
    color = pow(max(color, vec3<f32>(0.0)), vec3<f32>(1.0 / max(0.35, g.color_boost)));
    let edge_color_mix = edge_boost_raw * select(0.50, 0.20, g.preset > 3.5) * (1.0 - black_guard);
    color = mix(color, color + vec3<f32>(0.20), edge_color_mix);
    let tint_lum = max(max(color.r, color.g), color.b);
    let tinted = g.tint.rgb * max(0.24, tint_lum * 1.12);
    color = mix(color, tinted, clamp(g.tint_strength, 0.0, 1.0) * (1.0 - black_guard));

    // ---- brightness / ripple (original lines 912-925) ----------------------
    var bright = 0.82 + max_ripple_amp * 0.55 + g.bass * 0.10
        + edge_boost_raw * 0.30 + g.energy * 0.05 + g.burst * 0.40;
    if (g.preset > 4.5) {
        bright = 0.94 + max_ripple_amp * 0.34 + g.bass * 0.020
            + g.energy * 0.026 + g.burst * 0.025;
        if (g.preset > 8.5) {
            bright = 0.86 + max_ripple_amp * 0.52 + g.energy * 0.045 + g.beat * 0.055;
        }
    } else if (g.preset > 3.5) {
        bright = 0.94 + max_ripple_amp * 0.64 + g.bass * 0.08
            + edge_boost_raw * 0.12 + g.energy * 0.05 + g.beat * 0.16 + g.burst * 0.16;
    }
    let ripple = clamp(max_ripple_amp * 1.5, 0.0, 1.0);
    if (g.has_depth > 0.5 && g.preset < 0.5) {
        let bg_mul = mix(1.0, 0.55, g.bg_fade * (1.0 - fg_mask));
        bright = bright * bg_mul;
    }
    bright = bright + g.gesture_grip * 0.22;

    // ---- group rotation (original `particles.rotation`, drag spin) --------
    // Three.js Euler order 'XYZ' composes R = Rx * Ry * Rz, i.e. a vector is
    // first rotated about Z (unused here), then Y, then X.
    if (abs(g.particle_spin.x) > 0.00001 || abs(g.particle_spin.y) > 0.00001) {
        let cy = cos(g.particle_spin.y);
        let sy = sin(g.particle_spin.y);
        pos = vec3<f32>(pos.x * cy + pos.z * sy, pos.y, -pos.x * sy + pos.z * cy);
        let cx = cos(g.particle_spin.x);
        let sx = sin(g.particle_spin.x);
        pos = vec3<f32>(pos.x, pos.y * cx - pos.z * sx, pos.y * sx + pos.z * cx);
    }

    // ---- instanced-quad point size (original lines 957-975) ----------------
    var clip = g.view_proj * vec4<f32>(pos, 1.0);
    let depth_size = 36.0 / max(0.5, clip.w);
    let audio_boost = 1.0 + max_ripple_amp * 0.7 + edge_boost_raw * 0.55
        + g.beat * 0.30 + g.burst * 0.5;
    var sz = clamp(depth_size * audio_boost, 1.05, 4.95);
    if (g.preset > 4.5) {
        let flow_drive = g.bass * 0.070 + g.mid * 0.046 + g.treble * 0.060
            + g.burst * 0.090 + g.beat * 0.055;
        sz = clamp(depth_size * (1.05 + flow_drive), 1.00, 5.45);
        if (g.preset > 8.5) {
            let authored_drive = g.bass * 0.10 + g.mid * 0.08 + g.treble * 0.12 + g.beat * 0.10;
            sz = clamp(depth_size * (0.98 + authored_drive), 1.00, 4.85);
        }
    } else if (g.preset > 3.5) {
        let ring_drive = g.bass * 0.30 + g.mid * 0.18 + g.treble * 0.22 + g.beat * 0.30;
        sz = clamp(depth_size * (0.90 + ring_drive * 0.62), 1.05, 3.90);
    }
    let sz_px = sz * g.pixel * g.point_scale;

    let offset = corner * (sz_px * 2.0 / max(g.resolution, vec2<f32>(1.0, 1.0))) * clip.w;
    clip = vec4<f32>(clip.x + offset.x, clip.y + offset.y, clip.z, clip.w);

    var vout: VsOut;
    vout.clip = clip;
    vout.color = color;
    vout.bright = bright;
    vout.alpha = v_alpha;
    vout.source_lum = source_lum;
    vout.corner = corner;
    vout.edge_boost = v_edge_boost;
    vout.ripple = ripple;
    return vout;
}

@fragment
fn fs_main(fin: VsOut) -> @location(0) vec4<f32> {
    let uv = fin.corner + vec2<f32>(0.5, 0.5);
    let tex = textureSample(t_dot, s_tex, uv);
    if (tex.a < 0.02) {
        discard;
    }
    var col = fin.color * fin.bright;
    col = mix(col, col * 1.3 + vec3<f32>(0.05), fin.edge_boost * 0.35);
    col = mix(col, col * 1.2, fin.ripple * 0.4);
    let keep_black = 1.0 - smoothstep(0.025, 0.115, fin.source_lum);
    let non_black = 1.0 - keep_black;
    let dot_dist = length(fin.corner) * 2.0;
    let readable_rim = smoothstep(0.44, 0.94, dot_dist)
        * (1.0 - smoothstep(0.94, 1.08, dot_dist)) * tex.a;
    let out_lum = dot(col, LUM);
    let light_particle = smoothstep(0.50, 0.82, out_lum) * non_black;
    let dark_particle = (1.0 - smoothstep(0.20, 0.50, out_lum)) * non_black;
    let adapt = clamp(g.backdrop_adapt, 0.0, 1.0);
    if (adapt > 0.001) {
        col = mix(col, vec3<f32>(0.0), readable_rim * light_particle * (0.38 + adapt * 0.30));
        col = mix(col, vec3<f32>(1.0), readable_rim * dark_particle * (0.20 + adapt * 0.12));
    }
    col = clamp(col, vec3<f32>(0.0), vec3<f32>(1.6));
    return vec4<f32>(col, tex.a * g.alpha * g.particle_dim * fin.alpha);
}
