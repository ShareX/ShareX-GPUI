// The compositor's shaders. Colours are sRGB-encoded throughout, as video is and as other editors mix it, and
// premultiplied once out of `fs_layer`.

struct Layer {
    // Rows that take a point of the quad (pixels from its middle, 1) to clip space.
    to_clip_x: vec4f,
    to_clip_y: vec4f,
    // Rows that take the same point to texture coordinates (for KIND_SPOTLIGHT, to pixels from the region's middle).
    to_uv_x: vec4f,
    to_uv_y: vec4f,
    // Rows from (y, u, v, 1) to red, green and blue (for KIND_GRADIENT, the first two are its colours).
    red: vec4f,
    green: vec4f,
    blue: vec4f,
    // Half the quad's size in pixels, its opacity, and what it shows (one of the KIND constants).
    half_size: vec2f,
    opacity: f32,
    kind: f32,
    // The texture's pixels in one pixel of the output, across and down (for KIND_PIXELS, the size of its squares); half
    // the size of a spotlight.
    density: vec4f,
    // The least and most texture coordinates, so what a crop cuts off can't bleed in at the edge.
    bounds: vec4f,
    // In pixels: the corners' radius, the border, how far the shadow is blurred; then how dark the shadow is.
    look: vec4f,
    border: vec4f,
    // Exposure, contrast, saturation and temperature.
    grade: vec4f,
    // The direction across the canvas, the edge along it, and how soft it is.
    reveal: vec4f,
    // The canvas's size in pixels, the vignette, and how soft the quad's own edge is in pixels.
    canvas: vec4f,
}

const KIND_COLOR: f32 = 0.0;
const KIND_PLANES: f32 = 1.0;
const KIND_NV12: f32 = 2.0;
// What is on the canvas already, from `plane0`: as it is there (blurred), or in squares.
const KIND_BEHIND: f32 = 3.0;
const KIND_PIXELS: f32 = 4.0;
const KIND_SPOTLIGHT: f32 = 5.0;
const KIND_GRADIENT: f32 = 6.0;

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
    // A pixel more on each side, for the soft edge of a turned quad, and room for the shadow.
    let point = side * (layer.half_size + 1.0 + layer.look.z * 2.0);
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

