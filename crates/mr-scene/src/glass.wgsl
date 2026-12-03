// Liquid-glass panel material, a WGSL port of Mineradio's
// `mineradio-control-glass-filter` SVG filter chain
// (public/index.html:1214-1299) plus the `--saved-panel-glass-*` tokens
// (public/css/index.css:409-421).
//
// The original stacks `backdrop-filter: url(#…glass-filter)` on the player
// bar, search box, search pills and the account pill. That filter:
//   1. samples the backdrop through a displacement map (feImage + feDisplacementMap,
//      R = horizontal, B = vertical, scales 180/170/160),
//   2. offsets the three channels apart (feOffset dx -90 ± chroma spread),
//   3. screens them back together (feBlend mode=screen) and applies a 0.5px blur.
// Under that sits a 12px blur with saturate(1.8) brightness(1.16) and a 10%
// black wash.
//
// The displacement map itself (`generateControlGlassDisplacementMap`) is a
// rounded-rect lens: R ramps left→right, B ramps bottom→top mixed with
// `difference`, and the centre is flattened to 0.5 grey with an 11px blur, so
// only the rim refracts. This shader rebuilds that map analytically (the CPU
// never has to upload a texture) and applies the same channel pipeline to the
// blurred scene texture.

struct GlassUniform {
    // xy: rect min in pixels, zw: rect size in pixels
    rect: vec4<f32>,
    // xy: full surface size in pixels, z: corner radius, w: chroma spread px
    params: vec4<f32>,
    // rgb: glass wash colour, a: glass wash alpha
    wash: vec4<f32>,
    // x: saturate, y: brightness, z: rim highlight strength,
    // w: extra backdrop blur radius in px (0 = the sharp SVG-filter look)
    tone: vec4<f32>,
    // x: element opacity (the original `#bottom-bar.visible { opacity:.91 }`),
    // yzw: unused
    misc: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: GlassUniform;
@group(0) @binding(1) var t_blur: texture_2d<f32>;
@group(0) @binding(2) var s_blur: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    // Two triangles covering the glass rect, in clip space.
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
    );
    let c = corners[vi];
    let px = u.rect.xy + c * u.rect.zw;
    let ndc = vec2<f32>(
        px.x / max(u.params.x, 1.0) * 2.0 - 1.0,
        1.0 - px.y / max(u.params.y, 1.0) * 2.0,
    );
    var out: VsOut;
    out.pos = vec4<f32>(ndc, 0.0, 1.0);
    out.local = c;
    return out;
}

fn hash21(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2<f32>(123.34, 456.21));
    q = q + vec2<f32>(dot(q, q + 45.32));
    return fract(q.x * q.y);
}

// Signed distance to a rounded rectangle (negative inside).
fn sd_round_rect(p: vec2<f32>, half: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - half + vec2<f32>(r, r);
    let outside = length(max(q, vec2<f32>(0.0, 0.0))) - r;
    let inside = min(max(q.x, q.y), 0.0);
    return outside + inside;
}

// Rebuild of `generateControlGlassDisplacementMap`: returns (R, B) in 0..1.
fn displacement(local: vec2<f32>, size: vec2<f32>, radius: f32) -> vec2<f32> {
    // R ramps left -> right, B ramps bottom -> top (the original's blue layer
    // is `mix-blend-mode: difference` over black, so it equals the ramp).
    var r = local.x;
    var b = 1.0 - local.y;
    // The lens: the centre is flattened to 0.5 grey (the blurred inner rect),
    // leaving refraction only near the rim. Original:
    // `edge = min(w, h) * (0.07 * 0.5)`.
    let edge = min(size.x, size.y) * 0.035;
    let inner = max(vec2<f32>(1.0, 1.0), size - vec2<f32>(edge, edge) * 2.0);
    let centre = vec2<f32>(0.5, 0.5);
    let p = (local - 0.5) * size;
    let inner_radius = clamp(radius, 0.0, min(inner.x, inner.y) * 0.5);
    let d = sd_round_rect(p, inner * 0.5, inner_radius);
    // 11px blur approximated by a smoothstep over the rim band.
    let flatten = 1.0 - smoothstep(-edge, edge, d);
    r = mix(r, centre.x, flatten);
    b = mix(b, centre.y, flatten);
    return vec2<f32>(r, b);
}

// Converts a blur radius in px to UV units on the full-resolution backdrop.
fn px_scale_soft(surface: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(1.0 / max(surface.x, 1.0), 1.0 / max(surface.y, 1.0));
}

