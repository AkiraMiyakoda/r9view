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

impl RangeReader {
    fn new(input: Input) -> Box<Self> {
        Box::new(Self {
            io: avifIO {
                read: Some(read_range),
                sizeHint: input.len(),
                ..avifIO::default()
            },
            reader: input.cursor(),
            buffer: Vec::new(),
        })
    }
}

unsafe extern "C" fn read_range(
    io: *mut avifIO, flags: u32, offset: u64, size: usize, out: *mut avifROData,
) -> avifResult {
    // SAFETY: SetIO receives the original allocation pointer. The repr(C)
    // RangeReader starts with avifIO at offset zero. Both casts preserve
    // provenance. The caller keeps the allocation alive through destruction.
    let source = io.cast::<RangeReader>();
    let end = unsafe { (*io).sizeHint };
    if flags != 0 || offset > end {
        return AVIF_RESULT_IO_ERROR;
    }

    // SAFETY: reads are serialized and non-reentrant. The previous range
    // expires on entry. Borrow only disjoint fields, leaving the header
    // accessible to libavif. No reference to the enclosing object is needed.
    let (reader, buffer) = unsafe { (&mut (*source).reader, &mut (*source).buffer) };
    let size = (size as u64).min(end - offset) as usize;
    // try_reserve covers resize. The concrete cursor reports seek and read
    // failures as errors. The non-unwinding C ABI aborts on an unexpected panic.
    buffer.clear();
    if buffer.try_reserve(size).is_err() {
        return AVIF_RESULT_OUT_OF_MEMORY;
    }

    buffer.resize(size, 0);
    if reader.seek(SeekFrom::Start(offset)).is_err() || reader.read_exact(buffer).is_err() {
        return AVIF_RESULT_IO_ERROR;
    }

    // SAFETY: the caller supplies a separate writable record. With persistent
    // false the buffer may be reused on the next read. Until then it stays
    // allocated, including during decoder teardown.
    unsafe {
        out.write(avifROData {
            data: buffer.as_ptr(),
            size,
        });
    }

    AVIF_RESULT_OK
}

struct Decoder {
    decoder: NonNull<avifDecoder>,
    io: NonNull<RangeReader>,
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: this is the sole owner of the handle from avifDecoderCreate.
        // Its registered I/O is still live and has no native destroy callback.
        unsafe { avifDecoderDestroy(self.decoder.as_ptr()) }

        // SAFETY: destruction ended all native access. Recover the original
        // Box::into_raw allocation exactly once with the same type and layout.
        unsafe { drop(Box::from_raw(self.io.as_ptr())) }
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
    // SAFETY: the codec query takes two constants and returns a borrowed name.
    if unsafe { avifCodecName(AVIF_CODEC_CHOICE_DAV1D, AVIF_CODEC_FLAG_CAN_DECODE) }.is_null() {
        return Err("AVIF: libavif was built without dav1d decoding support".into());
    }

    let reader = RangeReader::new(input);
    // SAFETY: the constructor takes no arguments. A null return leaves the
    // reader in its original Box for automatic cleanup.
    let decoder = NonNull::new(unsafe { avifDecoderCreate() }).ok_or("AVIF decoder allocation")?;
    // SAFETY: Box::into_raw always returns a non-null allocation pointer.
    // Establish sole ownership before any fallible setup or parsing.
    let io = unsafe { NonNull::new_unchecked(Box::into_raw(reader)) };
    let mut owner = Decoder { decoder, io };
    let ptr = owner.decoder.as_ptr();
    // SAFETY: the decoder is exclusively owned. repr(C) places avifIO at
    // offset zero. Register the allocation pointer directly. No reference
    // into the reader survives a move. Parsing and track reset finish before
    // we inspect the decoder-owned image and copy the scalar metadata.
    let (count, plays) = unsafe {
        (*ptr).codecChoice = AVIF_CODEC_CHOICE_DAV1D;
        avifDecoderSetIO(ptr, owner.io.as_ptr().cast());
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
        (count, plays)
    };
    Ok((plays, Box::new((0..count).map(move |_| owner.next_frame()))))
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
            let ptr = self.decoder.as_ptr();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::input::Cancel;

