// The compositor's shaders. Colours are sRGB-encoded throughout, as video is and as other editors mix it, and
// premultiplied once out of `fs_layer`.

struct Layer {
    // Rows that take a point of the quad (pixels from its middle, 1) to clip space.
    to_clip_x: vec4f,
    to_clip_y: vec4f,
    // Rows that take the same point to texture coordinates.
    to_uv_x: vec4f,
    to_uv_y: vec4f,
    // Rows from (y, u, v, 1) to red, green and blue.
    red: vec4f,
    green: vec4f,
    blue: vec4f,
    // Half the quad's size in pixels, its opacity, and how the textures hold the picture (one of the KIND constants).
    half_size: vec2f,
    opacity: f32,
    kind: f32,
    // The texture's pixels in one pixel of the output, across and down; then spare.
    density: vec4f,
    // The least and most texture coordinates, so what a crop cuts off can't bleed in at the edge.
    bounds: vec4f,
}

const KIND_COLOR: f32 = 0.0;
const KIND_PLANES: f32 = 1.0;
const KIND_NV12: f32 = 2.0;

@group(0) @binding(0) var<uniform> layer: Layer;
@group(0) @binding(1) var smooth_sampler: sampler;
@group(0) @binding(2) var plane0: texture_2d<f32>;
@group(0) @binding(3) var plane1: texture_2d<f32>;
@group(0) @binding(4) var plane2: texture_2d<f32>;

struct Corner {
    @builtin(position) position: vec4f,
    // Pixels from the quad's middle.
    @location(0) point: vec2f,
}

@vertex
fn vs_layer(@builtin(vertex_index) i: u32) -> Corner {
    let side = vec2f(f32(i & 1u), f32(i >> 1u)) * 2.0 - 1.0;
    // A pixel more on each side, for the soft edge of a turned quad.
    let point = side * (layer.half_size + 1.0);
    let p = vec3f(point, 1.0);
    var out: Corner;
    out.position = vec4f(dot(layer.to_clip_x.xyz, p), dot(layer.to_clip_y.xyz, p), 0.0, 1.0);
    out.point = point;
    return out;
}

// The picture's colour at a place in it, not premultiplied.
fn color_at(at: vec2f) -> vec4f {
    let uv = clamp(at, layer.bounds.xy, layer.bounds.zw);
    let first = textureSampleLevel(plane0, smooth_sampler, uv, 0.0);
    if layer.kind == KIND_COLOR {
        return first;
    }
    var yuv = vec4f(first.r, 0.5, 0.5, 1.0);
    let second = textureSampleLevel(plane1, smooth_sampler, uv, 0.0);
    if layer.kind == KIND_NV12 {
        yuv.y = second.r;
        yuv.z = second.g;
    } else {
        yuv.y = second.r;
        yuv.z = textureSampleLevel(plane2, smooth_sampler, uv, 0.0).r;
    }
    return vec4f(saturate(vec3f(dot(layer.red, yuv), dot(layer.green, yuv), dot(layer.blue, yuv))), 1.0);
}

@fragment
fn fs_layer(in: Corner) -> @location(0) vec4f {
    let p = vec3f(in.point, 1.0);
    let uv = vec2f(dot(layer.to_uv_x.xyz, p), dot(layer.to_uv_y.xyz, p));
    // A picture drawn much smaller than it is takes the mean of several places, or thin lines and text would flicker.
    let taps = clamp(ceil(layer.density.xy - 0.05), vec2f(1.0), vec2f(4.0));
    var sum = vec4f(0.0);
    let step_x = layer.to_uv_x.xy / taps;
    let step_y = layer.to_uv_y.xy / taps;
    for (var y = 0.0; y < taps.y; y += 1.0) {
        for (var x = 0.0; x < taps.x; x += 1.0) {
            let offset = vec2f(x, y) - (taps - 1.0) / 2.0;
            let color = color_at(uv + vec2f(dot(step_x, offset), dot(step_y, offset)));
            sum += vec4f(color.rgb * color.a, color.a);
        }
    }
    let color = sum / (taps.x * taps.y);
    // How much of the output's pixel the quad covers.
    let inside = saturate(layer.half_size - abs(in.point) + 0.5);
    return color * inside.x * inside.y * layer.opacity;
}

// The finished picture as BT.709 limited range YUV, for the encoder: `plane0` is the picture.

@vertex
fn vs_whole(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_luma(@builtin(position) at: vec4f) -> @location(0) vec4f {
    let c = textureLoad(plane0, vec2i(at.xy), 0).rgb;
    return vec4f((16.0 + 219.0 * dot(c, vec3f(0.2126, 0.7152, 0.0722))) / 255.0, 0.0, 0.0, 1.0);
}

@fragment
fn fs_chroma(@builtin(position) at: vec4f) -> @location(0) vec4f {
    // Chroma sits on the left column of each pair of pixels, so the left one counts for more.
    let i = vec2i(at.xy) * 2;
    let last = vec2i(textureDimensions(plane0)) - 1;
    var c = vec3f(0.0);
    for (var y = 0; y < 2; y += 1) {
        c += textureLoad(plane0, clamp(i + vec2i(-1, y), vec2i(0), last), 0).rgb * 0.125;
        c += textureLoad(plane0, clamp(i + vec2i(0, y), vec2i(0), last), 0).rgb * 0.25;
        c += textureLoad(plane0, clamp(i + vec2i(1, y), vec2i(0), last), 0).rgb * 0.125;
    }
    let y = dot(c, vec3f(0.2126, 0.7152, 0.0722));
    let cb = (c.b - y) / 1.8556;
    let cr = (c.r - y) / 1.5748;
    return vec4f((128.0 + 224.0 * vec2f(cb, cr)) / 255.0, 0.0, 1.0);
}
