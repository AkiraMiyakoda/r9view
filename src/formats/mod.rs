// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Choose a decoder from the file contents. Extensions guide navigation and status warnings.
mod apng;
mod avif;
#[cfg(test)]
mod decode_tests;
mod detect;
mod heif;
mod ico;
mod jpeg;
mod jxl;
mod svg;

use detect::detect;
pub(crate) use detect::read_image;
use i18n_embed_fl::fl;
use image::DynamicImage;
use image::Frame;
use image::ImageDecoder;
use image::ImageFormat;
use image::ImageReader;
use image::RgbaImage;
use image::metadata::Orientation;
pub(crate) use svg::Svg;

use crate::Result;
use crate::animation::Media;
use crate::animation::Stream;
use crate::animation::check_frame_size;
use crate::i18n::LOADER;
use crate::media::input::Input;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Jpeg,
    Png,
    Gif,
    WebP,
    Avif,
    Jxl,
    Heic,
    Heif,
    Tiff,
    Bmp,
    Ico,
    Svg,
}

impl Format {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG",
            Self::Png => "PNG",
            Self::Gif => "GIF",
            Self::WebP => "WebP",
            Self::Avif => "AVIF",
            Self::Jxl => "JPEG XL",
            Self::Heic => "HEIC",
            Self::Heif => "HEIF",
            Self::Tiff => "TIFF",
            Self::Bmp => "BMP",
            Self::Ico => "ICO",
            Self::Svg => "SVG",
        }
    }

    pub(crate) fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Jpeg => &["jpg", "jpeg", "jfif", "pjpeg", "pjp"],
            Self::Png => &["png", "apng"],
            Self::Gif => &["gif"],
            Self::WebP => &["webp"],
            Self::Avif => &["avif", "avifs"],
            Self::Jxl => &["jxl"],
            Self::Heic | Self::Heif => &["heic", "heif"],
            Self::Tiff => &["tif", "tiff"],
            Self::Bmp => &["bmp"],
            Self::Ico => &["ico"],
            Self::Svg => &["svg"],
        }
    }
}

pub fn extensions() -> impl Iterator<Item = &'static str> {
    use Format::*;
    [Jpeg, Png, Gif, WebP, Avif, Jxl, Heif, Tiff, Bmp, Ico, Svg]
        .into_iter()
        .flat_map(|f| f.extensions().iter().copied())
}

// SVG needs one contiguous document only until parsing completes.
// Raster decoders can share an open file or an immutable snapshot.
pub(crate) enum Encoded {
    Svg(Vec<u8>),
    Raster(Input, Format),
}

impl Encoded {
    fn snapshot(bytes: Vec<u8>, format: Format) -> Self {
        match format {
            Format::Svg => Self::Svg(bytes),
            _ => Self::Raster(Input::Memory(bytes.into()), format),
        }
    }

    pub(crate) fn info(&self) -> Result<(Format, usize)> {
        Ok(match self {
            Self::Svg(bytes) => (Format::Svg, bytes.len()),
            Self::Raster(input, format) => (*format, input.len().try_into()?),
        })
    }
}

pub(crate) fn decode(bytes: Vec<u8>, render_svg: impl FnOnce(Svg) -> Result<Media>) -> Result<(Media, Format)> {
    let format = detect(&bytes).ok_or_else(|| fl!(LOADER, "error-unsupported"))?;
    Ok((decode_input(Encoded::snapshot(bytes, format), render_svg)?, format))
}

pub(crate) fn decode_input(input: Encoded, render_svg: impl FnOnce(Svg) -> Result<Media>) -> Result<Media> {
    Ok(match prepare(input)? {
        Prepared::Raster(media) => media,
        Prepared::Svg(svg) => render_svg(svg)?,
    })
}

// SVG rasterization needs the current viewport, which can change after prefetch.
pub(crate) enum Prepared {
    Raster(Media),
    Svg(Svg),
}

