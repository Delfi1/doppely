@group(0) @binding(0) var depth: texture_2d<f32>;
@group(0) @binding(1) var shade: texture_2d<f32>;
@group(0) @binding(2) var filtered: texture_storage_2d<r32float, write>;
var<workgroup> ds: array<f32,121>;
var<workgroup> ss: array<f32,121>;

// Each 8×8 tile loads 11×11 pixels including the exact [-2,+1] filter halo.
@compute @workgroup_size(8,8,1)
fn blur(@builtin(workgroup_id) group: vec3<u32>,
        @builtin(local_invocation_id) local: vec3<u32>,
        @builtin(local_invocation_index) lane: u32,
        @builtin(global_invocation_id) id: vec3<u32>) {
    let edge=vec2<i32>(textureDimensions(depth))-1;
    let base=vec2<i32>(group.xy*8u)-2;
    for(var i=lane;i<121u;i+=64u){
        let at=clamp(base+vec2<i32>(i32(i%11u),i32(i/11u)),vec2<i32>(0),edge);
        ds[i]=textureLoad(depth,at,0).r;
        ss[i]=textureLoad(shade,at,0).r;
    }
    workgroupBarrier();
    if any(vec2<i32>(id.xy)>edge){return;}
    let center=(local.y+2u)*11u+local.x+2u;
    let here=ds[center];
    var sum=0.0;
    var weight=0.0001;
    // Exact same sample order, clamp and depth-dependent filter as fragment reference.
    for(var y=0u;y<4u;y++){
        for(var x=0u;x<4u;x++){
            let j=(local.y+y)*11u+local.x+x;
            let w=max(1.0-abs(ds[j]-here)/(0.04*here+0.02),0.001);
            sum+=ss[j]*w;
            weight+=w;
        }
    }
    textureStore(filtered,vec2<i32>(id.xy),vec4<f32>(sum/weight,0.,0.,1.));
}
