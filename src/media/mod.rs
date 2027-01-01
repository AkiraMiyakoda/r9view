// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Image loading, decoder workers and animation playback.
pub mod animation;
pub mod decoder;
pub(crate) mod input;
pub mod save;

use std::path::Path;

use image::RgbaImage;

use self::animation::Media;
use crate::Result;
use crate::formats;
use crate::status;

pub fn load(path: impl AsRef<Path>) -> Result<RgbaImage> {
    let Media { first, .. } = load_media(path)?;
    Ok(std::sync::Arc::unwrap_or_clone(first))
}

pub fn load_media(path: impl AsRef<Path>) -> Result<Media> {
    Ok(load_with_info(path)?.0)
}

pub fn load_with_info(path: impl AsRef<Path>) -> Result<(Media, status::Info)> {
    let path = path.as_ref();
    let input = formats::read_image(path, &Default::default()).map_err(|e| format!("{}: {e}", path.display()))?;
    let (format, len) = input.info()?;
    let media =
        formats::decode_input(input, formats::Svg::intrinsic).map_err(|e| format!("{}: {e}", path.display()))?;
    let info = status::Info::new(format, path, media.animation.is_some(), len);
    Ok((media, info))
}

/// Decode a file snapshot, using its path only for diagnostics and extension checks.
pub fn decode_with_info(path: &Path, bytes: Vec<u8>) -> Result<(Media, status::Info)> {
    let len = bytes.len();
    let (media, format) =
        formats::decode(bytes, formats::Svg::intrinsic).map_err(|e| format!("{}: {e}", path.display()))?;
    let info = status::Info::new(format, path, media.animation.is_some(), len);
    Ok((media, info))
}
