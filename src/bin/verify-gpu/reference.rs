// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

// Independent double-precision reference using separable CPU convolution.
use std::f64::consts::PI;

use image::RgbImage;
use image::RgbaImage;

pub(super) fn linear(v: u8) -> f64 {
    let x = f64::from(v) / 255.;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

pub(super) fn encode(x: f64) -> u8 {
    let y = if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1. / 2.4) - 0.055
    };
    (y * 255.).round() as u8
}

fn sinc(x: f64) -> f64 {
    if x == 0. { 1. } else { (PI * x).sin() / (PI * x) }
}

fn catmull_rom(x: f64) -> f64 {
    let t = x.abs();
    if t < 1. {
        1.5 * t.powi(3) - 2.5 * t * t + 1.
    } else if t < 2. {
        -0.5 * t.powi(3) + 2.5 * t * t - 4. * t + 2.
    } else {
        0.
    }
}

fn mitchell(x: f64) -> f64 {
    let t = x.abs();
    if t < 1. {
        (21. * t.powi(3) - 36. * t * t + 16.) / 18.
    } else if t < 2. {
        (-7. * t.powi(3) + 36. * t * t - 60. * t + 32.) / 18.
    } else {
        0.
    }
}

fn kernel_weights(n: u32, m: u32, radius: f64, antialias: bool, kernel: fn(f64) -> f64) -> Vec<Vec<(usize, f64)>> {
    let scale = m as f64 / n as f64;
    let s = if antialias { scale.min(1.) } else { 1. };
    (0..m)
        .map(|k| {
            let center = (k as f64 + 0.5) / scale - 0.5;
            let mut taps = Vec::new();
            let mut sum = 0.;
            for j in (center - radius / s).ceil() as i32..=(center + radius / s).floor() as i32 {
                let d = (j as f64 - center) * s;
                let weight = kernel(d);
                sum += weight;
                taps.push((j.clamp(0, n as i32 - 1) as usize, weight));
            }

            for (_, w) in &mut taps {
                *w /= sum;
            }
            taps
        })
        .collect()
}

fn area_weights(n: u32, m: u32) -> Vec<Vec<(usize, f64)>> {
    (0..m)
        .map(|k| {
            let a = f64::from(k) * f64::from(n) / f64::from(m);
            let b = f64::from(k + 1) * f64::from(n) / f64::from(m);
            (a.floor() as usize..b.ceil() as usize)
                .map(|i| {
                    let x = i as f64;
                    (i, (b.min(x + 1.) - a.max(x)) / (b - a))
                })
                .collect()
        })
        .collect()
}

pub fn checker(x: u32, y: u32) -> u8 {
    if (x / 16 + y / 16).is_multiple_of(2) { 192 } else { 128 }
}

fn premultiply(p: &image::Rgba<u8>) -> [f64; 4] {
    let a = f64::from(p[3]) / 255.;
    [linear(p[0]) * a, linear(p[1]) * a, linear(p[2]) * a, a]
}

fn composite(x: u32, y: u32, p: [f64; 4]) -> image::Rgb<u8> {
    let a = p[3].clamp(0., 1.);
    let bg = linear(checker(x, y));
    image::Rgb(std::array::from_fn(|k| encode(p[k].clamp(0., a) + bg * (1. - a))))
}

pub fn resize(src: &RgbaImage, w: u32, h: u32, filter: r9view::view::Filter) -> RgbImage {
    use r9view::view::Filter;
    // A fitted 1:1 image always uses the original texel, even for Mitchell.
    if src.dimensions() == (w, h) {
        return RgbImage::from_fn(w, h, |x, y| composite(x, y, premultiply(src.get_pixel(x, y))));
    }
    let weights = |n, m| match filter {
        Filter::Nearest => unreachable!(),
        Filter::Bilinear => kernel_weights(n, m, 1., false, |d| (1. - d.abs()).max(0.)),
        Filter::Area => area_weights(n, m),
        Filter::CatmullRom => kernel_weights(n, m, 2., true, catmull_rom),
        Filter::Mitchell => kernel_weights(n, m, 2., true, mitchell),
        Filter::Lanczos3 => kernel_weights(n, m, 3., true, |d| sinc(d) * sinc(d / 3.)),
    };
    let xs = weights(src.width(), w);
    let ys = weights(src.height(), h);
    let mut rows = Vec::new();
    for row in src.rows() {
        let colors: Vec<_> = row.map(premultiply).collect();
        for taps in &xs {
            let pixel: [f64; 4] = std::array::from_fn(|k| taps.iter().map(|&(i, t)| colors[i][k] * t).sum());
            rows.push(pixel);
        }
    }
    RgbImage::from_fn(w, h, |x, y| {
        let rgba = std::array::from_fn(|k| {
            ys[y as usize]
                .iter()
                .map(|&(i, t)| rows[i * w as usize + x as usize][k] * t)
                .sum()
        });
        composite(x, y, rgba)
    })
}
