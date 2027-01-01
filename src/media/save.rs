// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Export a snapshot, independent of the viewport and playback clock.
use std::fs;
use std::io::BufWriter;
use std::io::Write;
use std::io::{self};
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use i18n_embed_fl::fl;
use image::ExtendedColorType;
use image::ImageEncoder;
use image::RgbaImage;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::codecs::webp::WebPEncoder;

use crate::Result;
use crate::formats::Format;
use crate::formats::Svg;
use crate::i18n::LOADER;
use crate::render::Orientation;
use crate::render::linear;
use crate::system::Stamp;
use crate::system::stamp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Png,
    Jpeg,
    WebP,
}

impl Output {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::WebP => "webp",
        }
    }

    pub fn parse(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "webp" => Some(Self::WebP),
            _ => None,
        }
    }
}

pub struct Image {
    pixels: Arc<RgbaImage>,
    svg: Option<Svg>,
    orientation: Orientation,
    pub background: [u8; 3],
    pub default_format: Output,
}

impl Image {
    pub(crate) fn new(pixels: Arc<RgbaImage>, svg: Option<Svg>, orientation: Orientation, format: Format) -> Self {
        let default_format = match format {
            Format::Jpeg => Output::Jpeg,
            Format::WebP => Output::WebP,
            _ => Output::Png,
        };
        Self {
            pixels,
            svg,
            orientation,
            background: crate::config::get().view.background_color,
            default_format,
        }
    }

    fn encode(self, writer: impl Write, format: Output) -> Result<()> {
        let source = match self.svg {
            Some(svg) => Arc::new(svg.render(svg.dimensions())?),
            None => self.pixels,
        };
        let pixels = self.orientation.pixels(source);
        let (w, h) = pixels.dimensions();
        match format {
            Output::Png => PngEncoder::new(writer).write_image(&pixels, w, h, ExtendedColorType::Rgba8)?,
            Output::WebP => WebPEncoder::new_lossless(writer).write_image(&pixels, w, h, ExtendedColorType::Rgba8)?,
            Output::Jpeg => {
                let rgb = flatten(&pixels, self.background);
                JpegEncoder::new_with_quality(writer, 95).encode(&rgb, w, h, ExtendedColorType::Rgb8)?;
            }
        }
        Ok(())
    }
}

fn srgb_channel(linear: f64) -> u8 {
    let value = if linear <= 0.0031308 {
        12.92 * linear
    } else {
        1.055 * linear.powf(1. / 2.4) - 0.055
    };
    (value * 255.).round() as u8
}

fn flatten(pixels: &RgbaImage, background: [u8; 3]) -> image::RgbImage {
    let bg = linear(background);
    image::RgbImage::from_fn(pixels.width(), pixels.height(), |x, y| {
        let [r, g, b, a] = pixels[(x, y)].0;
        match a {
            0 => image::Rgb(background),
            255 => image::Rgb([r, g, b]),
            _ => {
                let fg = linear([r, g, b]);
                let alpha = f64::from(a) / 255.;
                image::Rgb(std::array::from_fn(|i| {
                    srgb_channel(fg[i] * alpha + bg[i] * (1. - alpha))
                }))
            }
        }
    })
}

