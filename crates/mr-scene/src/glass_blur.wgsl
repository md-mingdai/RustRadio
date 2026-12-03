// Two-pass separable Gaussian blur used by the liquid-glass panels.
// `dir` = (1,0) blurs horizontally, (0,1) vertically; `texel` is 1/size.

struct BlurUniform {
    dir: vec2<f32>,
    texel: vec2<f32>,
};

@group(0) @binding(0) var<uniform> u: BlurUniform;
@group(0) @binding(1) var t_in: texture_2d<f32>;
@group(0) @binding(2) var s_in: sampler;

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
    out.uv = vec2<f32>(xy.x * 0.5 + 0.5, 0.5 - xy.y * 0.5);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // 9-tap Gaussian (sigma ≈ 2.2 texels), offsets in texels.
    var w = array<f32, 5>(0.227027, 0.194594, 0.121622, 0.054054, 0.016216);
    var acc = textureSampleLevel(t_in, s_in, in.uv, 0.0).rgb * w[0];
    for (var i = 1; i < 5; i = i + 1) {
        let o = u.dir * u.texel * f32(i) * 2.0;
        acc = acc + textureSampleLevel(t_in, s_in, in.uv + o, 0.0).rgb * w[i];
        acc = acc + textureSampleLevel(t_in, s_in, in.uv - o, 0.0).rgb * w[i];
    }
    return vec4<f32>(acc, 1.0);
}
