// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

@group(0) @binding(0) var source: texture_2d<f32>;
struct Display {
    rect: vec4i,
    orientation: vec4i,
    center_size: vec4f,
    projection: vec4f,
}
@group(0) @binding(1) var<uniform> display: Display;

fn oriented_size() -> vec2u {
    let size = textureDimensions(source, 0);
    return select(size, size.yx, display.orientation.z != 0);
}

// Undo mirrors in display space, then map back to the uploaded texture.
fn source_pixel(pixel: vec2i) -> vec2i {
    let p = select(pixel, vec2i(oriented_size()) - 1 - pixel, display.orientation.xy != vec2i(0));
    return select(p, p.yx, display.orientation.z != 0);
}

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = array(vec2f(-1,-1), vec2f(3,-1), vec2f(-1,3));
    return vec4f(p[i], 0, 1);
}

override margin_r: f32;
override margin_g: f32;
override margin_b: f32;
override light_r: f32;
override light_g: f32;
override light_b: f32;
override dark_r: f32;
override dark_g: f32;
override dark_b: f32;
override tile_size: i32;

fn margin() -> vec3f {
    return vec3f(margin_r, margin_g, margin_b);
}

// Composite after filtering, with the checker anchored to the image.
fn composite(dst: vec2i, color: vec4f) -> vec4f {
    let tile = dst / tile_size;
    let bg = select(vec3f(light_r, light_g, light_b), vec3f(dark_r, dark_g, dark_b), (tile.x + tile.y) % 2 == 1);
    // Negative filter weights can overshoot the premultiplied RGBA range.
    let alpha = clamp(color.a, 0.0, 1.0);
    let rgb = clamp(color.rgb, vec3f(0.0), vec3f(alpha));
    return vec4f(rgb + bg * (1.0 - alpha), 1.0);
}

fn premultiply(c: vec4f) -> vec4f {
    return vec4f(c.rgb * c.a, c.a);
}

@fragment
fn fs(@builtin(position) p: vec4f) -> @location(0) vec4f {
    if display.orientation.w != 0 {
        return moving_image(p.xy);
    }
    let pixel = vec2i(p.xy) - display.rect.xy;
    if any(pixel < vec2i(0)) || any(pixel >= vec2i(oriented_size())) {
        return vec4f(margin(), 1.0);
    }
    let c = textureLoad(source, source_pixel(pixel), 0);
    return composite(pixel, premultiply(c));
}

// The snapshot includes the margins. The sRGB target blends in linear light.
struct Previous {
    opacity: f32,
    offset_x: i32,
}
@group(0) @binding(3) var<uniform> previous: Previous;

@fragment
fn crossfade(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let pos = vec2i(p.xy) - vec2i(previous.offset_x, 0);
    if pos.x < 0 || pos.x >= i32(textureDimensions(source).x) {
        return vec4f(margin(), previous.opacity);
    }
    return vec4f(textureLoad(source, pos, 0).rgb, previous.opacity);
}
