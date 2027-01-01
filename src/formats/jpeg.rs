// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! System libjpeg-turbo with a bounded source and Rust-owned RGBA output.
use std::ffi::CStr;
use std::ffi::c_void;
use std::io::ErrorKind;
use std::io::Read;
use std::ptr;

use image::RgbaImage;
use image::metadata::Orientation;

use super::exif_orientation;
use super::oriented;
use crate::Result;
use crate::animation::Media;
use crate::animation::check_frame_size;

mod ffi {
    include!(concat!(env!("OUT_DIR"), "/jpeg.rs"));
}

const BUFFER_SIZE: usize = 64 * 1024;

struct Decoder<'a> {
    source: &'a mut dyn Read,
    cancelled: &'a dyn Fn() -> bool,
    buffer: Vec<u8>,
    pixels: Option<RgbaImage>,
    orientation: Orientation,
    error: Option<Box<dyn std::error::Error>>,
}

unsafe extern "C" fn cancelled(user: *mut c_void) -> i32 {
    // SAFETY: the bridge calls synchronously between reads and allocations.
    let decoder = unsafe { &*user.cast::<Decoder<'_>>() };
    (decoder.cancelled)().into()
}

unsafe extern "C" fn read(user: *mut c_void, bytes: *mut *const u8) -> usize {
    // SAFETY: decode lends the decoder to synchronous, non-overlapping
    // callbacks. The input allocation remains valid until the next read.
    let decoder = unsafe { &mut *user.cast::<Decoder<'_>>() };
    loop {
        match decoder.source.read(&mut decoder.buffer) {
            Ok(n) => {
                unsafe { bytes.write(decoder.buffer.as_ptr()) };
                return n;
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => {
                decoder.error = Some(e.into());
                return usize::MAX;
            }
        }
    }
}

unsafe extern "C" fn allocate(
    user: *mut c_void, w: u32, h: u32, grayscale: i32, exif: *const u8, exif_len: usize,
) -> *mut u8 {
    // SAFETY: the bridge calls this once after parsing the header. APP1
    // data belongs to libjpeg and is only borrowed during this callback.
    let decoder = unsafe { &mut *user.cast::<Decoder<'_>>() };
    if exif_len != 0 {
        let data = unsafe { std::slice::from_raw_parts(exif, exif_len) };
        decoder.orientation = exif_orientation(data).unwrap_or(Orientation::NoTransforms);
    }

    if (decoder.cancelled)() {
        return ptr::null_mut();
    }

    match allocate_frame(w, h, grayscale != 0) {
        Ok(image) => decoder.pixels.insert(image).as_mut_ptr(),
        Err(e) => {
            decoder.error = Some(e);
            ptr::null_mut()
        }
    }
}

fn allocate_frame(w: u32, h: u32, grayscale: bool) -> Result<RgbaImage> {
    check_frame_size(w, h)?;
    // Preserve the previous native grayscale/RGB allocation limit.
    let channels = if grayscale { 1 } else { 3 };
    image::Limits::default().reserve(u64::from(w) * u64::from(h) * channels)?;
    Ok(RgbaImage::new(w, h))
}

pub(super) fn decode(mut source: impl Read, stop: impl Fn() -> bool) -> Result<Media> {
    let mut decoder = Decoder {
        source: &mut source,
        cancelled: &stop,
        buffer: vec![0; BUFFER_SIZE],
        pixels: None,
        orientation: Orientation::NoTransforms,
        error: None,
    };
    let mut request = ffi::r9_jpeg {
        user: ptr::from_mut(&mut decoder).cast(),
        cancelled: Some(cancelled),
        read: Some(read),
        allocate: Some(allocate),
        error: [0; 256],
    };
    // SAFETY: the bridge retains no pointers after returning. libjpeg's
    // non-local error exits stay entirely inside the C call.
    let result = unsafe { ffi::r9_decode_jpeg(&mut request) };
    if stop() {
        return Err("decode cancelled".into());
    }

    if result == 0 {
        if let Some(err) = decoder.error {
            return Err(err);
        }

        // SAFETY: the zero-initialized array holds a terminated libjpeg diagnostic.
        let message = unsafe { CStr::from_ptr(request.error.as_ptr()) };
        return Err(format!("JPEG: {}", message.to_string_lossy()).into());
    }

    let pixels = decoder.pixels.ok_or("missing JPEG pixels")?;
    Ok(Media::still(oriented(pixels, decoder.orientation)))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn decode(source: impl Read) -> Result<Media> {
        super::decode(source, || false)
    }

    const CHART: &[u8] = include_bytes!("../../tests/fixtures/decode/chart.jpg");

    #[test]
    fn cancels_during_progress_even_with_all_bytes_buffered() {
        for jpeg in [
            CHART,
            include_bytes!("../../tests/fixtures/decode/progressive.jpg").as_slice(),
        ] {
            let checks = std::cell::Cell::new(0);
            let mut source = Cursor::new(jpeg);
            let result = super::decode(&mut source, || {
                checks.set(checks.get() + 1);
                checks.get() >= 4
            });
            assert_eq!(source.position(), jpeg.len() as u64);
            assert_eq!(result.err().unwrap().to_string(), "decode cancelled");
            // Allocation, three progress callbacks and the final Rust check.
            assert_eq!(checks.get(), 5);
            assert!(decode(jpeg).is_ok());
        }
    }

    #[test]
    fn checks_frame_budget_before_decoding() {
        let mut bytes = CHART.to_vec();
        let height = bytes.windows(2).position(|b| b == [0xff, 0xc0]).unwrap() + 5;
        bytes[height..height + 4].copy_from_slice(&[0x20, 1, 0x40, 0]);
        let err = decode(bytes.as_slice()).err().expect("oversized JPEG");
        assert!(err.to_string().contains("RGBA8 frame 16384x8193 exceeds"), "{err}");
    }

    #[test]
    fn skips_unrelated_metadata_and_reads_split_exif() -> Result<()> {
        let jpeg = include_bytes!("../../tests/fixtures/oriented.jpg");
        let exif = jpeg.windows(6).position(|b| b == b"Exif\0\0").unwrap();
        // Put the EXIF signature across two reads after a non-EXIF APP1.
        let mut bytes = vec![0xff, 0xd8, 0xff, 0xe1];
        let padding = BUFFER_SIZE - exif - 3;
        bytes.extend_from_slice(&((padding - 2) as u16).to_be_bytes());
        bytes.resize(2 + padding, 0);
        bytes.extend_from_slice(&jpeg[2..]);
        assert_eq!(decode(bytes.as_slice())?.first, decode(jpeg.as_slice())?.first);
        Ok(())
    }

    #[test]
    fn missing_end_marker_is_tolerated_but_io_errors_propagate() -> Result<()> {
        struct FailedRead;

        impl Read for FailedRead {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("JPEG read failed"))
            }
        }

        let without_end = &CHART[..CHART.len() - 2];
        assert_eq!(decode(without_end)?.first, decode(CHART)?.first);
        let err = decode(without_end.chain(FailedRead)).err().expect("source failure");
        assert_eq!(err.to_string(), "JPEG read failed");
        Ok(())
    }

    #[test]
    fn malformed_app1_returns_an_error() {
        assert!(decode(&[0xff, 0xd8, 0xff, 0xe1, 0, 1][..]).is_err());
    }

    #[test]
    fn stops_before_trailing_data() -> Result<()> {
        for jpeg in [
            CHART,
            include_bytes!("../../tests/fixtures/decode/progressive.jpg").as_slice(),
        ] {
            let mut bytes = jpeg.to_vec();
            bytes.resize(4 * BUFFER_SIZE, 0);
            let mut source = Cursor::new(bytes);
            let media = decode(&mut source)?;
            assert_eq!(media.first.dimensions(), (48, 32));
            assert!(source.position() <= BUFFER_SIZE as u64);
        }

        Ok(())
    }
}
