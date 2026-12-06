// 3D Gaussian Splatting Instanced Ellipsoid Rasterization Shader (WGSL)
// Evaluates 2D projected elliptical Gaussian falloff exp(-0.5 * x^T * Sigma_inv * x) with premultiplied alpha.

struct SplatCamera {
    view: mat4x4<f32>,
    proj: mat4x4<f32>,
    viewport_focal: vec4<f32>, // width, height, fx, fy
};

struct SplatQuadOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv_offset: vec2<f32>,
    @location(1) color_alpha: vec4<f32>,
    @location(2) conic: vec3<f32>, // inverse 2D covariance (a, b, c)
};

@group(0) @binding(0) var<uniform> cam: SplatCamera;

// Per-instance pre-projected / depth-sorted splat attributes
struct SplatInstance {
    @location(0) center_world: vec3<f32>,
    @location(1) color_alpha: vec4<f32>,
    @location(2) conic_radius: vec4<f32>, // xyz = inv_cov2d (xx, xy, yy), w = pixel radius
};

@vertex
fn vs_splat(@builtin(vertex_index) vid: u32, inst: SplatInstance) -> SplatQuadOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0)
    );
    let corner = corners[vid % 6u];
    let view_pos = cam.view * vec4<f32>(inst.center_world, 1.0);
    let clip_center = cam.proj * view_pos;

    let radius_px = inst.conic_radius.w;
    let ndc_offset = vec2<f32>(
        corner.x * radius_px * 2.0 / max(cam.viewport_focal.x, 1.0),
        corner.y * radius_px * 2.0 / max(cam.viewport_focal.y, 1.0)
    );

    var out: SplatQuadOut;
    out.clip_pos = vec4<f32>(
        clip_center.x + ndc_offset.x * clip_center.w,
        clip_center.y + ndc_offset.y * clip_center.w,
        clip_center.z,
        clip_center.w
    );
    out.uv_offset = corner * radius_px;
    out.color_alpha = inst.color_alpha;
    out.conic = inst.conic_radius.xyz;
    return out;
}

@fragment
fn fs_splat(in: SplatQuadOut) -> @location(0) vec4<f32> {
    let d = in.uv_offset;
    let power = -0.5 * (in.conic.x * d.x * d.x + 2.0 * in.conic.y * d.x * d.y + in.conic.z * d.y * d.y);
    if (power > 0.0 || power < -4.5) {
        discard;
    }
    let alpha = min(0.99, in.color_alpha.a * exp(power));
    if (alpha < 1.0 / 255.0) {
        discard;
    }
    return vec4<f32>(in.color_alpha.rgb * alpha, alpha);
}
