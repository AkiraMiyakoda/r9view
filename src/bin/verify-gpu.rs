// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use r9view::Result;
use r9view::load;
use r9view::menu::Menu;
use r9view::origin;
use r9view::render::Gpu;
use r9view::render::Renderer;
use r9view::render::Transition;
use r9view::view::Direction;
use r9view::view::Filter;
use r9view::view::Scale;
use r9view::view::ScaleFilters;
use r9view::view::ViewMode;
use wgpu::*;
const FORMAT: TextureFormat = TextureFormat::Bgra8UnormSrgb;
fn capture(gpu: &Gpu, r: &mut Renderer, mode: ViewMode, width: u32, height: u32) -> Result<image::RgbImage> {
    capture_with_menu(gpu, r, mode, width, height, None)
}

fn capture_with_menu(
    gpu: &Gpu, r: &mut Renderer, mode: ViewMode, width: u32, height: u32, menu: Option<&Menu>,
) -> Result<image::RgbImage> {
    let d = &gpu.device;
    let size = Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let target = d.create_texture(&TextureDescriptor {
        label: None,
        size,
        format: FORMAT,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        view_formats: &[],
    });
    r.draw(gpu, &target, mode);
    if let Some(menu) = menu {
        r.draw_menu(gpu, &target, mode, menu)?;
    }
    let stride = (width * 4).next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = d.create_buffer(&BufferDescriptor {
        label: None,
        size: u64::from(stride) * u64::from(height),
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = d.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        TexelCopyBufferInfo {
            buffer: &buffer,
            layout: TexelCopyBufferLayout {
                bytes_per_row: Some(stride),
                ..Default::default()
            },
        },
        size,
    );
    gpu.queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(MapMode::Read, move |res| tx.send(res).unwrap());
    d.poll(PollType::wait_indefinitely())?;
    rx.recv()??;
    let bytes = slice.get_mapped_range();
    Ok(image::RgbImage::from_fn(width, height, |x, y| {
        let i = (y * stride + x * 4) as usize;
        image::Rgb([bytes[i + 2], bytes[i + 1], bytes[i]])
    }))
}

fn main() -> Result<()> {
    let (gpu, _) = pollster::block_on(Gpu::open(&Instance::default(), None))?;
    verify_orientation(&gpu)?;
    verify_edit_motion(&gpu)?;
    verify_transparency(&gpu)?;
    verify_svg(&gpu)?;
    verify_crossfade(&gpu)?;
    verify_slide(&gpu)?;
    verify_empty_window(&gpu)?;
    verify_status(&gpu)?;
    verify_toast(&gpu)?;
    verify_scrollbars(&gpu)?;
    verify_zoom(&gpu)?;
    verify_formats(&gpu)?;
    verify_integer_zoom(&gpu)?;
    verify_scale_filters(&gpu)?;
    verify_menu(&gpu)?;
    verify_native_menu(&gpu)?;
    verify_themes(&gpu)?;
    verify_replace(&gpu)?;
    verify_gif(&gpu)?;
    verify_fit(&gpu)?;
    let checker = load("tests/fixtures/checker.png")?;
    let mut r = Renderer::new(&gpu, &checker, FORMAT)?;
    r.scale_filters = ScaleFilters::both(Filter::Area);
    let half = capture(&gpu, &mut r, ViewMode::Fit, 256, 256)?;
    // Linear 0.5 encodes to 187.516 in sRGB8. Hardware conversion
    // can round one code away, but all pixels must have identical gray.
    let gray = half.get_pixel(0, 0)[0];
    let errors = half.pixels().filter(|p| p.0 != [gray; 3]).count();
    println!("area checker 256x256 reference=188 gray={gray} nonuniform={errors}");
    if errors != 0 || gray.abs_diff(188) > 1 {
        return Err("linear-light checker average failed".into());
    }
    verify_nearest(&gpu)?;
    let mut failed = false;
    for (name, ext) in [("checker", "png"), ("position", "png"), ("oriented", "jpg")] {
        let src = load(format!("tests/fixtures/{name}.{ext}"))?;
        let mut renderer = Renderer::new(&gpu, &src, FORMAT)?;
        let rgb = image::DynamicImage::ImageRgba8(src).into_rgb8();
        let cases = (4..=8)
            .flat_map(|n| [(200 * n, 150 * n), (200 * n + 73, 150 * n + 37)])
            .chain([(509, 507)]);
        for (w, h) in cases {
            let shot = capture(&gpu, &mut renderer, ViewMode::Actual, w, h)?;
            let [x, y] = origin((w, h), rgb.dimensions());
            let mut reference = image::RgbImage::new(w, h);
            image::imageops::replace(&mut reference, &rgb, x.into(), y.into());
            let report = r9view::compare(&reference, &shot, 0, 0)?;
            let inner = if x >= 0 && y >= 0 {
                Some(r9view::compare(&rgb, &shot, x as u32, y as u32)?.mismatches)
            } else {
                None
            };
            println!(
                "{name} {w}x{h} origin=({x},{y}) image={} frame={}/{} first={:?}",
                inner.map_or("cropped".into(), |v| v.to_string()),
                report.mismatches,
                report.compared,
                report.first
            );
            failed |= report.mismatches != 0;
            if (w, h) == (800, 600) {
                std::fs::create_dir_all("results")?;
                shot.save(format!("results/{name}-buffer.png"))?;
            }
        }
    }

    if failed {
        return Err("GPU mismatch".into());
    }
    Ok(())
}

#[path = "verify-gpu/reference.rs"]
mod reference;

fn verify_transparency(gpu: &Gpu) -> Result<()> {
    let clear = image::RgbaImage::from_pixel(96, 64, image::Rgba([255, 0, 0, 0]));
    let mut r = Renderer::new(gpu, &clear, FORMAT)?;
    for filter in Filter::ALL {
        r.scale_filters = ScaleFilters::both(filter);
        for (mode, w, h) in [
            (ViewMode::Actual, 113, 71),
            (ViewMode::Actual, 81, 49),
            (ViewMode::Zoom(2.5), 89, 75),
            (ViewMode::Fit, 207, 128),
            (ViewMode::Fit, 48, 41),
        ] {
            let size = mode.size((w, h), clear.dimensions());
            let [ox, oy] = origin((w, h), size);
            let shot = capture(gpu, &mut r, mode, w, h)?;
            for (x, y, p) in shot.enumerate_pixels() {
                let (u, v) = ((x as i32 - ox) as u32, (y as i32 - oy) as u32);
                let gray = if u < size.0 && v < size.1 {
                    reference::checker(u, v)
                } else {
                    0
                };
                assert_eq!(p.0, [gray; 3], "{filter} {mode:?} {x},{y}");
            }
        }
        println!("checkerboard {filter} 16x16 actual/crop/up/down mismatches=0");
    }
    Ok(())
}

fn verify_svg(gpu: &Gpu) -> Result<()> {
    use r9view::decoder::Decoded;
    use r9view::decoder::Decoder;
    let path = "tests/fixtures/formats/embedded.svg";
    let (tx, rx) = std::sync::mpsc::channel();
    let decoder = Decoder::spawn(path.into(), move |event| tx.send(event).is_ok())?;
    let receive = || rx.recv_timeout(std::time::Duration::from_secs(5));
    let Decoded::SvgReady(intrinsic) = receive()? else {
        return Err("expected SVG size".into());
    };
    assert_eq!(intrinsic, (120, 32));
    let mode = ViewMode::Fit;
    let size = mode.size((480, 160), intrinsic);
    decoder.request_svg(size)?;
    let Decoded::Loaded {
        first,
        svg_size: Some(original),
        info,
        ..
    } = receive()?
    else {
        return Err("missing initial SVG".into());
    };
    assert_eq!(first.dimensions(), (480, 128));
    assert_eq!(original, intrinsic);
    assert!(
        info.text(original, (480, 160), mode, None)
            .contains("120 × 32 px | 400.00%")
    );
    assert!(info.text(original, (599, 160), mode, None).contains("499.17%"));
    assert!(info.text(original, (60, 160), mode, None).contains("50.00%"));
    let mut r = Renderer::new(gpu, &first, FORMAT)?;
    r.set_svg(original);
    let direct = capture(gpu, &mut r, mode, 480, 160)?;
    direct.save("results/transparency.png")?;
    r.transform(r9view::render::Transform::RotateRight);
    assert_eq!(r.dimensions, (32, 120));
    assert_eq!(r.svg_size(), Some((128, 480)));
    let mut rotated = Renderer::new(gpu, &image::imageops::rotate90(&*first), FORMAT)?;
    rotated.set_svg((32, 120));
    assert_eq!(
        capture(gpu, &mut r, mode, 160, 480)?,
        capture(gpu, &mut rotated, mode, 160, 480)?
    );
    r.transform(r9view::render::Transform::RotateLeft);
    let mut bitmap = Renderer::new(gpu, &load(path)?, FORMAT)?;
    let old = capture(gpu, &mut bitmap, mode, 480, 160)?;
    let diff = r9view::compare(&direct, &old, 0, 0)?.mismatches;
    assert!(diff > 0);
    println!("svg 400% direct_vs_bitmap_differences={diff}");
    for filter in Filter::ALL {
        r.scale_filters = ScaleFilters::both(filter);
        assert_eq!(direct, capture(gpu, &mut r, mode, 480, 160)?);
    }

    for (mode, w, h) in [
        (ViewMode::ShrinkOnly, 61, 57),
        (ViewMode::ShrinkOnly, 481, 159),
        (ViewMode::Fit, 61, 57),
        (ViewMode::Zoom(3.25), 183, 93),
        (ViewMode::Actual, 481, 159),
        (ViewMode::Fit, 480, 160),
    ] {
        let size = mode.size((w, h), original);
        decoder.request_svg(size)?;
        let Decoded::SvgFrame(Ok(image)) = receive()? else {
            return Err("SVG rerender failed".into());
        };
        assert_eq!(image.dimensions(), size);
        r.update_svg(gpu, &image)?;
        assert_eq!(r.dimensions, intrinsic);
        let shot = capture(gpu, &mut r, mode, w, h)?;
        let mut exact = Renderer::new(gpu, &image, FORMAT)?;
        assert_eq!(shot, capture(gpu, &mut exact, ViewMode::Actual, w, h)?);
        if mode == ViewMode::Actual {
            assert_eq!(*image, load(path)?);
        }

        if w == 480 {
            assert_eq!(direct, shot);
        }
        println!("svg {mode:?} content={w}x{h} texture={size:?} mismatches=0");
    }
    Ok(())
}

fn verify_fit(gpu: &Gpu) -> Result<()> {
    let alpha = image::RgbaImage::from_fn(79, 43, |x, y| {
        image::Rgba([(x * 17) as u8, (y * 31) as u8, 255, ((x + y) * 51 % 306) as u8])
    });
    let mut failed = false;
    for (name, src) in [
        ("position", load("tests/fixtures/position.png")?),
        ("checker", load("tests/fixtures/checker.png")?),
        ("oriented", load("tests/fixtures/oriented.jpg")?),
        ("alpha", alpha),
    ] {
        let mut r = Renderer::new(gpu, &src, FORMAT)?;
        for (sw, sh) in [(800, 600), (811, 600), (195, 263), (37, 29), (1, 1), src.dimensions()] {
            let (w, h) = ViewMode::Fit.size((sw, sh), src.dimensions());
            let left = (sw - w) / 2;
            let top = (sh - h) / 2;
            for (label, filter) in [
                ("bilinear", Filter::Bilinear),
                ("area", Filter::Area),
                ("catmull-rom", Filter::CatmullRom),
                ("mitchell", Filter::Mitchell),
                ("fit", Filter::Lanczos3),
            ] {
                r.scale_filters = ScaleFilters::both(filter);
                let shot = capture(gpu, &mut r, ViewMode::Fit, sw, sh)?;
                let expected = reference::resize(&src, w, h, filter);
                let mut max_error = 0;
                let mut margin_errors = 0;
                for (x, y, p) in shot.enumerate_pixels() {
                    if (left..left + w).contains(&x) && (top..top + h).contains(&y) {
                        let q = expected.get_pixel(x - left, y - top);
                        for k in 0..3 {
                            max_error = max_error.max(p[k].abs_diff(q[k]));
                        }
                    } else if p.0 != [0; 3] {
                        margin_errors += 1;
                    }
                }
                println!(
                    "{label} {name} {sw}x{sh} display={w}x{h} max_channel_error={max_error} margin_errors={margin_errors}"
                );
                let tolerance = if (w, h) == src.dimensions() && name != "alpha" {
                    0
                } else {
                    2
                };
                failed |= max_error > tolerance || margin_errors != 0;
            }
        }
    }

    if failed {
        return Err("fit verification failed".into());
    }
    Ok(())
}

fn verify_nearest(gpu: &Gpu) -> Result<()> {
    let alpha = image::RgbaImage::from_fn(31, 18, |x, y| {
        image::Rgba([(x * 7) as u8, (y * 11) as u8, 255, ((x + y) * 17) as u8])
    });
    for (name, src) in [
        ("checker", load("tests/fixtures/checker.png")?),
        ("position", load("tests/fixtures/position.png")?),
        ("oriented", load("tests/fixtures/oriented.jpg")?),
        ("alpha", alpha),
    ] {
        let mut r = Renderer::new(gpu, &src, FORMAT)?;
        r.scale_filters = ScaleFilters::both(Filter::Nearest);
        let (iw, ih) = src.dimensions();
        // Both checker colors are needed for each texel: the destination
        // tile may differ from the source tile after nearest scaling.
        let base = capture(gpu, &mut r, ViewMode::Actual, iw, ih)?;
        let alternate = if name == "alpha" {
            let mut shifted = image::RgbaImage::new(iw + 16, ih);
            image::imageops::replace(&mut shifted, &src, 16, 0);
            let mut other = Renderer::new(gpu, &shifted, FORMAT)?;
            Some(capture(gpu, &mut other, ViewMode::Actual, iw + 16, ih)?)
        } else {
            None
        };
        for (sw, sh) in [(iw * 2, ih * 2), (801, 600), (256, 301), (37, 29), (1, 1), (iw, ih)] {
            let (w, h) = ViewMode::Fit.size((sw, sh), (iw, ih));
            let shot = capture(gpu, &mut r, ViewMode::Fit, sw, sh)?;
            let sample = |i: u32, n: u32, m: u32| ((i as f64 + 0.5) * n as f64 / m as f64).floor() as u32;
            let expected = image::RgbImage::from_fn(w, h, |x, y| {
                let (u, v) = (sample(x, iw, w), sample(y, ih, h));
                if let Some(shifted) = &alternate
                    && reference::checker(x, y) != reference::checker(u, v)
                {
                    *shifted.get_pixel(u + 16, v)
                } else {
                    *base.get_pixel(u, v)
                }
            });
            let mut frame = image::RgbImage::new(sw, sh);
            image::imageops::replace(&mut frame, &expected, ((sw - w) / 2).into(), ((sh - h) / 2).into());
            let report = r9view::compare(&frame, &shot, 0, 0)?;
            println!(
                "nearest {name} {sw}x{sh} display={w}x{h} mismatches={}/{}",
                report.mismatches, report.compared
            );
            if report.mismatches != 0 {
                return Err(format!("nearest mismatch: {:?}", report.first).into());
            }
        }
    }
    Ok(())
}

fn verify_formats(gpu: &Gpu) -> Result<()> {
    let mut paths = Vec::new();
    for dir in ["tests/fixtures/decode", "tests/fixtures/formats"] {
        for entry in std::fs::read_dir(dir)? {
            paths.push(entry?.path());
        }
    }

    paths.sort();
    for path in paths {
        let media = r9view::load_media(&path)?;
        let (w, h) = media.first.dimensions();
        let mut r = Renderer::new_image(gpu, &media.first, FORMAT, media.animation.is_some())?;
        let mut pixels = media.first;
        let mut animation = media.animation;
        let count = if animation.is_some() { 3 } else { 1 };
        for index in 0..count {
            if index > 0 {
                let (playback, source) = animation.as_mut().unwrap();
                playback.start(std::time::Instant::now());
                pixels = playback
                    .advance(playback.deadline().ok_or("early end")?)
                    .ok_or("frame unavailable")?;
                r.update_frame(gpu, &pixels)?;
                if let Some(frame) = source.read_next()? {
                    playback.supply(frame);
                }
            }
            let actual = capture(gpu, &mut r, ViewMode::Actual, w, h)?;
            for ((x, y, src), dst) in pixels.enumerate_pixels().zip(actual.pixels()) {
                if src[3] == 255 && src.0[..3] != dst.0 || src[3] == 0 && dst.0 != [reference::checker(x, y); 3] {
                    return Err(format!("{} frame {index} RGB mismatch", path.display()).into());
                }
            }
        }
        println!(
            "format {} {w}x{h} frames={count} opaque_and_transparent_mismatches=0",
            path.display()
        );
    }
    Ok(())
}

fn verify_empty_window(gpu: &Gpu) -> Result<()> {
    let mut renderer = Renderer::new(gpu, &image::RgbaImage::new(1, 1), FORMAT)?;
    renderer.empty = true;
    renderer.set_status_text((800, 624), 1., r9view::status::open_hint());
    for mode in [ViewMode::Fit, ViewMode::Actual] {
        let frame = capture(gpu, &mut renderer, mode, 800, 624)?;
        assert!(frame.rows().take(600).flatten().all(|p| p.0 == [0; 3]));
        assert!(frame.rows().skip(600).flatten().any(|p| p[0] > 150));
    }

    renderer.replace_image(gpu, &image::RgbaImage::new(32, 16), FORMAT, false, None)?;
    let transparent = capture(gpu, &mut renderer, ViewMode::Actual, 32, 16)?;
    assert_eq!(transparent[(0, 0)].0, renderer.checkerboard.color1);
    assert_eq!(transparent[(16, 0)].0, renderer.checkerboard.color2);

    let (media, info) = r9view::load_with_info("tests/fixtures/position.png")?;
    renderer.replace_image(gpu, &media.first, FORMAT, false, None)?;
    let mut direct = Renderer::new(gpu, &media.first, FORMAT)?;
    for r in [&mut renderer, &mut direct] {
        r.set_status((800, 624), 1., ViewMode::Fit, &info);
    }
    let opened = capture(gpu, &mut renderer, ViewMode::Fit, 800, 624)?;
    let direct = capture(gpu, &mut direct, ViewMode::Fit, 800, 624)?;
    // Rendering the open hint first changes glyph atlas coordinates. Sampling
    // a glyph edge can round differently by one level in the status strip.
    for (x, y, pixel) in opened.enumerate_pixels() {
        let expected = direct.get_pixel(x, y);
        if y < 600 {
            assert_eq!(pixel, expected, "image pixel at {x},{y}");
        } else {
            assert!(
                pixel.0.iter().zip(expected.0).all(|(a, b)| a.abs_diff(b) <= 1),
                "status pixel at {x},{y}"
            );
        }
    }
    Ok(())
}

fn verify_zoom(gpu: &Gpu) -> Result<()> {
    let image = image::RgbaImage::from_fn(83, 61, |x, y| {
        image::Rgba([(x * 5) as u8, (y * 9) as u8, (x + y) as u8, 255])
    });
    let mut r = Renderer::new(gpu, &image, FORMAT)?;
    let mode = ViewMode::Zoom(3.25);
    let content = (120, 96);
    let full = mode.size(content, image.dimensions());
    for filter in Filter::ALL {
        r.scale_filters = ScaleFilters::both(filter);
        r.prepare_scrollbars(full, 1., mode);
        let reference = capture(gpu, &mut r, mode, full.0, full.1)?;
        r.prepare_scrollbars(content, 1., mode);
        let (w, h) = r.scroll.viewport();
        for delta in [0., 1000., -1000.] {
            r.scroll.wheel(delta, delta, false);
            let [left, top] = r.scroll.origin(content, full);
            let shot = capture(gpu, &mut r, mode, content.0, content.1)?;
            for y in 0..h {
                for x in 0..w {
                    let expected = reference[(x + (-left) as u32, y + (-top) as u32)];
                    assert_eq!(shot[(x, y)], expected, "{filter:?} at {x},{y} origin {left},{top}");
                }
            }
        }
    }
    // A high magnification exceeds the texture limit and the final
    // columns overflow a 32-bit product of source and destination sizes.
    let image = image::RgbaImage::from_fn(10000, 2, |x, _| image::Rgba([x as u8, 0, 0, 255]));
    let mut r = Renderer::new(gpu, &image, FORMAT)?;
    let mode = ViewMode::Zoom(64.);
    r.prepare_scrollbars(content, 1., mode);
    r.scroll.wheel(-1e6, 0., false);
    let w = r.scroll.viewport().0;
    for filter in [Filter::Nearest, Filter::Area] {
        r.scale_filters = ScaleFilters::both(filter);
        let shot = capture(gpu, &mut r, mode, content.0, content.1)?;
        for x in 0..w {
            assert_eq!(shot[(x, 0)][0], ((640000 - w + x) / 64) as u8, "{filter:?}");
        }
    }
    println!("zoom: all filters match full image crops and high zoom reaches the last column");
    Ok(())
}

fn verify_scrollbars(gpu: &Gpu) -> Result<()> {
    let (media, info) = r9view::load_with_info("tests/fixtures/position.png")?;
    let mut r = Renderer::new(gpu, &media.first, FORMAT)?;
    let actual = ViewMode::Actual;
    let content = (400, 300);
    r.set_status((400, 324), 1., actual, &info);
    for (delta, x, y) in [(0., 63, 113), (1000., 0, 0), (-1000., 126, 226)] {
        r.scroll.wheel(delta, delta, false);
        r.prepare_scrollbars(content, 1., actual);
        assert_eq!(r.scroll.viewport(), (386, 286));
        let shot = capture(gpu, &mut r, actual, 400, 324)?;
        for j in 0..286 {
            for i in 0..386 {
                assert_eq!(shot.get_pixel(i, j).0, media.first.get_pixel(i + x, j + y).0[..3]);
            }
        }
        let track = shot.get_pixel(399, 299);
        assert!((0..286).any(|y| shot.get_pixel(393, y) != track));
        assert!((0..386).any(|x| shot.get_pixel(x, 293) != track));
        if delta == 0. {
            shot.save("results/scrollbars.png")?;
        }
    }
    r.prepare_scrollbars(content, 1., ViewMode::Fit);
    assert_eq!(r.scroll.viewport(), content);
    r.set_status((400, 324), 1., ViewMode::Fit, &info);
    let fit = capture(gpu, &mut r, ViewMode::Fit, 400, 324)?;
    let mut direct = Renderer::new(gpu, &media.first, FORMAT)?;
    direct.set_status((400, 324), 1., ViewMode::Fit, &info);
    assert_eq!(fit, capture(gpu, &mut direct, ViewMode::Fit, 400, 324)?);
    println!("scrollbars: center and both extremes match, Fit restored");
    Ok(())
}

fn verify_toast(gpu: &Gpu) -> Result<()> {
    let (media, info) = r9view::load_with_info("tests/fixtures/bounce.gif")?;
    let mut renderer = Renderer::new(gpu, &media.first, FORMAT)?;
    let mode = ViewMode::Fit;
    let size = (800, 486);
    renderer.set_status(size, 1.5, mode, &info);
    let plain = capture(gpu, &mut renderer, mode, size.0, size.1)?;
    renderer.set_toast((800, 450), 1.5, Some("画像を開けません: sample.png"));
    let shown = capture(gpu, &mut renderer, mode, size.0, size.1)?;
    assert_ne!(shown, plain);
    assert!(plain.rows().skip(450).flatten().eq(shown.rows().skip(450).flatten()));
    assert!(plain.rows().take(330).flatten().eq(shown.rows().take(330).flatten()));
    renderer.set_toast_opacity(0.5);
    let halfway = capture(gpu, &mut renderer, mode, size.0, size.1)?;
    assert_ne!(halfway, plain);
    assert_ne!(halfway, shown);
    renderer.set_toast_opacity(0.);
    assert_eq!(capture(gpu, &mut renderer, mode, size.0, size.1)?, plain);
    renderer.set_toast((800, 450), 1.5, None);
    assert_eq!(capture(gpu, &mut renderer, mode, size.0, size.1)?, plain);
    shown.save("results/toast.png")?;
    println!("toast status_mismatches=0 dismissed_mismatches=0");
    Ok(())
}

fn verify_status(gpu: &Gpu) -> Result<()> {
    let (media, info) = r9view::load_with_info("tests/fixtures/oriented.jpg")?;
    let src = media.first;
    let mut renderer = Renderer::new(gpu, &src, FORMAT)?;
    for mode in [ViewMode::Fit, ViewMode::Actual] {
        let plain = capture(gpu, &mut renderer, mode, 800, 600)?;
        renderer.set_status((800, 636), 1.5, mode, &info);
        let full = capture(gpu, &mut renderer, mode, 800, 636)?;
        assert_eq!(image::imageops::crop_imm(&full, 0, 0, 800, 600).to_image(), plain);
        assert!(full.rows().skip(600).flatten().any(|p| p[0] > 150));
        if mode == ViewMode::Actual {
            full.save("results/status.png")?;
            renderer.scale_filters = ScaleFilters::both(Filter::Nearest);
            renderer.set_status((800, 636), 1.5, mode, &info);
            let changed = capture(gpu, &mut renderer, mode, 800, 636)?;
            assert_eq!(full, changed);
        }
        println!(
            "status {mode:?} dimensions={:?} content=800x600 mismatches=0",
            src.dimensions()
        );
    }

    for (path, name, label, output) in [
        (
            "tests/fixtures/decode/cycle.jxl",
            "clip.jxl",
            "JPEG XL (Animated)",
            "results/status-animated.png",
        ),
        (
            "tests/fixtures/position.png",
            "image.jpg",
            "PNG ⚠ Extension .jpg",
            "results/status-warning.png",
        ),
    ] {
        let (media, info) = r9view::decode_with_info(std::path::Path::new(name), std::fs::read(path)?)?;
        let mut r = Renderer::new_image(gpu, &media.first, FORMAT, media.animation.is_some())?;
        let line = info.text(r.dimensions, (800, 600), ViewMode::Actual, None);
        assert!(line.starts_with(label));
        r.set_status((800, 636), 1.5, ViewMode::Actual, &info);
        let shot = capture(gpu, &mut r, ViewMode::Actual, 800, 636)?;
        image::imageops::crop_imm(&shot, 0, 600, 800, 36)
            .to_image()
            .save(output)?;
        println!("status {line}");
    }
    Ok(())
}

fn verify_scale_filters(gpu: &Gpu) -> Result<()> {
    let src = image::RgbaImage::from_fn(32, 24, |x, y| {
        let v = ((x + y) % 2 * 255) as u8;
        image::Rgba([v, v, v, 255])
    });
    let mut r = Renderer::new(gpu, &src, FORMAT)?;
    r.scale_filters = ScaleFilters {
        upscale: Filter::Nearest,
        downscale: Filter::Area,
    };
    for mode in [ViewMode::Fit, ViewMode::Zoom(1.5)] {
        let shot = capture(gpu, &mut r, mode, 48, 36)?;
        assert_eq!(r.active_scale((48, 36), mode), Some(Scale::Up));
        assert!(shot.pixels().all(|p| matches!(p[0], 0 | 255)));

        for mode in [ViewMode::Fit, ViewMode::ShrinkOnly, ViewMode::Zoom(0.5)] {
            assert_eq!(r.active_scale((16, 12), mode), Some(Scale::Down));
            let shot = capture(gpu, &mut r, mode, 16, 12)?;
            assert!(shot.pixels().all(|p| p[0].abs_diff(188) <= 1));
        }
        assert_eq!(r.active_scale((48, 36), ViewMode::ShrinkOnly), None);
    }
    println!("independent upscale/downscale filters: Nearest and Area");
    Ok(())
}

fn verify_integer_zoom(gpu: &Gpu) -> Result<()> {
    let src = image::RgbaImage::from_fn(32, 24, |x, y| image::Rgba([x as u8, y as u8, 255, 255]));
    let mut r = Renderer::new(gpu, &src, FORMAT)?;
    r.scale_filters = ScaleFilters::both(Filter::Nearest);
    r.replace_image(gpu, &src, FORMAT, false, None)?;
    assert_eq!(
        capture(gpu, &mut r, ViewMode::ShrinkOnly, 96, 72)?,
        capture(gpu, &mut r, ViewMode::Actual, 96, 72)?
    );
    assert_eq!(
        capture(gpu, &mut r, ViewMode::ShrinkOnly, 16, 10)?,
        capture(gpu, &mut r, ViewMode::Fit, 16, 10)?
    );
    for (w, h, factor) in [(63, 49, 1), (95, 72, 2), (96, 71, 2), (96, 72, 3)] {
        let frame = capture(gpu, &mut r, ViewMode::Zoom(f64::from(factor)), w, h)?;
        let mut expected = image::RgbImage::new(w, h);
        let left = (w - 32 * factor) / 2;
        let top = (h - 24 * factor) / 2;
        for y in 0..24 * factor {
            for x in 0..32 * factor {
                expected.put_pixel(
                    left + x,
                    top + y,
                    image::Rgb([(x / factor) as u8, (y / factor) as u8, 255]),
                );
            }
        }
        assert_eq!(frame, expected);
        println!("integer {w}x{h} factor={factor} mismatches=0");
    }
    Ok(())
}

fn verify_menu(gpu: &Gpu) -> Result<()> {
    let src = load("tests/fixtures/oriented.jpg")?;
    let mut r = Renderer::new(gpu, &src, FORMAT)?;
    let base = capture(gpu, &mut r, ViewMode::Fit, 800, 600)?;
    for scale in [1., 1.25, 1.5, 1.75, 2.] {
        let mut menu = Menu::open((145., 95.), (800, 600), scale);
        let parent = capture_with_menu(gpu, &mut r, ViewMode::Fit, 800, 600, Some(&menu))?;
        for _ in 0..4 {
            menu.step(false);
        }

        assert!(menu.enter());
        menu.step(true);
        menu.step(true);
        let [x, y] = menu.origin();
        let (w, h) = menu.size();

        let shot = capture_with_menu(gpu, &mut r, ViewMode::Fit, 800, 600, Some(&menu))?;
        let mut changed = 0;
        for (i, j, p) in shot.enumerate_pixels() {
            if p != base.get_pixel(i, j) {
                if !(x..x + w).contains(&i) || !(y..y + h).contains(&j) {
                    return Err("menu drew outside its bounds".into());
                }
                changed += 1;
            }
        }

        if changed < w * h / 3 || shot == parent || parent == base {
            return Err("menu missing".into());
        }
        println!("menu scale={scale} size={w}x{h} changed={changed} outside=0");
        if scale == 1.25 {
            std::fs::create_dir_all("results")?;
            parent.save("results/menu-parent.png")?;
            let mut edited = Menu::open((145., 95.), (800, 600), scale);
            let mut orientation = r9view::render::Orientation::default();
            orientation.apply(r9view::render::Transform::RotateRight);
            edited.set_orientation(orientation);
            let enabled = capture_with_menu(gpu, &mut r, ViewMode::Fit, 800, 600, Some(&edited))?;
            assert!(enabled != parent);
            enabled.save("results/menu-edited.png")?;
            let mut zoom = Menu::open((145., 95.), (800, 600), scale);
            for _ in 0..5 {
                zoom.step(false);
            }

            assert!(zoom.enter());
            zoom.step(true);
            capture_with_menu(gpu, &mut r, ViewMode::ShrinkOnly, 800, 600, Some(&zoom))?
                .save("results/menu-zoom.png")?;
            shot.save("results/menu.png")?;
        }
    }

    if base != capture(gpu, &mut r, ViewMode::Fit, 800, 600)? {
        return Err("menu changed underlying rendering".into());
    }
    Ok(())
}

fn verify_native_menu(gpu: &Gpu) -> Result<()> {
    use r9view::menu::Frame;
    use r9view::menu::Submenu;
    use winit::window::Theme;

    let mut renderer = Renderer::new(gpu, &load("tests/fixtures/oriented.jpg")?, FORMAT)?;
    for scale in [1., 1.25, 1.5, 1.75, 2.] {
        let mut frame = Frame {
            menu: Menu::popup(scale),
            mode: ViewMode::Fit,
            scale_filters: ScaleFilters {
                upscale: Filter::Area,
                downscale: Filter::Lanczos3,
            },
            active: Some(Scale::Up),
            theme: Theme::Dark,
        };
        let plain = renderer.menu_pixels(gpu, &frame, false, false)?;
        for submenu in [
            Submenu::Zoom,
            Submenu::Filters(Scale::Up),
            Submenu::Filters(Scale::Down),
        ] {
            assert!(
                frame
                    .menu
                    .panel_point(false, 50., f64::from(submenu.branch_rect().0) + 16.)
            );
            assert_eq!(frame.menu.submenu(), Some(submenu));
            frame.menu.panel_point(true, 50., 86.);
            for child in [false, true] {
                let (w, h) = frame.menu.panel_pixel_size(child);
                let dark = renderer.menu_pixels(gpu, &frame, child, false)?;
                assert_eq!(dark.len(), (w * h * 4) as usize);
                assert_eq!(dark[3], 0);
                let pixels = dark.as_chunks::<4>().0;
                assert!(pixels.iter().any(|p| (1..255).contains(&p[3])));
                assert!(pixels.iter().all(|p| p[..3].iter().all(|c| *c <= p[3])));
                if !child {
                    assert!(dark != plain);
                }
                assert_eq!(child, dark == renderer.menu_pixels(gpu, &frame, child, true)?);
                frame.theme = Theme::Light;
                assert!(dark != renderer.menu_pixels(gpu, &frame, child, false)?);
                frame.theme = Theme::Dark;
            }
        }
        println!("native menu scale={scale} premultiplied=true");
    }
    Ok(())
}

fn verify_themes(gpu: &Gpu) -> Result<()> {
    use winit::window::Theme;

    let (media, info) = r9view::load_with_info("tests/fixtures/oriented.jpg")?;
    let mut r = Renderer::new(gpu, &media.first, FORMAT)?;
    let mut menu = Menu::open((145., 95.), (800, 600), 1.25);
    for _ in 0..3 {
        menu.step(false);
    }

    assert!(menu.enter());
    menu.step(true);
    menu.step(true);
    let mut draw = |theme| {
        r.theme = theme;
        r.set_status((800, 630), 1.25, ViewMode::Fit, &info);
        capture_with_menu(gpu, &mut r, ViewMode::Fit, 800, 630, Some(&menu))
    };
    let dark = draw(Theme::Dark)?;
    let light = draw(Theme::Light)?;
    assert_eq!(dark, draw(Theme::Dark)?);
    let [x, y] = menu.origin();
    let (w, h) = menu.size();
    assert_ne!(dark.get_pixel(x + 10, y + 10), light.get_pixel(x + 10, y + 10));
    assert_ne!(dark.get_pixel(0, 615), light.get_pixel(0, 615));
    for (i, j, p) in dark.enumerate_pixels() {
        if j < 600 && !((x..x + w).contains(&i) && (y..y + h).contains(&j)) {
            assert_eq!(p, light.get_pixel(i, j), "theme changed image at {i},{j}");
        }
    }
    dark.save("results/theme-dark.png")?;
    light.save("results/theme-light.png")?;
    Ok(())
}

fn verify_gif(gpu: &Gpu) -> Result<()> {
    use r9view::decoder::Decoded;
    use r9view::decoder::Decoder;
    let (tx, rx) = std::sync::mpsc::channel();
    let decoder = Decoder::spawn("tests/fixtures/bounce.gif".into(), move |event| tx.send(event).is_ok())?;
    let receive = || rx.recv_timeout(std::time::Duration::from_secs(5));
    let Decoded::Loaded {
        first,
        playback: Some(mut p),
        ..
    } = receive()?
    else {
        return Err("expected animated GIF".into());
    };
    let mut r = Renderer::new_image(gpu, &first, FORMAT, true)?;
    let mut current = first.clone();
    let start = std::time::Instant::now();
    p.start(start);
    let mut max_error = 0;
    let mut elapsed = 0;
    let frames = 50;
    for i in 0..frames {
        if i != 0 {
            let due = p.deadline().ok_or("unexpected GIF end")?;
            elapsed = (due - start).as_millis();
            current = p.advance(due).ok_or("missing GIF frame")?;
            decoder.request_next()?;
            r.update_frame(gpu, &current)?;
        }
        let raw = capture(gpu, &mut r, ViewMode::Actual, 320, 180)?;
        if raw.pixels().zip(current.pixels()).any(|(a, b)| a.0 != b.0[..3]) {
            return Err(format!("GIF frame {i} actual-size mismatch").into());
        }
        // Keep filter and dimensions unchanged for consecutive updates to exercise
        // horizontal pass reuse across changing source pixels.
        r.scale_filters.downscale = Filter::ALL[i * Filter::ALL.len() / frames];
        let fit = capture(gpu, &mut r, ViewMode::Fit, 160, 90)?;
        let expected = if r.scale_filters.downscale == Filter::Nearest {
            image::RgbImage::from_fn(160, 90, |x, y| *raw.get_pixel(x * 2 + 1, y * 2 + 1))
        } else {
            reference::resize(&current, 160, 90, r.scale_filters.downscale)
        };
        let error = expected
            .as_raw()
            .iter()
            .zip(fit.as_raw())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        max_error = max_error.max(error);
        if error > 2 || (r.scale_filters.downscale == Filter::Nearest && error != 0) {
            return Err(format!("GIF frame {i} fit error {error}").into());
        }

        if i != 0 {
            let Decoded::Next(Some(frame)) = receive()? else {
                return Err("missing decoded frame".into());
            };
            p.supply(frame);
        }

        if i == 1 && current == first {
            return Err("GIF did not advance".into());
        }
    }

    if !std::sync::Arc::ptr_eq(&current, &first) || elapsed != 2000 {
        return Err("GIF loop or delay mismatch".into());
    }
    println!(
        "gif frames=49 cache_reused=true loop_ms={elapsed} frames_checked={frames} actual_mismatches=0 filters={} fit_max_channel_error={max_error}",
        Filter::ALL.len()
    );
    Ok(())
}

fn verify_slide(gpu: &Gpu) -> Result<()> {
    use std::time::Duration;
    use std::time::Instant;
    let start = Instant::now();
    let middle = start + Duration::from_millis(125);
    // Non-symmetric markers reveal the displacement even in the overlap.
    let old = image::RgbaImage::from_fn(32, 8, |x, _| image::Rgba([if x < 9 { 0 } else { 255 }, 0, 0, 255]));
    let new = image::RgbaImage::from_fn(32, 8, |x, _| image::Rgba([0, 0, if x > 21 { 0 } else { 255 }, 255]));
    for (direction, sign) in [(Direction::Next, 1), (Direction::Previous, -1)] {
        let cases = std::iter::once((ViewMode::Actual, Filter::default()))
            .chain(Filter::ALL.map(|filter| (ViewMode::Fit, filter)));
        for (mode, filter) in cases {
            let mut r = Renderer::new(gpu, &old, FORMAT)?;
            r.scale_filters = ScaleFilters::both(filter);
            let transition = Some(Transition {
                mode,
                size: (64, 16),
                direction: Some(direction),
            });
            let before = capture(gpu, &mut r, mode, 64, 16)?;
            let mut target = Renderer::new(gpu, &new, FORMAT)?;
            target.scale_filters = ScaleFilters::both(filter);
            let after = capture(gpu, &mut target, mode, 64, 16)?;
            r.replace_image(gpu, &new, FORMAT, false, transition)?;
            assert!(r.advance_fade(start));
            assert_eq!(capture(gpu, &mut r, mode, 64, 16)?, before);
            r.advance_fade(middle);
            let shot = capture(gpu, &mut r, mode, 64, 16)?;
            for (x, y, pixel) in shot.enumerate_pixels() {
                let half = |img: &image::RgbImage, dx: i32, channel: usize| match img
                    .get_pixel_checked((x as i32 + dx) as u32, y)
                {
                    Some(p) => reference::encode(reference::linear(p[channel]) * 0.5),
                    _ => 0,
                };
                let expected = [half(&before, 4 * sign, 0), 0, half(&after, -4 * sign, 2)];
                for (actual, reference) in pixel.0.into_iter().zip(expected) {
                    assert!(
                        actual.abs_diff(reference) <= 1,
                        "slide at {x},{y}: {actual} vs {reference}"
                    );
                }
            }
            r.replace_image(gpu, &old, FORMAT, false, transition)?;
            r.advance_fade(middle);
            assert_eq!(capture(gpu, &mut r, mode, 64, 16)?, shot);
            assert!(!r.advance_fade(middle + Duration::from_millis(250)));
            assert_eq!(capture(gpu, &mut r, mode, 64, 16)?, before);
            println!(
                "slide {mode:?} {filter} incoming_offset={} outgoing_offset={} interrupted=continuous",
                4 * sign,
                -4 * sign
            );
        }
    }
    Ok(())
}

fn verify_crossfade(gpu: &Gpu) -> Result<()> {
    use std::time::Duration;
    use std::time::Instant;
    let red = image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]));
    let blue = image::RgbaImage::from_pixel(3, 1, image::Rgba([0, 0, 255, 255]));
    let mut r = Renderer::new(gpu, &red, FORMAT)?;
    let mode = ViewMode::Actual;
    let transition = Some(Transition {
        mode,
        size: (3, 1),
        direction: None,
    });
    let start = Instant::now();
    r.replace_image(gpu, &blue, FORMAT, false, transition)?;
    for (ms, center, edge) in [
        (0, [255, 0, 0], [0, 0, 0]),
        (125, [188, 0, 188], [0, 0, 188]),
        (250, [0, 0, 255], [0, 0, 255]),
    ] {
        assert_eq!(r.advance_fade(start + Duration::from_millis(ms)), ms < 250);
        let shot = capture(gpu, &mut r, mode, 3, 1)?;
        for (pixel, expected) in shot.pixels().zip([edge, center, edge]) {
            for (actual, reference) in pixel.0.into_iter().zip(expected) {
                assert!(
                    actual.abs_diff(reference) <= u8::from(ms == 125),
                    "crossfade {ms}ms: {actual} vs {reference}"
                );
            }
        }
        println!(
            "crossfade {ms}ms center={:?} edge={:?}",
            shot.get_pixel(1, 0).0,
            shot.get_pixel(0, 0).0
        );
    }
    r.replace_image(gpu, &red, FORMAT, false, transition)?;
    r.advance_fade(start);
    let middle = start + Duration::from_millis(125);
    r.advance_fade(middle);
    let before = capture(gpu, &mut r, mode, 3, 1)?;
    r.replace_image(gpu, &blue, FORMAT, false, transition)?;
    assert!(r.advance_fade(middle));
    assert_eq!(before, capture(gpu, &mut r, mode, 3, 1)?);
    let resized = capture(gpu, &mut r, mode, 5, 1)?;
    assert!(!r.advance_fade(middle));
    assert_eq!(resized.get_pixel(2, 0).0, [0, 0, 255]);
    // Rapid navigation finishes the blend while the next image is loading.
    r.replace_image(gpu, &red, FORMAT, false, transition)?;
    assert!(r.advance_fade(start));
    assert!(r.advance_fade(middle));
    assert!(r.finish_transition());
    assert!(!r.advance_fade(middle));
    assert_eq!(capture(gpu, &mut r, mode, 3, 1)?.get_pixel(1, 0).0, [255, 0, 0]);
    r.replace_image(gpu, &blue, FORMAT, false, None)?;
    assert!(!r.advance_fade(middle));
    assert!(capture(gpu, &mut r, mode, 3, 1)?.pixels().all(|p| p.0 == [0, 0, 255]));
    println!("crossfade interrupted=continuous resize=complete rapid=instant");
    Ok(())
}

