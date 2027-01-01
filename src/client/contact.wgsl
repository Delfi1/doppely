struct Eye {
    half: vec2<f32>,
    near: f32,
    height: f32,
    radius: f32,
    strength: f32,
    samples: f32,
}

// `contact.rs` makes a second shader of this one for a depth with several samples.
@group(0) @binding(0) var depth: texture_depth_2d;
@group(0) @binding(1) var<uniform> eye: Eye;
@group(0) @binding(2) var shade: texture_2d<f32>;


// Metres ahead of the eye. The far end of the depth is nought.
fn ahead(at: vec2<i32>) -> f32 {
    return eye.near / max(textureLoad(depth, at, 0), 0.00001);
}

fn place(at: vec2<i32>, size: vec2<f32>) -> vec3<f32> {
    let uv = (vec2<f32>(at) + 0.5) / size;
    let z = ahead(at);
    return vec3<f32>((uv.x * 2.0 - 1.0) * eye.half.x * z, (1.0 - uv.y * 2.0) * eye.half.y * z, -z);
}

// Towards the neighbour that lies on the same face.
fn nearer(a: vec3<f32>, b: vec3<f32>) -> vec3<f32> {
    if abs(a.z) < abs(b.z) { return a; }
    return b;
}

@fragment
fn look(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(depth));
    let edge = vec2<i32>(size) - 1;
    let at = vec2<i32>(position.xy);
    let p = place(at, size);
    let zero = vec2<i32>(0);
    // Metres to pixels at this distance.
    let reach = min(eye.radius * eye.height * 0.5 / (eye.half.y * -p.z), eye.height * 0.35);
    if reach < 2.0 { return vec4<f32>(1.0); }
    let dx = nearer(
        place(min(at + vec2<i32>(1, 0), edge), size) - p,
        p - place(max(at - vec2<i32>(1, 0), zero), size),
    );
    let dy = nearer(
        p - place(min(at + vec2<i32>(0, 1), edge), size),
        place(max(at - vec2<i32>(0, 1), zero), size) - p,
    );
    let across = cross(dx, dy);
    let normal = across / max(length(across), 0.0000001);
    // The same sixteen turns in every square of four by four: the second pass evens them out.
    let cell = vec2<u32>(at) % 4u;
    let turn = f32((cell.x * 5u + cell.y * 11u + (cell.x ^ cell.y) * 3u) % 16u) / 16.0;
    let wide = eye.radius * eye.radius;
    let skin = 0.012 - 0.004 * p.z;
    let count = max(1, i32(eye.samples));
    var sum = 0.0;
    for (var i = 0; i < count; i++) {
        let part = (f32(i) + 0.5 + turn * 0.5) / f32(count);
        let angle = (f32(i) * 0.381966 + turn) * 6.2831853;
        // Denser near by: that is where things touch.
        let off = vec2<f32>(cos(angle), sin(angle)) * reach * part * part + 0.5;
        let there = at + vec2<i32>(floor(off));
        if any(there < zero) || any(there > edge) { continue; }
        let way = place(there, size) - p;
        let far = dot(way, way);
        let fade = max(1.0 - far / wide, 0.0);
        let above = max(dot(way, normal) - skin, 0.0);
        sum += fade * fade * above / sqrt(far + 0.0001);
    }
    let open = 1.0 - eye.strength * sum / f32(count) * 2.0;
    return vec4<f32>(clamp(open, 0.0, 1.0));
}

@fragment
fn blend(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let edge = vec2<i32>(textureDimensions(depth)) - 1;
    let at = vec2<i32>(position.xy);
    let here = ahead(at);
    var sum = 0.0;
    var weight = 0.0001;
    for (var y = -2; y < 2; y++) {
        for (var x = -2; x < 2; x++) {
            let there = clamp(at + vec2<i32>(x, y), vec2<i32>(0), edge);
            let w = max(1.0 - abs(ahead(there) - here) / (0.04 * here + 0.02), 0.001);
            sum += textureLoad(shade, there, 0).r * w;
            weight += w;
        }
    }
    let open = sum / weight;
    // Never quite black, and a little colder: only the light of the room gets there.
    let color = mix(vec3<f32>(0.10, 0.12, 0.15), vec3<f32>(1.0), open);
    return vec4<f32>(color, 1.0);
}
