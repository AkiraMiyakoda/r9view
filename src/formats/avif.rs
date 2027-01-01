// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::ptr::NonNull;

use ffi::*;
use image::imageops;

use super::*;
use crate::animation::frame_delay;
use crate::media::input::Reader;

#[allow(non_camel_case_types, non_snake_case, non_upper_case_globals, dead_code, clippy::all)]
mod ffi {
    include!(concat!(env!("OUT_DIR"), "/avif.rs"));
}

// libavif requests ranges at arbitrary offsets. Keep the callback and its
// scratch buffer stable until avifDecoderDestroy, including on parse errors.
#[repr(C)]
struct RangeReader {
    io: avifIO,
    reader: Reader,
    buffer: Vec<u8>,
}

unsafe extern "C" fn read_range(
    io: *mut avifIO, flags: u32, offset: u64, size: usize, out: *mut avifROData,
) -> avifResult {
    // SAFETY: io is the first field of the boxed RangeReader installed below.
    // The decoder serializes callbacks and supplies a writable output record.
    let source = unsafe { &mut *io.cast::<RangeReader>() };
    if flags != 0 || offset > source.io.sizeHint {
        return AVIF_RESULT_IO_ERROR;
    }

    let size = (size as u64).min(source.io.sizeHint - offset) as usize;
    source.buffer.clear();
    if source.buffer.try_reserve(size).is_err() {
        return AVIF_RESULT_OUT_OF_MEMORY;
    }

    source.buffer.resize(size, 0);
    if source.reader.seek(SeekFrom::Start(offset)).is_err() || source.reader.read_exact(&mut source.buffer).is_err() {
        return AVIF_RESULT_IO_ERROR;
    }

    // SAFETY: persistent is false, so libavif only borrows this range until
    // its next read or the destruction of the decoder.
    unsafe {
        out.write(avifROData {
            data: source.buffer.as_ptr(),
            size,
        });
    }

    AVIF_RESULT_OK
}

struct Decoder(NonNull<avifDecoder>, Box<RangeReader>);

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

pub(super) fn decode(input: Input) -> Result<Media> {
    let (plays, frames) = open(input.clone())?;
    Media::stream(input, plays, frames, |data| Ok(open(data)?.1))
}

fn open(input: Input) -> Result<(u32, Stream)> {
    // SAFETY: libavif owns its decoder and image. Decoder keeps the input
    // allocation alive and all calls are serialized on the worker.
    unsafe {
        if avifCodecName(AVIF_CODEC_CHOICE_DAV1D, AVIF_CODEC_FLAG_CAN_DECODE).is_null() {
            return Err("AVIF: libavif was built without dav1d decoding support".into());
        }

        let d = NonNull::new(avifDecoderCreate()).ok_or("AVIF decoder allocation")?;
        let mut owner = Decoder(
            d,
            Box::new(RangeReader {
                io: avifIO {
                    read: Some(read_range),
                    sizeHint: input.len(),
                    ..avifIO::default()
                },
                reader: input.cursor(),
                buffer: Vec::new(),
            }),
        );
        let ptr = d.as_ptr();
        (*ptr).codecChoice = AVIF_CODEC_CHOICE_DAV1D;
        // Without a destroy callback the caller owns the I/O object.
        avifDecoderSetIO(ptr, std::ptr::from_mut(&mut *owner.1).cast());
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