// Inspect the directory entry itself so dangling symlinks also count as taken.
fn existing(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn suggest(source: &Path, directory: &Path, format: Output) -> io::Result<PathBuf> {
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let numbered = stem
        .strip_suffix(')')
        .and_then(|s| s.rsplit_once("-edited ("))
        .filter(|(_, n)| n.bytes().all(|b| b.is_ascii_digit()));
    let (base, mut number) = if let Some((base, n)) = numbered.filter(|(_, n)| !n.is_empty()) {
        (base, n.parse::<u64>().ok().and_then(|n| n.checked_add(1)).unwrap_or(1))
    } else if let Some(base) = stem.strip_suffix("-edited") {
        (base, 1)
    } else {
        (stem.as_ref(), 0)
    };
    let base = base.trim_end_matches("-edited");
    loop {
        let suffix = if number == 0 {
            String::new()
        } else {
            format!(" ({number})")
        };
        let path = directory.join(format!("{base}-edited{suffix}.{}", format.extension()));
        if existing(&path)?.is_none() {
            return Ok(path);
        }

        number = number.checked_add(1).unwrap_or(1);
    }
}

pub struct Target {
    path: PathBuf,
    format: Output,
    previous: Option<Stamp>,
}

impl Target {
    pub fn inspect(path: PathBuf, format: Output) -> Result<Self> {
        let previous = match existing(&path)? {
            None => None,
            Some(meta) if meta.is_file() => Some(stamp(&path).ok_or_else(|| fl!(LOADER, "save-changed"))?),
            Some(_) => return Err(fl!(LOADER, "save-not-file").into()),
        };
        Ok(Self { path, format, previous })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn exists(&self) -> bool {
        self.previous.is_some()
    }

    pub fn write(self, image: Image, overwrite: bool) -> Result<()> {
        if self.exists() && !overwrite {
            return Err(fl!(LOADER, "save-changed").into());
        }

        let mut tmp = tempfile::NamedTempFile::new_in(self.path.parent().ok_or("missing directory")?)?;
        {
            let mut writer = BufWriter::new(tmp.as_file_mut());
            image.encode(&mut writer, self.format)?;
            writer.flush()?;
        }
        tmp.as_file().sync_all()?;

        if let Some(previous) = self.previous {
            let meta = fs::symlink_metadata(&self.path)?;
            if !meta.is_file() || stamp(&self.path) != Some(previous) {
                return Err(fl!(LOADER, "save-changed").into());
            }

            tmp.as_file().set_permissions(meta.permissions())?;
            tmp.persist(self.path)?;
        } else {
            tmp.persist_noclobber(self.path)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Transform;

    fn sample() -> Image {
        let mut orientation = Orientation::default();
        orientation.apply(Transform::RotateRight);
        orientation.apply(Transform::FlipHorizontal);
        let pixels = RgbaImage::from_fn(3, 2, |x, y| image::Rgba([x as u8, y as u8, 90, 128]));
        Image::new(Arc::new(pixels), None, orientation, Format::Png)
    }

    #[test]
    fn edited_names_advance_and_skip_collisions() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let next = |name: &str| suggest(Path::new(name), dir.path(), Output::Png);
        for (input, expected) in [
            ("画像.v2.jpg", "画像.v2-edited.png"),
            ("image-edited.png", "image-edited (1).png"),
            ("image-edited (1).jpg", "image-edited (2).png"),
            ("image-edited (9).png", "image-edited (10).png"),
            ("image-edited-edited.png", "image-edited (1).png"),
            ("image-edited (test).png", "image-edited (test)-edited.png"),
        ] {
            assert_eq!(next(input)?, dir.path().join(expected));
        }

        for suffix in ["", " (1)", " (3)"] {
            fs::write(dir.path().join(format!("image-edited{suffix}.png")), b"existing")?;
        }

        assert_eq!(next("image.png")?, dir.path().join("image-edited (2).png"));
        assert_eq!(next("image-edited (2).png")?, dir.path().join("image-edited (4).png"));
        Ok(())
    }

    #[test]
    fn lossless_export_preserves_transformed_pixels() -> Result<()> {
        for format in [Output::Png, Output::WebP] {
            let mut bytes = Vec::new();
            sample().encode(&mut bytes, format)?;
            let decoded = image::load_from_memory(&bytes)?.to_rgba8();
            assert_eq!(decoded.dimensions(), (2, 3));
            assert_eq!(decoded[(1, 2)].0, [2, 1, 90, 128]);
        }
        Ok(())
    }

    #[test]
    fn jpeg_flattens_transparency() -> Result<()> {
        let mut image = sample();
        image.pixels = Arc::new(RgbaImage::new(16, 16));
        image.background = [255; 3];
        let mut bytes = Vec::new();
        image.encode(&mut bytes, Output::Jpeg)?;
        let rgb = image::load_from_memory(&bytes)?.to_rgb8();
        assert_eq!(rgb[(0, 0)].0, [255; 3]);
        Ok(())
    }

    #[test]
    fn flatten_uses_the_configured_background_in_linear_light() {
        let pixels = RgbaImage::from_fn(3, 1, |x, _| image::Rgba([128, 0, 8, [0, 128, 255][x as usize]]));
        let rgb = flatten(&pixels, [64, 255, 2]);
        assert_eq!(rgb[(0, 0)].0, [64, 255, 2]);
        assert_eq!(rgb[(1, 0)].0, [102, 187, 5]);
        assert_eq!(rgb[(2, 0)].0, [128, 0, 8]);
    }

    #[test]
    fn jpeg_blends_half_transparent_white_in_linear_light() -> Result<()> {
        let mut image = sample();
        image.pixels = Arc::new(RgbaImage::from_pixel(16, 16, image::Rgba([255, 255, 255, 128])));
        let mut bytes = Vec::new();
        image.encode(&mut bytes, Output::Jpeg)?;
        let rgb = image::load_from_memory(&bytes)?.to_rgb8();
        // 128/255 linear over the default black background encodes to sRGB 188.
        for pixel in rgb.pixels() {
            assert!(pixel.0.iter().all(|c| c.abs_diff(188) <= 1), "{pixel:?}");
        }
        Ok(())
    }

    #[test]
    fn svg_export_uses_intrinsic_size() -> Result<()> {
        let mut image = sample();
        image.svg = Some(Svg::parse(
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="5"/>"#,
        )?);
        let mut bytes = Vec::new();
        image.encode(&mut bytes, Output::Png)?;
        assert_eq!(image::load_from_memory(&bytes)?.to_rgba8().dimensions(), (5, 12));
        Ok(())
    }

    #[test]
    fn only_confirmed_unchanged_destination_is_replaced() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("copy.png");
        let inspect = || Target::inspect(path.clone(), Output::Png);
        inspect()?.write(sample(), false)?;
        assert_eq!(image::open(&path)?.to_rgba8().dimensions(), (2, 3));
        fs::remove_file(&path)?;
        let new = inspect()?;
        fs::write(&path, b"original")?;
        assert!(new.write(sample(), false).is_err());
        assert!(inspect()?.write(sample(), false).is_err());
        assert_eq!(fs::read(&path)?, b"original");
        let old = inspect()?;
        fs::write(&path, b"changed")?;
        assert!(old.write(sample(), true).is_err());
        let mut invalid = sample();
        invalid.svg = Some(Svg::parse(
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="20000" height="20000"/>"#,
        )?);
        assert!(inspect()?.write(invalid, true).is_err());
        assert_eq!(fs::read(&path)?, b"changed");
        inspect()?.write(sample(), true)?;
        assert_eq!(image::open(&path)?.to_rgba8().dimensions(), (2, 3));
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }
}
