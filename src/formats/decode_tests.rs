// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::time::Duration;
use std::time::Instant;

use super::*;

// A 3×2 grid of 16px squares, shifted one color per animation frame.
// Compute expectations independently of the fixture encoders.
const COLORS: [[u8; 3]; 6] = [
    [255, 0, 0],
    [0, 255, 0],
    [0, 0, 255],
    [255, 255, 0],
    [255, 255, 255],
    [0, 0, 0],
];

fn check_chart(image: &RgbaImage, frame: usize, alpha: bool, tolerance: u8) {
    assert_eq!(image.dimensions(), (48, 32));
    for (x, y, pixel) in image.enumerate_pixels() {
        let tile = (x / 16 + 3 * (y / 16)) as usize;
        let rgb = COLORS[(tile + frame) % COLORS.len()];
        let opacity = if alpha { [255, 255, 255, 255, 128, 0][tile] } else { 255 };
        assert_eq!(pixel[3], opacity, "frame {frame}, alpha at ({x},{y})");
        for c in 0..3 {
            assert!(
                pixel[c].abs_diff(rgb[c]) <= tolerance,
                "frame {frame}, ({x},{y}): expected {rgb:?} ±{tolerance}, got {:?}",
                pixel.0
            );
        }
    }
}

fn fixture(bytes: &[u8], expected: &str) -> Media {
    assert_eq!(detect(bytes).unwrap().name(), expected);
    // Keep the signature, but truncate the header before any complete image.
    assert!(
        decode(bytes[..16].into(), Svg::intrinsic).is_err(),
        "accepted truncated {expected}"
    );
    let (media, format) = decode(bytes.into(), Svg::intrinsic).unwrap();
    assert_eq!(format.name(), expected);
    media
}

macro_rules! still {
    ($test:ident, $file:literal, $format:literal, $alpha:literal, $tolerance:literal) => {
        #[test]
        fn $test() {
            let bytes = include_bytes!(concat!("../../tests/fixtures/decode/", $file));
            let media = fixture(bytes, $format);
            assert!(media.animation.is_none());
            check_chart(&media.first, 0, $alpha, $tolerance);
        }
    };
}

still!(jpeg, "chart.jpg", "JPEG", false, 3);
still!(cmyk_jpeg, "cmyk.jpg", "JPEG", false, 3);
still!(progressive_jpeg, "progressive.jpg", "JPEG", false, 3);
still!(png, "chart.png", "PNG", true, 0);
still!(gif, "chart.gif", "GIF", false, 0);
still!(webp, "chart.webp", "WebP", true, 0);
still!(avif, "chart.avif", "AVIF", false, 0);
still!(jpeg_xl, "chart.jxl", "JPEG XL", false, 0);
still!(heic, "chart.heic", "HEIC", false, 3);
still!(heif_first_sample, "sequence.heif", "HEIF", false, 3);
still!(tiff, "chart.tiff", "TIFF", true, 0);
still!(bmp, "chart.bmp", "BMP", false, 0);
still!(ico, "chart.ico", "ICO", true, 0);
still!(svg, "chart.svg", "SVG", true, 0);

#[test]
fn hevc_brand_uses_first_sample() {
    let mut bytes = include_bytes!("../../tests/fixtures/decode/sequence.heif").to_vec();
    // Change the major and compatible brands in the ftyp box, keeping the HEVC track.
    for offset in [8, 16] {
        assert_eq!(&bytes[offset..offset + 4], b"msf1");
        bytes[offset..offset + 4].copy_from_slice(b"hevc");
    }

    let media = fixture(&bytes, "HEIC");
    assert!(media.animation.is_none());
    check_chart(&media.first, 0, false, 3);
}

fn check_cycle(bytes: &[u8], format: &str, delays: [u64; 3], finite: bool) {
    let media = fixture(bytes, format);
    let (mut playback, mut source) = media.animation.expect("expected an animation");
    let mut now = Instant::now();
    playback.start(now);
    check_chart(&media.first, 0, false, 0);
    for step in 1..=6 {
        now += Duration::from_millis(delays[(step - 1) % 3]);
        assert_eq!(playback.deadline(), Some(now), "deadline for frame {step}");
        let pixels = playback.advance(now).unwrap();
        check_chart(&pixels, step % 3, false, 0);
        let next = source.read_next().unwrap();
        if finite && step == 5 {
            assert!(next.is_none(), "expected playback to end after two passes");
            return;
        }
        playback.supply(next.expect("unexpected end of animation"));
    }
}

