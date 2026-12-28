// Four adjacent 2x2 groups. Gather returns bottom-left, bottom-right, top-right,
// top-left. Swizzle to preserve the original row-major 16-tap accumulation.
@group(0) @binding(3) var tap_sampler: sampler;

@fragment
fn gather_blend(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = vec2<i32>(position.xy);
    let atf = vec2<f32>(at);
    let size = vec2<f32>(textureDimensions(depth));
    let here = ahead(at);
    let denom = 0.04 * here + 0.02;
    let a = (atf + vec2(-1.0, -1.0)) / size;
    let b = (atf + vec2( 1.0, -1.0)) / size;
    let c = (atf + vec2(-1.0,  1.0)) / size;
    let d = (atf + vec2( 1.0,  1.0)) / size;
    let da = textureGather(0, depth, tap_sampler, a);
    let db = textureGather(0, depth, tap_sampler, b);
    let dc = textureGather(0, depth, tap_sampler, c);
    let dd = textureGather(0, depth, tap_sampler, d);
    let wa = max(vec4(1.0) - abs(da - vec4(here)) / denom, vec4(0.001));
    let wb = max(vec4(1.0) - abs(db - vec4(here)) / denom, vec4(0.001));
    let wc = max(vec4(1.0) - abs(dc - vec4(here)) / denom, vec4(0.001));
    let wd = max(vec4(1.0) - abs(dd - vec4(here)) / denom, vec4(0.001));
    let sa = textureGather(0, shade, tap_sampler, a) * wa;
    let sb = textureGather(0, shade, tap_sampler, b) * wb;
    let sc = textureGather(0, shade, tap_sampler, c) * wc;
    let sd = textureGather(0, shade, tap_sampler, d) * wd;
    // The row-major sums have the same ordering as original blend.
    var sum = 0.0;
    var weight = 0.0001;
    sum += sa.w; weight += wa.w;
    sum += sa.z; weight += wa.z;
    sum += sb.w; weight += wb.w;
    sum += sb.z; weight += wb.z;
    sum += sa.x; weight += wa.x;
    sum += sa.y; weight += wa.y;
    sum += sb.x; weight += wb.x;
    sum += sb.y; weight += wb.y;
    sum += sc.w; weight += wc.w;
    sum += sc.z; weight += wc.z;
    sum += sd.w; weight += wd.w;
    sum += sd.z; weight += wd.z;
    sum += sc.x; weight += wc.x;
    sum += sc.y; weight += wc.y;
    sum += sd.x; weight += wd.x;
    sum += sd.y; weight += wd.y;
    return vec4(mix(vec3(0.10, 0.12, 0.15), vec3(1.0), sum / weight), 1.0);
}