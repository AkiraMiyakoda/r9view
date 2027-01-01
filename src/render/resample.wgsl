// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

// Shares the image bindings, vertex shader and final composite with pixel.wgsl.

// Return quotient and remainder of (dst * n + bias) / m. At high
// zoom the product can exceed u32. Estimate the quotient and recover
// the small signed residual using wrapping integer arithmetic.
fn grid(dst: u32, n: u32, m: u32, bias: u32) -> vec2u {
    let value = dst * n + bias;
    if m <= 0xffffffffu / n {
        return vec2u(value / m, value % m);
    }
    var q = u32(f32(dst) * f32(n) / f32(m));
    var r = i32(value - q * m);
    if r < 0 {
        q -= 1u;
        r += i32(m);
    }
    if r >= i32(m) {
        q += 1u;
        r -= i32(m);
    }
    return vec2u(q, u32(r));
}

// Single-pass filters.
@fragment
fn nearest(@builtin(position) p: vec4f) -> @location(0) vec4f {
    // Scissor restricts fragments to the fitted rectangle. Map pixel centers
    // exactly, choosing the right/bottom texel when two are equally close.
    let dst = vec2u(vec2i(p.xy) - display.rect.xy);
    let size = oriented_size();
    let pixel = vec2u(grid(dst.x, size.x, u32(display.rect.z), size.x / 2u).x,
                      grid(dst.y, size.y, u32(display.rect.w), size.y / 2u).x);
    let c = textureLoad(source, source_pixel(vec2i(pixel)), 0);
    return composite(vec2i(dst), premultiply(c));
}

@group(0) @binding(2) var linear_sampler: sampler;

@fragment
fn bilinear(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let uv = (p.xy - vec2f(display.rect.xy)) / vec2f(display.rect.zw);
    let oriented = select(uv, 1.0 - uv, display.orientation.xy != vec2i(0));
    return textureSample(source, linear_sampler, select(oriented, oriented.yx, display.orientation.z != 0));
}

fn premultiplied(pos: vec2i) -> vec4f {
    let last = vec2i(oriented_size()) - 1;
    let c = textureLoad(source, source_pixel(clamp(pos, vec2i(0), last)), 0);
    return premultiply(c);
}

// Straight-alpha PNGs require premultiplication before interpolation.
fn sample_linear(uv: vec2f) -> vec4f {
    let pos = uv * vec2f(oriented_size()) - 0.5;
    let base = vec2i(floor(pos));
    let f = fract(pos);
    let a = mix(premultiplied(base), premultiplied(base + vec2i(1, 0)), f.x);
    let b = mix(premultiplied(base + vec2i(0, 1)), premultiplied(base + vec2i(1)), f.x);
    return mix(a, b, f.y);
}

@fragment
fn bilinear_alpha(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let uv = (p.xy - vec2f(display.rect.xy)) / vec2f(display.rect.zw);
    return composite(vec2i(p.xy) - display.rect.xy, sample_linear(uv));
}

// Invert the current projection to sample the live, already oriented image.
fn moving_image(pos: vec2f) -> vec4f {
    let kind = display.orientation.w;
    let size = display.center_size.zw;
    let p = pos - display.center_size.xy;
    let c = display.projection.x;
    let s = display.projection.y;
    var local: vec2f;
    if kind == 1 {
        local = vec2f(c * p.x - s * p.y, s * p.x + c * p.y);
    } else {
        // A plane turning around its Y (horizontal flip) or X axis.
        let q = select(p, p.yx, kind == 3);
        let denominator = c - s * q.x;
        if abs(c) < 0.00001 || abs(denominator) < 0.00001 {
            return vec4f(margin(), 1.0);
        }
        let plane = vec2f(q.x, q.y * c) / denominator;
        local = select(plane, plane.yx, kind == 3);
    }
    let dst = local + size * 0.5;
    if any(dst < vec2f(0.0)) || any(dst >= size) {
        return vec4f(margin(), 1.0);
    }
    return composite(vec2i(dst), sample_linear(dst / size));
}

// Separable two-pass filters.

fn row_position(p: vec4f) -> vec2i {
    return vec2i(p.xy) - vec2i(min(display.rect.x, 0), 0);
}

fn linear(c: vec3f) -> vec3f {
    return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
}

// The horizontal pass reads straight sRGB. The vertical pass reads
// premultiplied, linear RGBA from the intermediate texture.
fn sample_axis(xy: vec2i, horizontal: bool) -> vec4f {
    // The intermediate texture starts at the first visible image column.
    if horizontal {
        let c = textureLoad(source, source_pixel(xy), 0);
        return premultiply(vec4f(linear(c.rgb), c.a));
    }
    return textureLoad(source, xy + vec2i(min(display.rect.x, 0), 0), 0);
}