pub(crate) fn prepare(encoded: Encoded) -> Result<Prepared> {
    let (input, format) = match encoded {
        Encoded::Svg(bytes) => return Ok(Prepared::Svg(Svg::parse(&bytes)?)),
        Encoded::Raster(input, format) => (input, format),
    };
    let raster = |kind| still(ImageReader::with_format(input.reader(), kind).into_decoder()?);
    let pixels = match format {
        Format::Jxl => jxl::decode(input.clone()),
        Format::Avif => avif::decode(input.clone()),
        Format::Gif => Media::gif_input(input.clone()),
        Format::Png => apng::decode(input.clone()),
        Format::WebP => webp(input.clone()),
        Format::Heic | Format::Heif => heif::decode(&input),
        Format::Jpeg => jpeg::decode(input.cursor(), || input.cancelled()),
        Format::Tiff => raster(ImageFormat::Tiff),
        Format::Bmp => raster(ImageFormat::Bmp),
        Format::Ico => ico::decode(&input),
        Format::Svg => unreachable!("SVG uses its own document buffer"),
    };
    input.check()?;
    Ok(Prepared::Raster(pixels?))
}

// Use the underlying WebP decoder directly so the cache decision can use
// the container's frame count before decoding the first loop.
fn webp(input: Input) -> Result<Media> {
    let (plays, frames) = webp_frames(input.clone())?;
    Media::stream(input, plays, frames, |data| Ok(webp_frames(data)?.1))
}

fn webp_frames(input: Input) -> Result<(u32, Stream)> {
    let mut decoder = image_webp::WebPDecoder::new(input.reader())?;
    let (w, h) = decoder.dimensions();
    check_frame_size(w, h)?;
    let orientation = decoder
        .exif_metadata()?
        .as_deref()
        .and_then(exif_orientation)
        .unwrap_or(Orientation::NoTransforms);
    let plays = match decoder.loop_count() {
        image_webp::LoopCount::Forever => 0,
        image_webp::LoopCount::Times(n) => u32::from(n.get()),
    };
    let alpha = decoder.has_alpha();
    let count = if decoder.is_animated() { decoder.num_frames() } else { 1 };
    let frames = (0..count).map(move |_| {
        let mut read = |pixels: &mut [u8]| -> Result<u32> {
            if decoder.is_animated() {
                return Ok(decoder.read_frame(pixels)?);
            }

            decoder.read_image(pixels)?;
            Ok(0)
        };
        let (mut img, ms) = if alpha {
            let mut rgba = RgbaImage::new(w, h);
            let ms = read(&mut rgba)?;
            (DynamicImage::ImageRgba8(rgba), ms)
        } else {
            let mut rgb = image::RgbImage::new(w, h);
            let ms = read(&mut rgb)?;
            (DynamicImage::ImageRgb8(rgb), ms)
        };
        img.apply_orientation(orientation);
        Ok(Frame::from_parts(
            img.into_rgba8(),
            0,
            0,
            image::Delay::from_numer_denom_ms(ms, 1),
        ))
    });
    Ok((plays, Box::new(frames)))
}

// Some encoders retain the six-byte JPEG APP1 prefix.
fn exif_orientation(exif: &[u8]) -> Option<Orientation> {
    Orientation::from_exif_chunk(exif).or_else(|| Orientation::from_exif_chunk(exif.strip_prefix(b"Exif\0\0")?))
}

fn orientation(decoder: &mut impl ImageDecoder) -> Result<Orientation> {
    let value = decoder.orientation()?;
    if value == Orientation::NoTransforms
        && let Some(exif) = decoder.exif_metadata()?
        && let Some(value) = exif_orientation(&exif)
    {
        return Ok(value);
    }
    Ok(value)
}

fn still(mut decoder: impl ImageDecoder) -> Result<Media> {
    let (w, h) = decoder.dimensions();
    check_frame_size(w, h)?;
    // The native buffer can be larger than RGBA8 (e.g. 16-bit RGBA).
    image::Limits::default().reserve(decoder.total_bytes())?;
    let orientation = orientation(&mut decoder)?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    Ok(Media::still(img.into_rgba8()))
}