fn tone_map(c0: vec3<f32>) -> vec3<f32> {
    let luma = dot(c0, vec3<f32>(0.2126, 0.7152, 0.0722));
    return mix(vec3<f32>(luma, luma, luma), c0, u.tone.x) * u.tone.y;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let size = max(u.rect.zw, vec2<f32>(1.0, 1.0));
    let half_size = size * 0.5;
    let radius = clamp(u.params.z, 0.0, min(half_size.x, half_size.y));
    let p = (in.local - 0.5) * size;
    let d_rim = sd_round_rect(p, half_size, radius);
    if (d_rim > 0.0) {
        discard;
    }
    // Blurred backdrop, in surface UV space (texture row 0 is the top row).
    let surface = max(u.params.xy, vec2<f32>(1.0, 1.0));
    let px = u.rect.xy + in.local * size;
    let uv = vec2<f32>(px.x / surface.x, px.y / surface.y);

    // Panels that the original renders with a plain `blur(22..40px)` (search
    // results, toasts, the playlist panel) get a wide spiral blur here; the
    // SVG-filter panels (player bar, search box, pills) stay sharp.
    let soft = u.tone.w;
    if (soft > 0.5) {
        // CSS `blur(Npx)` is a Gaussian with sigma = N, so the tap spiral has
        // to reach about 2.6 sigma to cover the kernel's tail.
        var acc = textureSampleLevel(t_blur, s_blur, uv, 0.0).rgb;
        let r = soft * 2.6 * px_scale_soft(surface);
        for (var i = 0; i < 16; i = i + 1) {
            let a = f32(i) * 2.39996323;              // golden angle
            let d = sqrt((f32(i) + 0.5) / 16.0);
            let off = vec2<f32>(cos(a), sin(a)) * d * r;
            acc = acc + textureSampleLevel(t_blur, s_blur, uv + off, 0.0).rgb;
        }
        var col = acc / 17.0;
        col = tone_map(col);
        col = mix(col, u.wash.rgb, u.wash.a);
        let rim = 1.0 - smoothstep(0.0, 2.0, -d_rim);
        let glow = exp(d_rim / 5.0) * 0.15;
        let white = vec3<f32>(1.0, 1.0, 1.0);
        col = mix(col, white, clamp(rim * 0.35 + glow, 0.0, 1.0) * u.tone.z);
        return vec4<f32>(col, u.misc.x);
    }

    let disp = displacement(in.local, size, radius);
    let spread = u.params.w;
    let vspread = spread * 0.08;
    // Faithful rebuild of the SVG chain:
    //   feDisplacementMap scale = 180/170/160  -> shift = (map - 0.5) * scale
    //   feOffset dx = -90 ∓ spread, dy = ∓vspread
    //   feMerge(SourceGraphic, shifted) -> feBlend mode = screen
    // The -90px ghost is what gives the original its star-field colour
    // speckle inside the bar; the displacement map is flat 0.5 in the centre,
    // so the ghost only refracts where the rim lens bends the backdrop.
    let px_scale = vec2<f32>(1.0 / surface.x, 1.0 / surface.y);
    let lens = disp - vec2<f32>(0.5, 0.5);           // zero in the flat centre
    // Output(x) samples input at `x + scale*(map-0.5) - dx` (feOffset moves the
    // layer by dx, so a negative dx pulls samples from the right).
    let o_r = vec2<f32>(lens.x * 180.0 + 90.0 + spread, lens.y * 180.0 + vspread);
    let o_g = vec2<f32>(lens.x * 170.0 + 90.0, lens.y * 170.0);
    let o_b = vec2<f32>(lens.x * 160.0 + 90.0 - spread, lens.y * 160.0 - vspread);

    let straight = textureSampleLevel(t_blur, s_blur, uv, 0.0);
    let r = textureSampleLevel(t_blur, s_blur, uv + o_r * px_scale, 0.0).r;
    let g = textureSampleLevel(t_blur, s_blur, uv + o_g * px_scale, 0.0).g;
    let b = textureSampleLevel(t_blur, s_blur, uv + o_b * px_scale, 0.0).b;
    // Per-channel `screen(source, shifted)`.
    let src = straight.rgb;
    let shifted = vec3<f32>(r, g, b);
    var col = 1.0 - (1.0 - src) * (1.0 - shifted);
    col = tone_map(col);
    // 10% black wash, like `--saved-panel-glass-bg: rgba(0,0,0,.10)`.
    col = mix(col, u.wash.rgb, u.wash.a);

    // Rim highlight: `inset 0 0 2px 1px rgba(255,255,255,.35)` plus the
    // 10px soft glow, driven by the SDF distance.
    let rim = 1.0 - smoothstep(0.0, 2.0, -d_rim);
    let glow = exp(d_rim / 5.0) * 0.15;
    let white = vec3<f32>(1.0, 1.0, 1.0);
    col = mix(col, white, clamp(rim * 0.35 + glow, 0.0, 1.0) * u.tone.z);

    // A whisper of grain so flat backdrops do not band (original has none on
    // glass; this stays at 0.6% and is screen-blended).
    let n = (hash21(px) - 0.5) * 0.012;
    col = col + vec3<f32>(n, n, n);

    return vec4<f32>(col, u.misc.x);
}
