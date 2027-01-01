// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::ptr::NonNull;

use image::imageops;
use libavif_sys::*;

use super::*;
use crate::animation::frame_delay;

// The decoder borrows the compressed bytes for its entire lifetime.
struct Decoder(NonNull<avifDecoder>, Bytes);

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: created by avifDecoderCreate and owned only by this wrapper.
        unsafe { avifDecoderDestroy(self.0.as_ptr()) }
    }
}

fn check(status: avifResult) -> Result<()> {
    if status != AVIF_RESULT_OK {
        // SAFETY: libavif returns a static NUL-terminated diagnostic.
        let msg = unsafe { std::ffi::CStr::from_ptr(avifResultToString(status)) };
        return Err(format!("AVIF: {}", msg.to_string_lossy()).into());
    }
    Ok(())
}

pub(super) fn decode(bytes: Bytes) -> Result<Media> {
    let (plays, frames) = open(bytes.clone())?;
    Media::stream(bytes, plays, frames, |data| Ok(open(data)?.1))
}

fn open(bytes: Bytes) -> Result<(u32, Stream)> {
    // SAFETY: libavif owns its decoder and image. Decoder keeps the input
    // allocation alive and all calls are serialized on the worker.
    unsafe {
        let d = NonNull::new(avifDecoderCreate()).ok_or("AVIF decoder allocation")?;
        let mut owner = Decoder(d, bytes);
        let ptr = d.as_ptr();
        (*ptr).codecChoice = AVIF_CODEC_CHOICE_DAV1D;
        check(avifDecoderSetIOMemory(ptr, owner.1.as_ptr(), owner.1.len()))?;
        check(avifDecoderParse(ptr))?;
        if (*ptr).imageSequenceTrackPresent != 0 && (*ptr).imageCount == 1 {
            check(avifDecoderSetSource(ptr, AVIF_DECODER_SOURCE_TRACKS))?;
        }
        let count = u32::try_from((*ptr).imageCount)?;
        let image = (*ptr).image.as_ref().ok_or("AVIF missing image")?;
        check_frame_size(image.width, image.height)?;
        let plays = match (*ptr).repetitionCount {
            AVIF_REPETITION_COUNT_INFINITE | AVIF_REPETITION_COUNT_UNKNOWN => 0,
            n => u32::try_from(n)? + 1,
        };
        Ok((plays, Box::new((0..count).map(move |_| owner.next_frame()))))
    }
}

// libavif leaves the pixels untransformed. Crop after RGB conversion so
// odd offsets also work with subsampled chroma.
fn transform(mut pixels: RgbaImage, image: &avifImage) -> Result<RgbaImage> {
    if image.transformFlags & AVIF_TRANSFORM_CLAP != 0 {
        let mut rect = avifCropRect::default();
        let mut diag = avifDiagnostics::default();
        // SAFETY: the aperture and both output buffers live through the call.
        let valid =
            unsafe { avifCropRectFromCleanApertureBox(&mut rect, &image.clap, image.width, image.height, &mut diag) };
        if valid == 0 {
            return Err("AVIF: invalid clean aperture".into());
        }

        if (rect.width, rect.height) != pixels.dimensions() {
            pixels = imageops::crop_imm(&pixels, rect.x, rect.y, rect.width, rect.height).to_image();
        }
    }

    // AVIF specifies counterclockwise quarter turns before mirroring,
    // while image's rotations are clockwise.
    if image.transformFlags & AVIF_TRANSFORM_IROT != 0 {
        match image.irot.angle {
            1 => pixels = imageops::rotate270(&pixels),
            2 => imageops::rotate180_in_place(&mut pixels),
            3 => pixels = imageops::rotate90(&pixels),
            _ => {}
        }
    }

    if image.transformFlags & AVIF_TRANSFORM_IMIR != 0 {
        match image.imir.axis {
            0 => imageops::flip_vertical_in_place(&mut pixels),
            1 => imageops::flip_horizontal_in_place(&mut pixels),
            _ => {}
        }
    }
    Ok(pixels)
}

impl Decoder {
    fn next_frame(&mut self) -> Result<Frame> {
        // SAFETY: successful NextImage supplies the current image. RGBA8 uses
        // exactly four bytes per pixel; Rust owns the output and checks size.
        unsafe {
            let ptr = self.0.as_ptr();
            check(avifDecoderNextImage(ptr))?;
            let image = (*ptr).image.as_ref().ok_or("missing AVIF frame")?;
            check_frame_size(image.width, image.height)?;
            let mut pixels = RgbaImage::new(image.width, image.height);
            let mut rgb = avifRGBImage::default();
            avifRGBImageSetDefaults(&mut rgb, image);
            rgb.format = AVIF_RGB_FORMAT_RGBA;
            rgb.depth = 8;
            rgb.rowBytes = image.width.checked_mul(4).ok_or("AVIF stride overflow")?;
            rgb.pixels = pixels.as_mut_ptr();
            check(avifImageYUVToRGB(image, &mut rgb))?;
            let timing = &(*ptr).imageTiming;
            let delay = frame_delay(timing.durationInTimescales, timing.timescale)?;
            Ok(Frame::from_parts(transform(pixels, image)?, 0, 0, delay))
        }
    }
}