// The distance to the edge of a box with round corners: negative inside.
fn box_distance(point: vec2f, half_size: vec2f, radius: f32) -> f32 {
    let q = abs(point) - half_size + radius;
    return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

// How much of a pixel is inside, `distance` from the edge; softer when `soft` is above zero.
fn coverage(distance: f32, soft: f32) -> f32 {
    if soft > 1.0 {
        return 1.0 - smoothstep(-soft, 0.0, distance);
    }
    return saturate(0.5 - distance);
}

fn graded(color: vec3f, point: vec2f) -> vec3f {
    var c = color * exp2(layer.grade.x);
    c = (c - 0.5) * layer.grade.y + 0.5;
    c = mix(vec3f(dot(c, vec3f(0.2126, 0.7152, 0.0722))), c, layer.grade.z);
    c *= vec3f(1.0 + layer.grade.w * 0.25, 1.0, 1.0 - layer.grade.w * 0.25);
    let corner = length(point / layer.half_size) / 1.4142;
    return saturate(c * (1.0 - layer.canvas.z * smoothstep(0.45, 1.05, corner)));
}

@fragment
fn fs_layer(in: Corner) -> @location(0) vec4f {
    let p = vec3f(in.point, 1.0);
    let uv = vec2f(dot(layer.to_uv_x.xyz, p), dot(layer.to_uv_y.xyz, p));
    let on_canvas = in.position.xy / layer.canvas.xy;
    let distance = box_distance(in.point, layer.half_size, layer.look.x);
    if layer.kind == KIND_SPOTLIGHT {
        let lit = coverage(box_distance(uv, layer.density.xy, layer.look.x), layer.canvas.w);
        return vec4f(0.0, 0.0, 0.0, (1.0 - lit) * layer.opacity);
    }
    var color = vec4f(0.0);
    if layer.kind == KIND_GRADIENT {
        let c = mix(layer.red, layer.green, saturate(uv.x));
        color = vec4f(c.rgb * c.a, c.a);
    } else if layer.kind == KIND_BEHIND {
        color = vec4f(textureSampleLevel(plane0, smooth_sampler, on_canvas, 0.0).rgb, 1.0);
    } else if layer.kind == KIND_PIXELS {
        // The mean of sixteen places in the square, which are counted from the region's own middle.
        let square = layer.density.x;
        let corner = floor((in.position.xy - layer.bounds.xy) / square) * square + layer.bounds.xy;
        for (var y = 0.5; y < 4.0; y += 1.0) {
            for (var x = 0.5; x < 4.0; x += 1.0) {
                let at = (corner + vec2f(x, y) * square / 4.0) / layer.canvas.xy;
                color += vec4f(textureSampleLevel(plane0, smooth_sampler, clamp(at, vec2f(0.0), vec2f(1.0)), 0.0).rgb, 1.0) / 16.0;
            }
        }
    } else {
        // A picture drawn much smaller than it is takes the mean of several places, or thin lines and text would flicker.
        let taps = clamp(ceil(layer.density.xy - 0.05), vec2f(1.0), vec2f(4.0));
        let step_x = layer.to_uv_x.xy / taps;
        let step_y = layer.to_uv_y.xy / taps;
        for (var y = 0.0; y < taps.y; y += 1.0) {
            for (var x = 0.0; x < taps.x; x += 1.0) {
                let offset = vec2f(x, y) - (taps - 1.0) / 2.0;
                let c = color_at(uv + vec2f(dot(step_x, offset), dot(step_y, offset)));
                color += vec4f(c.rgb * c.a, c.a);
            }
        }
        color /= taps.x * taps.y;
        if color.a > 0.0 {
            color = vec4f(graded(color.rgb / color.a, in.point) * color.a, color.a);
        }
    }
    if layer.look.y > 0.0 {
        let inner = coverage(distance + layer.look.y, 0.0);
        color = mix(vec4f(layer.border.rgb * layer.border.a, layer.border.a), color, inner);
    }
    color *= coverage(distance, layer.canvas.w);
    if layer.look.w > 0.0 {
        // A little lower than the picture, as light from above makes it.
        let blur = layer.look.z;
        let shade = 1.0 - smoothstep(-blur, blur, box_distance(in.point - vec2f(0.0, blur * 0.35), layer.half_size, layer.look.x));
        color += vec4f(0.0, 0.0, 0.0, shade * layer.look.w * 0.85 * (1.0 - color.a));
    }
    if layer.reveal.w > 0.0 {
        color *= 1.0 - smoothstep(layer.reveal.z - layer.reveal.w, layer.reveal.z, dot(on_canvas, layer.reveal.xy));
    }
    return color * layer.opacity;
}

// Blurring: the picture is made smaller step by step and larger again, a little softer each time. `layer.half_size` is half
// a pixel of the texture read, times how far to reach.

struct Whole {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}

@vertex
fn vs_blur(@builtin(vertex_index) i: u32) -> Whole {
    let at = vec2f(f32(i & 1u) * 2.0, f32(i >> 1u) * 2.0);
    return Whole(vec4f(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0), at);
}

fn tap(uv: vec2f) -> vec4f {
    return textureSampleLevel(plane0, smooth_sampler, uv, 0.0);
}

@fragment
fn fs_smaller(in: Whole) -> @location(0) vec4f {
    let h = layer.half_size;
    return (tap(in.uv) * 4.0 + tap(in.uv - h) + tap(in.uv + h) + tap(in.uv + vec2f(h.x, -h.y)) + tap(in.uv + vec2f(-h.x, h.y))) / 8.0;
}

@fragment
fn fs_larger(in: Whole) -> @location(0) vec4f {
    let h = layer.half_size;
    var sum = tap(in.uv + vec2f(-h.x * 2.0, 0.0)) + tap(in.uv + vec2f(h.x * 2.0, 0.0)) + tap(in.uv + vec2f(0.0, -h.y * 2.0)) + tap(in.uv + vec2f(0.0, h.y * 2.0));
    sum += 2.0 * (tap(in.uv + vec2f(-h.x, h.y)) + tap(in.uv + h) + tap(in.uv + vec2f(h.x, -h.y)) + tap(in.uv - h));
    return sum / 12.0;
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
