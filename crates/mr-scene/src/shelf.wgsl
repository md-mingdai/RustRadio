// Textured shelf quad: playlist cards, the detail panel and its rows.
// The CPU canvases (`ShelfCanvas`) already carry the glass fill, borders,
// text and cover art; the shader only projects the quad and applies the
// per-quad opacity.

struct QuadUniform {
    model: mat4x4<f32>,
    // rgb tint (white), a = opacity
    tint: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: QuadUniform;
@group(1) @binding(0) var t_ex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct VsIn {
    @location(0) pos: vec2<f32>,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(v: VsIn) -> VsOut {
    var o: VsOut;
    o.clip_pos = u.model * vec4<f32>(v.pos, 0.0, 1.0);
    // The scene composites V-flipped relative to the raster (see
    // lyrics.wgsl), so sample the canvas texture upside-down.
    o.uv = vec2<f32>(v.pos.x + 0.5, 0.5 - v.pos.y);
    return o;
}

@fragment
fn fs_main(v: VsOut) -> @location(0) vec4<f32> {
    let c = textureSample(t_ex, samp, v.uv);
    let a = c.a * u.tint.a;
    return vec4<f32>(c.rgb * u.tint.rgb, a);
}