fn verify_replace(gpu: &Gpu) -> Result<()> {
    let mut r = Renderer::new(gpu, &load("tests/fixtures/position.png")?, FORMAT)?;
    let filters = ScaleFilters {
        upscale: Filter::Nearest,
        downscale: Filter::Area,
    };
    r.scale_filters = filters;
    for path in [
        "tests/fixtures/bounce.gif",
        "tests/fixtures/oriented.jpg",
        "tests/fixtures/checker.png",
    ] {
        let media = r9view::load_media(path)?;
        r.replace_image(gpu, &media.first, FORMAT, media.animation.is_some(), None)?;
        let (w, h) = media.first.dimensions();
        let shot = capture(gpu, &mut r, ViewMode::Actual, w, h)?;
        let rgb = image::DynamicImage::ImageRgba8(std::sync::Arc::unwrap_or_clone(media.first)).into_rgb8();
        if shot != rgb || r.scale_filters != filters {
            return Err("replacement image or filter mismatch".into());
        }
        println!("open {path} {w}x{h} mismatches=0 filters={:?}", r.scale_filters);
    }
    let too_wide = image::RgbaImage::new(gpu.device.limits().max_texture_dimension_2d + 1, 1);
    if r.replace_image(gpu, &too_wide, FORMAT, false, None).is_ok() || r.dimensions != (512, 512) {
        return Err("failed replacement changed the renderer".into());
    }
    Ok(())
}

