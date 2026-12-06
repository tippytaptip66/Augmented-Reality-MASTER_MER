// 3D Gaussian Splatting GPU Compute Preprocessor (WGSL)
// Projects 3D Gaussians (position, rotation quat, scale, color, opacity) into 2D covariance conics and depth keys.

struct Params {
    view: mat4x4<f32>,
    proj: mat4x4<f32>,
    viewport_focal: vec4<f32>, // width, height, fx, fy
    num_splats: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
};

struct RawSplat {
    pos_opacity: vec4<f32>,  // xyz = position, w = opacity [0..1]
    rot_quat: vec4<f32>,     // xyzw unit quaternion
    scale_pad: vec4<f32>,    // xyz linear scale
    color_rgb: vec4<f32>,    // rgb DC color
};

struct ProjectedSplat {
    center_world: vec4<f32>, // xyz = world pos, w = view depth (-view_pos.z)
    color_alpha: vec4<f32>,
    conic_radius: vec4<f32>, // xyz = (inv_a, inv_b, inv_c), w = pixel radius
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> raw_splats: array<RawSplat>;
@group(0) @binding(2) var<storage, read_write> projected: array<ProjectedSplat>;

fn quat_to_mat3(q: vec4<f32>) -> mat3x3<f32> {
    let x = q.x; let y = q.y; let z = q.z; let w = q.w;
    return mat3x3<f32>(
        vec3<f32>(1.0 - 2.0*(y*y + z*z), 2.0*(x*y + w*z),       2.0*(x*z - w*y)),
        vec3<f32>(2.0*(x*y - w*z),       1.0 - 2.0*(x*x + z*z), 2.0*(y*z + w*x)),
        vec3<f32>(2.0*(x*z + w*y),       2.0*(y*z - w*x),       1.0 - 2.0*(x*x + y*y))
    );
}

@compute @workgroup_size(64, 1, 1)
fn cs_project(@builtin(global_invocation_id) gid: vec3<u32>) {
    let idx = gid.x;
    if (idx >= params.num_splats) {
        return;
    }
    let s = raw_splats[idx];
    let p_view = (params.view * vec4<f32>(s.pos_opacity.xyz, 1.0)).xyz;
    let z = -p_view.z;
    if (z <= 0.1) {
        projected[idx].conic_radius = vec4<f32>(0.0, 0.0, 0.0, 0.0);
        projected[idx].center_world = vec4<f32>(s.pos_opacity.xyz, -1.0);
        return;
    }

    let r_mat = quat_to_mat3(normalize(s.rot_quat));
    let s_mat = mat3x3<f32>(
        vec3<f32>(s.scale_pad.x, 0.0, 0.0),
        vec3<f32>(0.0, s.scale_pad.y, 0.0),
        vec3<f32>(0.0, 0.0, s.scale_pad.z)
    );
    let m = r_mat * s_mat;
    let sigma = m * transpose(m);

    let w_mat = mat3x3<f32>(params.view[0].xyz, params.view[1].xyz, params.view[2].xyz);
    let fx = params.viewport_focal.z;
    let fy = params.viewport_focal.w;
    let inv_z = 1.0 / z;
    let inv_z2 = inv_z * inv_z;

    let j = mat3x3<f32>(
        vec3<f32>(fx * inv_z, 0.0, 0.0),
        vec3<f32>(0.0, fy * inv_z, 0.0),
        vec3<f32>(fx * p_view.x * inv_z2, fy * p_view.y * inv_z2, 0.0)
    );
    let t = j * w_mat;
    let cov = t * sigma * transpose(t);

    let a = cov[0][0] + 0.3;
    let b = cov[0][1];
    let c = cov[1][1] + 0.3;
    let det = a * c - b * b;
    if (det <= 1e-6) {
        projected[idx].conic_radius = vec4<f32>(0.0, 0.0, 0.0, 0.0);
        return;
    }
    let inv_det = 1.0 / det;
    let mid = 0.5 * (a + c);
    let lambda1 = mid + sqrt(max(0.1, mid * mid - det));
    let radius = ceil(3.0 * sqrt(lambda1));

    projected[idx].center_world = vec4<f32>(s.pos_opacity.xyz, z);
    projected[idx].color_alpha = vec4<f32>(s.color_rgb.rgb, s.pos_opacity.w);
    projected[idx].conic_radius = vec4<f32>(c * inv_det, -b * inv_det, a * inv_det, radius);
}
