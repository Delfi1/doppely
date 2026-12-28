
@fragment
fn filtered_blend(@builtin(position) position:vec4<f32>)->@location(0) vec4<f32>{
    let open=textureLoad(shade,vec2<i32>(position.xy),0).r;
    let color=mix(vec3<f32>(0.10,0.12,0.15),vec3<f32>(1.0),open);
    return vec4<f32>(color,1.0);
}
