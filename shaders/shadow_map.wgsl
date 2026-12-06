// Directional Shadow Depth Pass Shader (WGSL)

struct ShadowUniform {
    light_view_proj: mat4x4<f32>,
};

struct VertexInput {
    @location(0) position: vec3<f32>,
};

struct InstanceInput {
    @location(4) model_0: vec4<f32>,
    @location(5) model_1: vec4<f32>,
    @location(6) model_2: vec4<f32>,
    @location(7) model_3: vec4<f32>,
};

@group(0) @binding(0) var<uniform> shadow: ShadowUniform;

@vertex
fn vs_shadow(v: VertexInput, inst: InstanceInput) -> @builtin(position) vec4<f32> {
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    return shadow.light_view_proj * model * vec4<f32>(v.position, 1.0);
}