#[test]
fn animated_gif() {
    check_cycle(
        include_bytes!("../../tests/fixtures/decode/cycle.gif"),
        "GIF",
        [40, 80, 120],
        true,
    );
}

#[test]
fn apng() {
    check_cycle(
        include_bytes!("../../tests/fixtures/decode/cycle.apng"),
        "PNG",
        [40, 80, 120],
        true,
    );
}

#[test]
fn animated_webp() {
    check_cycle(
        include_bytes!("../../tests/fixtures/decode/cycle.webp"),
        "WebP",
        [40, 80, 120],
        true,
    );
}

#[test]
fn animated_avif() {
    check_cycle(
        include_bytes!("../../tests/fixtures/decode/cycle.avifs"),
        "AVIF",
        [40; 3],
        false,
    );
}

#[test]
fn avif_orientation() {
    let mut bytes = include_bytes!("../../tests/fixtures/formats/oriented.avif").to_vec();
    // Both properties have a one-byte payload. Undo the expected transform
    // to compare every pixel against the original chart.
    let pos = bytes.windows(4).position(|tag| tag == b"irot").unwrap();
    for (tag, value, inverse) in [
        (b"irot", 0, Orientation::NoTransforms),
        (b"irot", 1, Orientation::Rotate90),
        (b"irot", 2, Orientation::Rotate180),
        (b"irot", 3, Orientation::Rotate270),
        (b"imir", 0, Orientation::FlipVertical),
        (b"imir", 1, Orientation::FlipHorizontal),
    ] {
        bytes[pos..pos + 4].copy_from_slice(tag);
        bytes[pos + 4] = value;
        let media = fixture(&bytes, "AVIF");
        check_chart(&oriented((*media.first).clone(), inverse), 0, false, 0);
    }
}

#[test]
fn animated_avif_orientation() {
    let bytes = include_bytes!("../../tests/fixtures/formats/oriented.avifs");
    let media = fixture(bytes, "AVIF");
    let (mut playback, mut source) = media.animation.unwrap();
    playback.start(Instant::now());
    let mut pixels = media.first;
    // irot=3 followed by imir=0 reflects the chart across its anti-diagonal.
    for i in 0..6 {
        assert_eq!(pixels.dimensions(), (32, 48));
        let chart = RgbaImage::from_fn(48, 32, |x, y| pixels[(31 - y, 47 - x)]);
        check_chart(&chart, i % 3, false, 0);
        pixels = playback.advance(playback.deadline().unwrap()).unwrap();
        playback.supply(source.read_next().unwrap().unwrap());
    }
}

#[test]
fn avif_clean_aperture() {
    let bytes = include_bytes!("../../tests/fixtures/formats/cropped.avif");
    let cropped = fixture(bytes, "AVIF").first;
    let full = fixture(include_bytes!("../../tests/fixtures/decode/chart.avif"), "AVIF").first;
    assert_eq!(cropped.dimensions(), (32, 16));
    for (x, y, pixel) in cropped.enumerate_pixels() {
        assert_eq!(*pixel, full[(x + 8, y + 8)]);
    }

    // A crop wider than the encoded image must not be silently clamped.
    let mut invalid = bytes.to_vec();
    let width = invalid.windows(4).position(|tag| tag == b"clap").unwrap() + 4;
    invalid[width..width + 4].copy_from_slice(&50u32.to_be_bytes());
    assert!(avif::decode(Input::Memory(invalid.into())).is_err());
}

#[test]
fn animated_avif_crops_before_rotation_and_mirroring() {
    let media = fixture(include_bytes!("../../tests/fixtures/formats/cropped.avifs"), "AVIF");
    let (mut playback, mut source) = media.animation.unwrap();
    playback.start(Instant::now());
    let mut pixels = media.first;
    for frame in 0..6 {
        assert_eq!(pixels.dimensions(), (16, 32));
        for (x, y, pixel) in pixels.enumerate_pixels() {
            // Undo irot=3 and imir=0, then offset into the 48x32 chart.
            let (sx, sy) = (5 + (31 - y), 9 + (15 - x));
            let tile = (sx / 16 + 3 * (sy / 16)) as usize;
            assert_eq!(pixel.0[..3], COLORS[(tile + frame % 3) % COLORS.len()]);
            assert_eq!(pixel[3], 255);
        }
        pixels = playback.advance(playback.deadline().unwrap()).unwrap();
        playback.supply(source.read_next().unwrap().unwrap());
    }
}