fn verify_orientation(gpu: &Gpu) -> Result<()> {
    use std::sync::Arc;

    use r9view::render::Transform::*;
    let src = Arc::new(image::RgbaImage::from_fn(23, 13, |x, y| {
        image::Rgba([(x * 11) as u8, (y * 19) as u8, (x * y) as u8, (x * 7 + y * 5) as u8])
    }));
    let mut renderer = Renderer::new_image(gpu, &src, FORMAT, true)?;
    for op in [RotateRight, FlipHorizontal, FlipVertical, RotateLeft] {
        renderer.transform(op);
        renderer.update_frame(gpu, &src)?;
        let pixels = renderer.orientation().pixels(src.clone());
        assert_eq!(renderer.dimensions, pixels.dimensions());
        let mut reference = Renderer::new(gpu, &pixels, FORMAT)?;
        for filter in Filter::ALL {
            renderer.scale_filters = ScaleFilters::both(filter);
            reference.scale_filters = renderer.scale_filters;
            for (mode, w, h) in [
                (ViewMode::Fit, 9, 8),
                (ViewMode::Actual, 28, 28),
                (ViewMode::Zoom(2.), 34, 40),
            ] {
                let actual = capture(gpu, &mut renderer, mode, w, h)?;
                let expected = capture(gpu, &mut reference, mode, w, h)?;
                assert!(actual == expected, "{op:?} {mode:?} {filter:?}");
            }
        }
    }
    renderer.transform(RotateRight);
    renderer.transform(FlipVertical);
    renderer.set_orientation(Default::default());
    assert_eq!(renderer.dimensions, src.dimensions());
    assert!(Arc::ptr_eq(&renderer.orientation().pixels(src.clone()), &src));
    let mut original = Renderer::new(gpu, &src, FORMAT)?;
    assert_eq!(
        capture(gpu, &mut renderer, ViewMode::Actual, 23, 13)?,
        capture(gpu, &mut original, ViewMode::Actual, 23, 13)?
    );
    renderer.transform(RotateLeft);
    let opaque = image::RgbaImage::from_fn(23, 13, |x, y| {
        let mut pixel = *src.get_pixel(x, y);
        pixel[3] = 255;
        pixel
    });
    renderer.replace_image(gpu, &opaque, FORMAT, false, None)?;
    assert_eq!(renderer.orientation(), Default::default());
    assert_eq!(renderer.dimensions, opaque.dimensions());
    renderer.transform(RotateLeft);
    let mut reference = Renderer::new(gpu, &image::imageops::rotate270(&opaque), FORMAT)?;
    renderer.scale_filters = ScaleFilters::both(Filter::Bilinear);
    reference.scale_filters = renderer.scale_filters;
    let actual = capture(gpu, &mut renderer, ViewMode::Zoom(2.), 26, 46)?;
    let expected = capture(gpu, &mut reference, ViewMode::Zoom(2.), 26, 46)?;
    assert_eq!(r9view::compare(&actual, &expected, 0, 0)?.mismatches, 0);
    println!("orientation: all GPU filters match transformed RGBA");
    Ok(())
}

