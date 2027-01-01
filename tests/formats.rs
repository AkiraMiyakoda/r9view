// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::path::Path;
use std::time::Instant;

use r9view::animation::Media;
use r9view::load_media;

fn sample(name: &str) -> Media {
    let path = Path::new("tests/fixtures").join(name);
    let original = std::fs::read(&path).unwrap();
    let media = load_media(&path).unwrap();
    assert_eq!(original, std::fs::read(&path).unwrap());
    media
}

#[test]
fn still_images_and_selection() {
    for (name, size, dominant) in [
        ("formats/no-loop.gif", (32, 16), 0),
        ("decode/chart.bmp", (48, 32), 0),
        ("decode/chart.avif", (48, 32), 0),
        ("formats/yuv420.avif", (32, 16), 0),
        ("decode/chart.jxl", (48, 32), 0),
        ("formats/oriented.png", (16, 32), 0),
        ("formats/oriented.tiff", (16, 32), 0),
        ("formats/oriented.webp", (16, 32), 0),
        ("formats/multipage.tiff", (16, 32), 0),
        ("formats/multi.ico", (32, 32), 2),
        ("formats/primary.heic", (32, 16), 1),
        ("decode/sequence.heif", (48, 32), 0),
    ] {
        let media = sample(name);
        assert!(media.animation.is_none(), "{name}");
        assert_eq!(media.first.dimensions(), size, "{name}");
        assert!(media.first[(0, 0)][dominant] > 100, "{name}");
        println!("{name} {size:?} {:?}", media.first[(0, 0)].0);
    }
}

#[test]
fn animation_frames_and_loops() {
    for (name, size, finite) in [
        ("formats/animated.apng", (16, 32), true),
        ("formats/animated.webp", (16, 32), true),
        ("decode/cycle.avifs", (48, 32), false),
        ("formats/yuv420.avifs", (32, 16), false),
        ("decode/cycle.jxl", (48, 32), false),
    ] {
        let media = sample(name);
        assert_eq!(media.first.dimensions(), size);
        assert!(media.first[(0, 0)][0] > 230);
        let (mut playback, mut src) = media.animation.unwrap();
        let start = Instant::now();
        playback.start(start);
        for (i, channel) in [1, 2, 0, 1, 2].into_iter().enumerate() {
            let t = playback.deadline().unwrap();
            let frame = playback.advance(t).unwrap();
            assert_eq!(frame.dimensions(), size);
            if i == 2 {
                assert!(std::sync::Arc::ptr_eq(&frame, &media.first), "{name} cache miss");
            }
            assert!(frame[(0, 0)][channel] > 100, "{name} frame {i}");
            if let Some(next) = src.read_next().unwrap() {
                playback.supply(next);
            }
        }
        assert_eq!(playback.deadline().is_none(), finite, "{name}");
        println!("{name} {size:?} verified 2 passes");
    }
}

#[test]
fn svg_intrinsic_size_embedded_image_fonts_and_external_reference() {
    let image = sample("formats/embedded.svg").first;
    assert_eq!(image.dimensions(), (120, 32));
    assert_eq!(image[(1, 1)].0, [255, 0, 0, 255]);
    assert_eq!(image[(9, 1)][3], 0);
    assert!(image.enumerate_pixels().any(|(x, _, p)| x > 16 && p[3] != 0));
}

#[test]
#[ignore = "run with LIBHEIF_PLUGIN_PATH pointing to an empty directory and no built-in HEVC decoder"]
fn missing_hevc_plugin() {
    for name in ["chart.heic", "sequence.heif"] {
        let error = load_media(Path::new("tests/fixtures/decode").join(name)).err().unwrap();
        assert!(error.to_string().contains("libde265"), "{error}");
    }

    sample("decode/chart.avif");
}