// Use a common integer grid: one output pixel spans n units, one input
// pixel spans m units. Half-open intervals avoid counting shared edges.
fn area_axis(p: vec2i, horizontal: bool) -> vec4f {
    let dims = select(textureDimensions(source, 0), oriented_size(), horizontal);
    let n = select(dims.y, dims.x, horizontal);
    let m = u32(select(display.rect.w, display.rect.z, horizontal));
    let dst = u32(select(p.y, p.x, horizontal));
    let start = grid(dst, n, m, 0u);
    var remaining = n;
    var span = m - start.y;
    var rgba = vec4f(0.0);
    for (var i = start.x; remaining > 0u; i++) {
        let overlap = min(remaining, span);
        remaining -= overlap;
        span = m;
        let xy = select(vec2i(p.x, i32(i)), vec2i(i32(i), p.y), horizontal);
        rgba += sample_axis(xy, horizontal) * f32(overlap);
    }
    return rgba / f32(n);
}

@fragment
fn area_horizontal(@builtin(position) p: vec4f) -> @location(0) vec4f {
    return area_axis(row_position(p), true);
}

@fragment
fn area_vertical(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let dst = vec2i(p.xy) - display.rect.xy;
    return composite(dst, area_axis(dst, false));
}

// Catmull-Rom (B = 0, C = 1/2).
fn catmull_rom(x: f32) -> f32 {
    let t = abs(x);
    if t < 1.0 { return (1.5 * t - 2.5) * t * t + 1.0; }
    if t < 2.0 { return -0.5 * (t - 1.0) * (2.0 - t) * (2.0 - t); }
    return 0.0;
}

// Mitchell-Netravali with B = C = 1/3.
fn mitchell(x: f32) -> f32 {
    let t = abs(x);
    if t < 1.0 { return ((21.0 * t - 36.0) * t * t + 16.0) / 18.0; }
    if t < 2.0 { return (2.0 - t) * (2.0 - t) * (8.0 - 7.0 * t) / 18.0; }
    return 0.0;
}

fn lanczos3(x: f32) -> f32 {
    if abs(x) < 0.00001 { return 1.0; }
    if abs(x) >= 3.0 { return 0.0; }
    let t = x * 3.14159265359;
    return 3.0 * sin(t) * sin(t / 3.0) / (t * t);
}

const CATMULL_ROM = 0u;
const MITCHELL = 1u;
const LANCZOS3 = 2u;

fn filter_axis(p: vec2i, horizontal: bool, kernel: u32) -> vec4f {
    let dims = vec2i(select(textureDimensions(source, 0), oriented_size(), horizontal));
    let n = select(dims.y, dims.x, horizontal);
    let m = select(display.rect.w, display.rect.z, horizontal);
    let dst = select(p.y, p.x, horizontal);
    let ratio = f32(n) / f32(m);
    let center = (f32(dst) + 0.5) * ratio - 0.5;
    let spread = max(1.0, ratio);
    let radius = select(2.0, 3.0, kernel == LANCZOS3) * spread;
    let first = i32(ceil(center - radius));
    let last = i32(floor(center + radius));
    var total = 0.0;
    var rgba = vec4f(0.0);
    for (var i = first; i <= last; i++) {
        let d = (f32(i) - center) / spread;
        var weight: f32;
        switch kernel {
            case CATMULL_ROM: { weight = catmull_rom(d); }
            case MITCHELL: { weight = mitchell(d); }
            default: { weight = lanczos3(d); }
        }
        let j = clamp(i, 0, n - 1);
        let xy = select(vec2i(p.x, j), vec2i(j, p.y), horizontal);
        rgba += sample_axis(xy, horizontal) * weight;
        total += weight;
    }
    return rgba / total;
}

@fragment
fn catmull_rom_horizontal(@builtin(position) p: vec4f) -> @location(0) vec4f {
    return filter_axis(row_position(p), true, CATMULL_ROM);
}

@fragment
fn catmull_rom_vertical(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let dst = vec2i(p.xy) - display.rect.xy;
    return composite(dst, filter_axis(dst, false, CATMULL_ROM));
}

@fragment
fn mitchell_horizontal(@builtin(position) p: vec4f) -> @location(0) vec4f {
    return filter_axis(row_position(p), true, MITCHELL);
}

@fragment
fn mitchell_vertical(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let dst = vec2i(p.xy) - display.rect.xy;
    return composite(dst, filter_axis(dst, false, MITCHELL));
}

@fragment
fn horizontal_pass(@builtin(position) p: vec4f) -> @location(0) vec4f {
    return filter_axis(row_position(p), true, LANCZOS3);
}

@fragment
fn vertical_pass(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let dst = vec2i(p.xy) - display.rect.xy;
    return composite(dst, filter_axis(dst, false, LANCZOS3));
}
