// Requiem skull point cloud, ported from
// public/js/modules/02-visual/01-float-skull-backcover.js.
struct Globals {
    view_proj: mat4x4<f32>,
    time: f32,
    bass: f32,
    beat: f32,
    intensity: f32,
    opacity: f32,
    point_scale: f32,
    pixel: f32,
    jaw_open: f32,
    resolution: vec2<f32>,
    _pad0: f32,
    _pad1: f32,
    tint: vec4<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var t_dot: texture_2d<f32>;
@group(0) @binding(2) var s_dot: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) kind: f32,
    @location(2) seed: f32,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec3<f32>,
    @location(1) alpha: f32,
    @location(2) corner: vec2<f32>,
};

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

    let bone_kind = fract(in.kind);
    let seed = fract(in.seed * 0.0137);
    let dental = step(1.0, in.kind);

    // Model transform: scale 2.34, rotate X -0.26, translate (0, 0.22, 0.10).
    var p = in.pos * 2.34;
    let cr = cos(-0.26);
    let sr = sin(-0.26);
    p = vec3<f32>(p.x, p.y * cr - p.z * sr, p.y * sr + p.z * cr);
    p += vec3<f32>(0.0, 0.22, 0.10);

    // Jaw hinge and opening.
    if (in.kind >= 1.0) {
        let hinge = vec2<f32>(-0.45, 0.18) * 2.34;
        var rel = p.yz - hinge;
        let a = -g.jaw_open * 0.52;
        let ca = cos(a);
        let sa = sin(a);
        rel = vec2<f32>(rel.x * ca - rel.y * sa, rel.x * sa + rel.y * ca);
        p = vec3<f32>(p.x, rel.x + hinge.x, rel.y + hinge.y);
    }

    let n = normalize(vec3<f32>(p.x * 0.82, p.y * 0.68, p.z * 1.22 + 0.16));
    let key = pow(max(dot(n, normalize(vec3<f32>(-0.48, 0.64, 0.60))), 0.0), 1.18);
    let low = pow(max(dot(n, normalize(vec3<f32>(-0.10, -0.78, 0.34))), 0.0), 1.34) * 0.10;
    let fill = max(dot(n, normalize(vec3<f32>(0.36, -0.04, 0.64))), 0.0) * 0.055;
    let rim = pow(max(dot(n, normalize(vec3<f32>(0.88, 0.18, -0.44))), 0.0), 2.50)
        * (0.24 + g.beat * 0.20);
    var light = 0.115 + key * 1.02 + low + fill + rim
        + dental * 0.20 + bone_kind * 0.07 + g.intensity * 0.14 + g.beat * 0.22;
    light = clamp(light, 0.05, 1.65);

    let bone_a = vec3<f32>(0.72, 0.68, 0.60);
    let bone_b = vec3<f32>(1.0, 0.96, 0.85);
    var color = mix(bone_a, bone_b, clamp(bone_kind * 0.7 + seed * 0.3, 0.0, 1.0)) * light;
    let tinted = g.tint.rgb * max(0.24, light * 0.85);
    color = mix(color, tinted, clamp(g.tint.a, 0.0, 1.0) * 0.55);

    let clip = g.view_proj * vec4<f32>(p, 1.0);
    let dist = max(0.35, clip.w);
    let sz = (0.035 + bone_kind * 0.026)
        * (0.84 + 0.22 + light * 0.13 + g.beat * 0.18)
        * g.pixel * clamp(g.point_scale, 0.48, 2.35) * 128.0 / dist;
    let sz_px = clamp(sz, 0.95, 7.60);
    let offset = corner * (sz_px * 2.0 / max(g.resolution, vec2<f32>(1.0, 1.0))) * clip.w;

    var out: VsOut;
    out.clip = vec4<f32>(clip.x + offset.x, clip.y + offset.y, clip.z, clip.w);
    out.color = color;
    out.alpha = clamp(g.opacity * (0.78 + g.intensity * 0.18), 0.56, 1.0);
    out.corner = corner;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let uv = in.corner + vec2<f32>(0.5, 0.5);
    let tex = textureSample(t_dot, s_dot, uv);
    if (tex.a < 0.02) {
        discard;
    }
    return vec4<f32>(clamp(in.color, vec3<f32>(0.0), vec3<f32>(1.8)), tex.a * in.alpha);
}
