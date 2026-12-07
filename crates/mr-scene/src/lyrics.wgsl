// WGSL port of the lyric row material from
// `public/js/modules/02-visual/11-lyrics-shaders.js` (makeLyricShaderMaterial)
// plus the simple textured material used for translation rows, readability
// halos and row glow quads (makeLyricBackfaceReadableMaterial in
// `12-lyrics-row-layers.js`).
//
// The row texture is a single-channel alpha mask generated on the CPU by
// `text.rs` + `lyrics.rs` (same role as the original Canvas2D mask/glow/
// legibility canvases). Karate sweep, glitch slices, chromatic aberration,
// solar bloom and the shimmer line all follow the original GLSL constants.
//
// Project WGSL constraints honoured here: no swizzle assignment, `var` for
// mutated locals, no vector+scalar additions, explicit-LOD sampling only.

struct LyricUniform {
    view_proj: mat4x4<f32>,
    model: mat4x4<f32>,
    base_color: vec4<f32>,
    hi_color: vec4<f32>,
    glow_color: vec4<f32>,
    solar_color: vec4<f32>,
    // time, progress, text_min, text_max
    p0: vec4<f32>,
    // opacity, feather, solar, sweep
    p1: vec4<f32>,
    // shimmer, glitch, glitch_slice, glitch_chroma
    p2: vec4<f32>,
    // glitch_rate, glitch_seed, glitch_burst, edge_boost
    p3: vec4<f32>,
    // active_mix, displace, _pad0, _pad1
    p4: vec4<f32>,
    grad_top: vec4<f32>,
    grad_mid: vec4<f32>,
    grad_low: vec4<f32>,
    // glow_opacity, glow_beat, readability_opacity, gradient_mix
    p5: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: LyricUniform;
@group(0) @binding(1) var t_mask: texture_2d<f32>;
@group(0) @binding(2) var t_read: texture_2d<f32>;
@group(0) @binding(3) var t_glow: texture_2d<f32>;
@group(0) @binding(4) var samp: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

// Grid mesh displacement: a slow liquid wobble (the original moved whole
// planes on the CPU; the tiny per-vertex ripple restores the "displaced grid"
// feel without disturbing the karaoke UVs).
@vertex
fn vs_main(v: VsIn) -> VsOut {
    var p = v.pos;
    let t = u.p0.x;
    let displace = u.p4.y;
    p.z += (sin(p.x * 5.3 + t * 0.9) * 0.006 + sin(p.y * 7.1 + t * 1.3) * 0.004) * displace;
    p.x += sin(p.y * 9.7 + t * 1.7) * 0.002 * displace;
    var result: VsOut;
    result.clip_pos = u.view_proj * u.model * vec4<f32>(p, 1.0);
    // The scene composites V-flipped relative to the raster (verified with
    // the CI corner marker), so sample the row texture upside-down.
    result.uv = vec2<f32>(v.uv.x, 1.0 - v.uv.y);
    return result;
}

fn hash11(n: f32) -> f32 {
    return fract(sin(n) * 43758.5453123);
}

fn hash22(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453123);
}