#[test]
fn animated_jpeg_xl() {
    check_cycle(
        include_bytes!("../../tests/fixtures/decode/cycle.jxl"),
        "JPEG XL",
        [40; 3],
        false,
    );
}

#[test]
fn jpeg_xl_waits_for_late_keyframes() -> Result<()> {
    let raw = include_bytes!("../../tests/fixtures/decode/cycle.jxl");
    let mut bytes = b"\0\0\0\x0cJXL \r\n\x87\n\0\0\0\x14ftypjxl \0\0\0\0jxl ".to_vec();
    let (start, end) = raw.split_at(145);
    bytes.extend_from_slice(&((start.len() + 12) as u32).to_be_bytes());
    bytes.extend_from_slice(b"jxlp\0\0\0\0");
    bytes.extend_from_slice(start);
    // Put the last keyframe beyond the first read and split its box header.
    let boundary = 16384 - 3;
    bytes.extend_from_slice(&((boundary - bytes.len()) as u32).to_be_bytes());
    bytes.extend_from_slice(b"free");
    bytes.resize(boundary, 0);
    let media = jxl::decode(Input::Memory(bytes.clone().into()))?;
    let (_, mut truncated) = media.animation.unwrap();
    assert!(truncated.read_next().is_err());

    bytes.extend_from_slice(&((end.len() + 12) as u32).to_be_bytes());
    bytes.extend_from_slice(b"jxlp\x80\0\0\x01");
    bytes.extend_from_slice(end);
    check_cycle(&bytes, "JPEG XL", [40; 3], false);
    Ok(())
}

#[test]
fn jpeg_orientation() {
    let bytes = include_bytes!("../../tests/fixtures/oriented.jpg");
    let raw = image::load_from_memory(bytes).unwrap().into_rgba8();
    let displayed = decode(bytes.as_slice().into(), Svg::intrinsic).unwrap().0.first;
    assert_eq!(displayed.dimensions(), (320, 480));
    assert_eq!(*displayed, image::imageops::rotate90(&raw));
    assert!(displayed.pixels().all(|p| p[3] == 255));
}

#[test]
fn grayscale_jpeg() {
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut bytes)
        .encode(&[128; 15], 5, 3, image::ExtendedColorType::L8)
        .unwrap();
    let img = decode(bytes.as_slice().into(), Svg::intrinsic).unwrap().0.first;
    assert_eq!(img.dimensions(), (5, 3));
    assert_eq!(img.get_pixel(0, 0).0, [128, 128, 128, 255]);
}

#[test]
fn corrupt_jpeg() {
    assert!(decode([255, 216, 255, 224, 0].into(), Svg::intrinsic).is_err());
}

#[test]
fn cancellation_follows_open_cursors_but_not_a_new_load() -> Result<()> {
    use std::io::Read;

    use crate::media::input::Cancel;

    let path = std::path::Path::new("tests/fixtures/checker.png");
    let stop = Cancel::default();
    let Encoded::Raster(input, _) = read_image(path, &stop)? else {
        panic!("expected raster");
    };
    let mut cursor = input.cursor();
    let mut bytes = [0; 16];
    cursor.read_exact(&mut bytes)?;
    stop.stop();
    let error = cursor.read_exact(&mut bytes).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::Other);
    assert!(input.cursor().read(&mut bytes).is_err());
    assert!(read_image(path, &stop).is_err());
    assert!(crate::load(path).is_ok());
    Ok(())
}

#[test]
fn still_files_use_the_open_handle_and_match_byte_snapshots() -> Result<()> {
    for fixture in [
        "decode/chart.bmp",
        "oriented.jpg",
        "decode/progressive.jpg",
        "formats/primary.heic",
        "decode/sequence.heif",
        "formats/multipage.tiff",
        "formats/multi.ico",
        "formats/oriented.png",
        "formats/oriented.webp",
    ] {
        let path = std::path::Path::new("tests/fixtures").join(fixture);
        let data = std::fs::read(&path)?;
        let expected = crate::decode_with_info(&path, data.clone())?.0;
        let dir = tempfile::tempdir()?;
        let copy = dir.path().join("unknown.bin");
        std::fs::write(&copy, data)?;
        let input = read_image(&copy, &Default::default())?;
        assert!(matches!(input, Encoded::Raster(Input::File { .. }, _)), "{fixture}");
        std::fs::remove_file(&copy)?;
        let media = decode_input(input, Svg::intrinsic)?;
        assert!(media.animation.is_none());
        assert_eq!(media.first, expected.first, "{fixture}");
    }

    Ok(())
}
