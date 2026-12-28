struct Eye {
    half: vec2<f32>,
    near: f32,
    height: f32,
    radius: f32,
    strength: f32,
}
@group(0) @binding(0) var depth: texture_depth_2d;
@group(0) @binding(1) var<uniform> eye: Eye;

@fragment
fn linearize(@builtin(position) position: vec4<f32>) -> @location(0) f32 {
    return eye.near / max(textureLoad(depth, vec2<i32>(position.xy), 0), 0.00001);
}