// Full karaoke material: mask alpha, sweep fill, additive edge glow, glitch
// slices with chromatic aberration and solar bloom.
@fragment
fn fs_row(v: VsOut) -> @location(0) vec4<f32> {
    let uv = v.uv;

    let glitch = u.p2.y;
    let glitch_slice = u.p2.z;
    let glitch_chroma = u.p2.w;
    let glitch_rate = u.p3.x;
    let glitch_seed = u.p3.y;
    let glitch_burst = u.p3.z;

    let slice_rows = mix(16.0, 38.0, clamp(glitch_slice / 1.4, 0.0, 1.0));
    let slice_row = floor((uv.y + hash11(glitch_seed) * 0.035) * slice_rows);
    let time_slot = floor(
        u.p0.x * mix(7.0, 24.0, clamp(glitch_rate / 2.2, 0.0, 1.0))
            + hash11(glitch_seed * 1.37) * 5.0,
    );
    let row_rnd = hash22(vec2<f32>(slice_row + glitch_seed, time_slot));
    let phase_rnd = hash22(vec2<f32>(time_slot + glitch_seed * 0.71, slice_row * 3.17));
    let glitch_gate = smoothstep(0.74, 0.99, row_rnd + glitch_burst * 0.28) * step(0.001, glitch);
    var glitch_dir = 1.0;
    if (hash22(vec2<f32>(slice_row * 5.11, time_slot + glitch_seed)) < 0.5) {
        glitch_dir = -1.0;
    }
    let micro = hash22(vec2<f32>(floor(uv.x * 19.0) + slice_row, time_slot * 1.31 + glitch_seed));
    let glitch_wave = (phase_rnd * 2.0 - 1.0) * (0.55 + micro * 0.95);
    let glitch_width = (0.0020 + row_rnd * row_rnd * 0.0085) * (0.55 + glitch_burst * 1.85);
    let sample_uv = uv + vec2<f32>(
        glitch_gate * glitch_dir * glitch_wave * glitch * glitch_slice * glitch_width,
        0.0,
    );

    let mask = textureSampleLevel(t_mask, samp, sample_uv, 0.0).r;
    if (mask < 0.01) {
        discard;
    }

    let active_mix = clamp(u.p4.x, 0.0, 1.0);
    let progress = u.p0.y;
    let text_min = u.p0.z;
    let text_max = u.p0.w;
    let feather = u.p1.y;
    let denom = max(0.001, text_max - text_min);
    let p = clamp((uv.x - text_min) / denom, 0.0, 1.0);
    let filled = (1.0 - smoothstep(progress, progress + feather, p)) * active_mix;
    let edge = (1.0 - smoothstep(0.0, feather * 2.8, abs(p - progress))) * active_mix;

    let sweep = u.p1.w;
    let sweep_phase = fract(u.p0.x * (0.28 + sweep * 0.10));
    let sweep_line = (1.0
        - smoothstep(0.0, 0.080, abs((uv.x + uv.y * 0.42) - (sweep_phase * 1.42 - 0.18))))
        * active_mix;
    let fine_line = pow(
        max(0.0, sin((uv.x - uv.y * 0.18 + u.p0.x * 0.82) * 42.0)),
        24.0,
    ) * u.p2.x * active_mix;

    let chroma_offset = (0.0028 + phase_rnd * 0.0048 + glitch_burst * 0.0038)
        * glitch * glitch_chroma;
    let chroma_r = textureSampleLevel(
        t_mask,
        samp,
        sample_uv + vec2<f32>(chroma_offset * glitch_dir, 0.0),
        0.0,
    ).r;
    let chroma_b = textureSampleLevel(
        t_mask,
        samp,
        sample_uv - vec2<f32>(chroma_offset * glitch_dir, 0.0),
        0.0,
    ).r;

    // Vertical gradient from the 2D stage CSS (`index.css:16542-16560`);
    // the 3D material in the reference has no gradient, so this is the
    // documented egui/scene equivalent of `background-clip: text`.
    let gy = clamp((uv.y - 0.16) / 0.58, 0.0, 1.0);
    var grad = mix(u.grad_top.rgb, u.grad_mid.rgb, smoothstep(0.0, 0.55, gy));
    grad = mix(grad, u.grad_low.rgb, smoothstep(0.55, 1.0, gy));
    var color = mix(grad, u.hi_color.rgb, filled * 0.35);
    color = color + u.glow_color.rgb * edge * 0.14 * u.p3.w;
    color = color + u.solar_color.rgb * sweep_line * sweep * (0.12 + filled * 0.30);
    color = color + u.glow_color.rgb * fine_line * (0.08 + filled * 0.18);
    color = color
        + vec3<f32>(chroma_r, mask * 0.18, chroma_b)
            * glitch_gate * glitch * glitch_chroma * active_mix
            * (0.20 + glitch_burst * 0.22);

    let solar = u.p1.z;
    color = mix(color, color + u.solar_color.rgb * 0.34, solar * active_mix * (0.25 + filled * 0.45));
    color = color + u.solar_color.rgb * edge * solar * 0.22;

    let lum = dot(color, vec3<f32>(0.299, 0.587, 0.114));
    color = color + vec3<f32>(max(0.0, 0.30 - lum));

    let alpha = max(mask, max(chroma_r, chroma_b) * glitch_gate * glitch * (0.30 + glitch_burst * 0.32));
    return vec4<f32>(color, alpha * u.p1.x);
}

// Plain mask material (translation rows): solid colour modulated by mask alpha.
@fragment
fn fs_plain(v: VsOut) -> @location(0) vec4<f32> {
    let uv = v.uv;
    let mask = textureSampleLevel(t_mask, samp, uv, 0.0).r;
    return vec4<f32>(u.base_color.rgb, mask * u.p1.x);
}

// Legibility halo (the original readability canvas: soft white/dark strokes).
@fragment
fn fs_read(v: VsOut) -> @location(0) vec4<f32> {
    let uv = v.uv;
    let halo = textureSampleLevel(t_read, samp, uv, 0.0).r;
    return vec4<f32>(vec3<f32>(1.0), halo * u.p5.z);
}

// Procedural solar bloom behind the current line (the original "sun"
// bloom layer: exp radial core + wide halo, additive, masked at the quad
// edges so the plane never shows a rectangular boundary).
@fragment
fn fs_sun(v: VsOut) -> @location(0) vec4<f32> {
    let uv = v.uv;
    let c = vec2<f32>((uv.x - 0.5) * 1.35, (uv.y - 0.54) * 0.92);
    let d = length(c);
    let core = exp(-d * d * 90.0);
    let halo = exp(-d * 5.2) * 0.5;
    let edge = smoothstep(0.0, 0.16, uv.x) * smoothstep(0.0, 0.16, 1.0 - uv.x)
        * smoothstep(0.0, 0.20, uv.y) * smoothstep(0.0, 0.20, 1.0 - uv.y);
    let amount = (core + halo) * edge * u.p1.z;
    return vec4<f32>(u.solar_color.rgb * amount, amount);
}

// Additive glow quad (row glow texture, or the sun bloom in the original).
// Premultiplied: rgb already carries the glow falloff so the One/One blend
// adds nothing where the texture is black (the whole plane must not lighten).
@fragment
fn fs_glow(v: VsOut) -> @location(0) vec4<f32> {
    let uv = v.uv;
    let glow = textureSampleLevel(t_glow, samp, uv, 0.0).r;
    let amount = glow * u.p5.x * (1.0 + u.p5.y * 0.46);
    return vec4<f32>(u.base_color.rgb * amount, amount);
}