fn verify_edit_motion(gpu: &Gpu) -> Result<()> {
    use std::time::Duration;
    use std::time::Instant;

    use r9view::render::Transform::*;
    let src = load("tests/fixtures/oriented.jpg")?;
    let mut renderer = Renderer::new(gpu, &src, FORMAT)?;
    let mut reference = Renderer::new(gpu, &src, FORMAT)?;
    let mode = ViewMode::Actual;
    let size = (512, 512);
    let start = Instant::now();
    for op in [RotateRight, RotateLeft, FlipHorizontal, FlipVertical] {
        let before = capture(gpu, &mut renderer, mode, 512, 512)?;
        renderer.animate_transform(op, size, 1., mode);
        reference.transform(op);
        assert_eq!(renderer.orientation(), reference.orientation());
        assert!(renderer.advance_transform(start));
        assert!(before == capture(gpu, &mut renderer, mode, 512, 512)?, "start {op:?}");
        assert!(renderer.advance_transform(start + Duration::from_millis(75)));
        let moving = capture(gpu, &mut renderer, mode, 512, 512)?;
        assert_ne!(moving, before);
        assert!(!renderer.advance_transform(start + Duration::from_millis(251)));
        let after = capture(gpu, &mut renderer, mode, 512, 512)?;
        assert_ne!(moving, after);
        assert!(after == capture(gpu, &mut reference, mode, 512, 512)?, "end {op:?}");
    }
    renderer.animate_transform(RotateRight, size, 1., mode);
    assert!(renderer.advance_transform(start));
    renderer.animate_transform(FlipVertical, size, 1., mode);
    assert!(renderer.advance_transform(start + Duration::from_millis(125)));
    reference.transform(RotateRight);
    assert!(capture(gpu, &mut renderer, mode, 512, 512)? == capture(gpu, &mut reference, mode, 512, 512)?);
    renderer.set_orientation(Default::default());
    assert!(!renderer.advance_transform(start + Duration::from_millis(150)));
    println!("edit motion: initial, intermediate, final, chained and reset frames verified");
    Ok(())
}