    const STILL: &[u8] = include_bytes!("../../tests/fixtures/decode/chart.avif");
    const CYCLE: &[u8] = include_bytes!("../../tests/fixtures/decode/cycle.avifs");

    #[test]
    fn callback_ranges_without_native_decoder() {
        let bytes: Vec<u8> = (0..=255).cycle().take(8192).collect();
        let owner = RangeReader::new(Input::Memory(bytes.clone().into()));
        let raw = Box::into_raw(owner);
        // SAFETY: the allocation starts with avifIO and stays live until the
        // final read. Each call consumes the previous borrow before reuse.
        unsafe {
            let io = raw.cast::<avifIO>();
            let read = (*io).read.unwrap();
            assert!((*io).destroy.is_none());
            assert_eq!((*io).persistent, 0);
            let mut out = avifROData::default();
            assert_eq!(read(io, 1, 0, 1, &mut out), AVIF_RESULT_IO_ERROR);
            assert_eq!(read(io, 0, 8193, 1, &mut out), AVIF_RESULT_IO_ERROR);
            for (offset, size, expected) in [
                (7, 3, 3),
                (0, 8192, 8192),
                (8192, 2, 0),
                (8190, usize::MAX, 2),
                (12, 0, 0),
                (1, 10, 10),
            ] {
                assert_eq!(read(io, 0, offset, size, &mut out), AVIF_RESULT_OK);
                assert_eq!(out.size, expected);
                let start = offset as usize;
                assert_eq!(
                    std::slice::from_raw_parts(out.data, out.size),
                    &bytes[start..start + expected]
                );
            }

            drop(Box::from_raw(raw));
        }
    }

    #[test]
    fn still_and_sequence_survive_iterator_moves() -> Result<()> {
        for (data, count) in [(STILL, 1), (CYCLE, 3)] {
            let (plays, mut frames) = open(Input::Memory(data.into()))?;
            let file = tempfile::NamedTempFile::new()?;
            std::fs::write(file.path(), data)?;
            let (other, mut reference) = open(Input::file(
                file.reopen()?,
                &file.as_file().metadata()?,
                &Cancel::default(),
            )?)?;
            assert_eq!(plays, other);
            for _ in 0..count {
                let relocated = Box::new(frames);
                frames = *relocated;
                let actual = frames.next().unwrap()?;
                let expected = reference.next().unwrap()?;
                assert_eq!(actual.buffer().dimensions(), (48, 32));
                assert_eq!(actual.buffer(), expected.buffer());
                assert_eq!(actual.delay(), expected.delay());
            }

            assert!(frames.next().is_none());
            assert!(reference.next().is_none());
        }

        Ok(())
    }

    #[test]
    fn partial_decode_and_input_failures_release_the_reader() -> Result<()> {
        assert!(open(Input::Memory(b"invalid".as_slice().into())).is_err());
        assert!(
            open(Input::Memory(CYCLE[..CYCLE.len() / 2].into()))
                .and_then(|(_, mut frames)| { frames.try_for_each(|frame| frame.map(drop)) })
                .is_err()
        );
        let tmp = tempfile::NamedTempFile::new()?;
        std::fs::write(tmp.path(), CYCLE)?;
        let cancel = Cancel::default();
        let input = Input::file(tmp.reopen()?, &tmp.as_file().metadata()?, &cancel)?;
        let (_, mut frames) = open(input)?;
        tmp.as_file().set_len(0)?;
        assert!(frames.next().unwrap().is_err());
        drop(frames);
        std::fs::write(tmp.path(), CYCLE)?;
        for n in 0..16 {
            let stop = Cancel::default();
            let input = Input::file(tmp.reopen()?, &tmp.as_file().metadata()?, &stop)?;
            let Input::File { file, .. } = &input else {
                unreachable!()
            };
            let weak = std::sync::Arc::downgrade(file);
            let (_, mut frames) = open(input)?;
            if n % 2 == 1 {
                frames.next().unwrap()?;
                stop.stop();
                assert!(frames.next().unwrap().is_err());
            }

            drop(frames);
            assert!(weak.upgrade().is_none());
        }

        Ok(())
    }
}
