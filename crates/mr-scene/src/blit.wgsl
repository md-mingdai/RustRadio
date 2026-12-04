// Scene blit with the window's rounded-corner mask.
//
// The original runs a transparent Electron window and clips its shell with
// `clip-path: inset(0 round 34px)` (index.css:489). The native equivalent is
// a transparent viewport plus this pass: the scene is written with REPLACE
// blending, so forcing alpha to zero outside the rounded rectangle leaves the
// corners fully transparent while the compositor keeps the rest opaque.

struct BlitUniform {
    // xy: target size in physical pixels, z: corner radius px, w: unused
    params: vec4<f32>,
};

@group(0) @binding(0) var t_scene: texture_2d<f32>;
@group(0) @binding(1) var s_scene: sampler;
@group(0) @binding(2) var<uniform> u: BlitUniform;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) px: vec2<f32>,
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
    // WebGPU texture row 0 is the top row, NDC +Y is the top edge.
    out.uv = vec2<f32>(xy.x * 0.5 + 0.5, 0.5 - xy.y * 0.5);
    out.px = vec2<f32>(
        (xy.x * 0.5 + 0.5) * u.params.x,
        (0.5 - xy.y * 0.5) * u.params.y,
    );
    return out;
}

fn sd_round_rect(p: vec2<f32>, half: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - half + vec2<f32>(r, r);
    return length(max(q, vec2<f32>(0.0, 0.0))) - r + min(max(q.x, q.y), 0.0);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let col = textureSample(t_scene, s_scene, in.uv);
    let size = u.params.xy;
    let radius = clamp(u.params.z, 0.0, min(size.x, size.y) * 0.5);
    if (radius < 0.5) {
        return col;
    }
    let d = sd_round_rect(in.px - size * 0.5, size * 0.5, radius);
    // 1 px anti-aliased edge: 1 inside, 0 outside.
    let inside = 1.0 - smoothstep(-0.5, 0.5, d);
    return vec4<f32>(col.rgb, col.a * inside);
}