fn oriented(pixels: RgbaImage, orientation: Orientation) -> RgbaImage {
    let mut image = DynamicImage::ImageRgba8(pixels);
    image.apply_orientation(orientation);
    image.into_rgba8()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grayscale_png_checks_rgba_size_before_reading_pixels() -> Result<()> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 16384, 16384);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        // No pixel data: the size error must precede decoding.
        encoder.write_header()?.write_chunk(png::chunk::IDAT, &[])?;
        let err = decode(bytes, Svg::intrinsic).err().expect("oversized PNG");
        assert!(
            err.to_string().contains("RGBA8 frame 16384x16384 exceeds 512 MiB"),
            "{err}"
        );
        Ok(())
    }

    #[test]
    fn heif_checks_primary_image_dimensions() {
        let mut bytes = include_bytes!("../../tests/fixtures/formats/primary.heic").to_vec();
        let width = bytes.windows(4).position(|b| b == b"ispe").unwrap() + 8;
        bytes[width..width + 4].copy_from_slice(&16384u32.to_be_bytes());
        bytes[width + 4..width + 8].copy_from_slice(&8193u32.to_be_bytes());
        let err = decode(bytes, Svg::intrinsic).err().expect("oversized HEIF");
        assert!(
            err.to_string().contains("RGBA8 frame 16384x8193 exceeds 512 MiB"),
            "{err}"
        );
    }

    #[test]
    fn svg_absolute_file_reference_is_ignored() -> Result<()> {
        let png = std::fs::canonicalize("tests/fixtures/position.png")?;
        let doc = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512"><image width="512" height="512" href="{}"/></svg>"#,
            png.display()
        );
        assert!(
            Svg::parse(doc.as_bytes())?
                .intrinsic()?
                .first
                .pixels()
                .all(|p| p[3] == 0)
        );
        Ok(())
    }
}

#[cfg(test)]
mod status_tests {
    use std::path::Path;

    use super::*;
    use crate::status::Info;
    use crate::view::Filter;
    use crate::view::ViewMode::*;

    #[test]
    fn requested_status_lines() {
        let animated = Info::new(Format::Jxl, Path::new("clip.JXL"), true, 153 * 1024);
        assert_eq!(
            animated.text((640, 480), (800, 600), Actual, None),
            "JPEG XL (Animated) | 640 × 480 px | 100.00% | 153.0 KiB"
        );
        let mismatch = Info::new(Format::Png, Path::new("image.jpg"), false, 1229);
        let line = mismatch.text((512, 512), (512, 600), Fit, None);
        assert_eq!(line, "PNG ⚠ Extension .jpg | 512 × 512 px | 100.00% | 1.2 KiB");
    }

    #[test]
    fn selected_filter_follows_zoom_in_all_modes() {
        let info = Info::new(Format::Png, Path::new("sample.png"), false, 256);
        for filter in Filter::ALL {
            for (mode, zoom) in [
                (Fit, "250.00%"),
                (ShrinkOnly, "100.00%"),
                (Actual, "100.00%"),
                (Zoom(2.), "200.00%"),
            ] {
                let scaled = mode.size((800, 600), (320, 240)) != (320, 240);
                let line = info.text((320, 240), (800, 600), mode, scaled.then_some(filter));
                if scaled {
                    assert!(line.ends_with(&format!("{zoom} | {filter} | 256 B")));
                } else {
                    assert!(line.ends_with(&format!("{zoom} | 256 B")));
                }
            }
        }
    }

    #[test]
    fn alias_and_fit_zoom() {
        for (kind, name) in [
            (Format::Jpeg, "x.JfIf"),
            (Format::Png, "x.apng"),
            (Format::Tiff, "x.tif"),
            (Format::Avif, "x.avifs"),
            (Format::Heif, "x.heic"),
        ] {
            let info = Info::new(kind, Path::new(name), false, 1572864);
            assert_eq!(
                info.text((320, 480), (800, 600), Fit, Some(Filter::Nearest)),
                format!("{} | 320 × 480 px | 125.00% | Nearest | 1.5 MiB", kind.name())
            );
        }
        let info = Info::new(Format::Jxl, Path::new("clip.jxl"), true, 193);
        assert!(
            info.text((1920, 1080), (800, 600), Fit, Some(Filter::Nearest))
                .ends_with("41.67% | Nearest | 193 B")
        );
    }
}
