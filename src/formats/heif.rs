// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Read HEIF items or the first sequence sample from the probed input.
use std::ffi::CStr;
use std::ffi::c_void;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Seek;
use std::ptr;
use std::sync::Mutex;

use ffi::*;
use image::RgbaImage;
use scopeguard::defer;

use crate::Result;
use crate::animation::Media;
use crate::animation::check_frame_size;
use crate::animation::max_frame_pixels;
use crate::media::input::Input;
use crate::media::input::Reader;

#[allow(non_camel_case_types, non_snake_case, non_upper_case_globals, dead_code, clippy::all)]
mod ffi {
    include!(concat!(env!("OUT_DIR"), "/heif.rs"));
}

struct Source {
    len: i64,
    reader: Mutex<BufReader<Reader>>,
}

unsafe extern "C" fn position(data: *mut c_void) -> i64 {
    // SAFETY: decode keeps the source alive until the context is freed.
    let source = unsafe { &*data.cast::<Source>() };
    source
        .reader
        .lock()
        .ok()
        .and_then(|mut r| r.stream_position().ok())
        .map_or(-1, |p| p as i64)
}

unsafe extern "C" fn seek(offset: i64, data: *mut c_void) -> i32 {
    // SAFETY: same lifetime as position.
    let source = unsafe { &*data.cast::<Source>() };
    if !(0..=source.len).contains(&offset) {
        return 1;
    }

    let Ok(mut reader) = source.reader.lock() else { return 1 };
    let Ok(current) = reader.stream_position() else {
        return 1;
    };
    i32::from(reader.seek_relative(offset - current as i64).is_err())
}

unsafe extern "C" fn read(out: *mut c_void, size: usize, data: *mut c_void) -> i32 {
    // SAFETY: same lifetime as position. libheif supplies size writable bytes.
    let source = unsafe { &*data.cast::<Source>() };
    let Ok(mut reader) = source.reader.lock() else { return 1 };
    let mut copied = 0;
    while copied < size {
        let Ok(buf) = reader.fill_buf() else { return 1 };
        if buf.is_empty() {
            return 1;
        }

        let n = buf.len().min(size - copied);
        // The destination may be uninitialized and is separate from our buffer.
        unsafe { ptr::copy_nonoverlapping(buf.as_ptr(), out.cast::<u8>().add(copied), n) };
        reader.consume(n);
        copied += n;
    }

    0
}

unsafe extern "C" fn available(size: i64, data: *mut c_void) -> heif_reader_grow_status {
    // SAFETY: same lifetime as position. Our inputs have a fixed size.
    let source = unsafe { &*data.cast::<Source>() };
    if (0..=source.len).contains(&size) {
        heif_reader_grow_status_size_reached
    } else {
        heif_reader_grow_status_size_beyond_eof
    }
}

fn check(err: heif_error) -> Result<()> {
    if err.code == heif_error_Plugin_loading_error || err.subcode == heif_suberror_No_matching_decoder_installed {
        return Err("No matching HEIF decoder. For HEVC, check libde265 (libde265-0 on Debian and Ubuntu) and the libheif plugin.".into());
    }

    if err.code != heif_error_Ok {
        if err.message.is_null() {
            return Err(format!("HEIF error {} ({})", err.code, err.subcode).into());
        }

        // SAFETY: consume the library diagnostic before the next call.
        let msg = unsafe { CStr::from_ptr(err.message) }.to_string_lossy();
        return Err(format!("HEIF: {msg}").into());
    }

    Ok(())
}

pub(super) fn decode(input: &Input) -> Result<Media> {
    let source = Source {
        len: input.len().try_into()?,
        reader: Mutex::new(input.reader()),
    };
    decode_source(&source)
}

fn decode_source(source: &Source) -> Result<Media> {
    let reader = heif_reader {
        reader_api_version: 1,
        get_position: Some(position),
        read: Some(read),
        seek: Some(seek),
        wait_for_file_size: Some(available),
        ..Default::default()
    };
    // SAFETY: guards release resources in reverse order on every exit. Both
    // reader and source outlive the context, including all tile workers.
    unsafe {
        check(heif_init(ptr::null_mut()))?;
        defer! { heif_deinit() }
        let ctx = heif_context_alloc();
        if ctx.is_null() {
            return Err("HEIF context allocation failed".into());
        }

        defer! { heif_context_free(ctx) }
        let limits = heif_context_get_security_limits(ctx);
        if limits.is_null() {
            return Err("missing HEIF limits".into());
        }

        (*limits).max_image_size_pixels = max_frame_pixels();
        check(heif_context_read_from_reader(
            ctx,
            &reader,
            ptr::from_ref(source).cast_mut().cast(),
            ptr::null(),
        ))?;
        let options = heif_decoding_options_alloc();
        if options.is_null() {
            return Err("HEIF options allocation failed".into());
        }

        let _options = scopeguard::guard(options, |p| heif_decoding_options_free(p));
        // Older releases share the SONAME but lack the edit-list field.
        if (*options).version < 8 {
            return Err("HEIF requires libheif 1.21 or newer".into());
        }

        (*options).convert_hdr_to_8bit = 1;
        (*options).ignore_sequence_editlist = 1;
        let mut image = ptr::null_mut();
        if heif_context_get_number_of_top_level_images(ctx) == 0 && heif_context_has_sequence(ctx) != 0 {
            let track = heif_context_get_track(ctx, 0);
            if track.is_null() {
                return Err("missing HEIF visual track".into());
            }

            defer! { heif_track_release(track) }
            let (mut w, mut h) = (0, 0);
            check(heif_track_get_image_resolution(track, &mut w, &mut h))?;
            check_frame_size(w.into(), h.into())?;
            check(heif_track_decode_next_image(
                track,
                &mut image,
                heif_colorspace_RGB,
                heif_chroma_interleaved_RGBA,
                options,
            ))?;
        } else {
            let mut handle = ptr::null_mut();
            check(heif_context_get_primary_image_handle(ctx, &mut handle))?;
            if handle.is_null() {
                return Err("missing HEIF primary image".into());
            }

            defer! { heif_image_handle_release(handle) }
            check_frame_size(
                heif_image_handle_get_width(handle).try_into()?,
                heif_image_handle_get_height(handle).try_into()?,
            )?;
            check(heif_decode_image(
                handle,
                &mut image,
                heif_colorspace_RGB,
                heif_chroma_interleaved_RGBA,
                options,
            ))?;
        }

        if image.is_null() {
            return Err("missing decoded HEIF image".into());
        }

        defer! { heif_image_release(image) }
        Ok(Media::still(copy_rgba(image)?))
    }
}

// SAFETY: image must be a live interleaved RGBA8 image from libheif.
unsafe fn copy_rgba(image: *mut heif_image) -> Result<RgbaImage> {
    let (w, h) = unsafe {
        (
            heif_image_get_primary_width(image).try_into()?,
            heif_image_get_primary_height(image).try_into()?,
        )
    };
    check_frame_size(w, h)?;
    let mut stride = 0;
    let plane = unsafe { heif_image_get_plane_readonly2(image, heif_channel_interleaved, &mut stride) };
    let row = w as usize * 4;
    if plane.is_null() || stride < row || stride > isize::MAX as usize / h as usize {
        return Err("invalid HEIF RGBA plane".into());
    }

    let mut pixels = RgbaImage::new(w, h);
    for (y, dst) in pixels.chunks_exact_mut(row).enumerate() {
        // Copy only initialized pixels, skipping any row padding.
        dst.copy_from_slice(unsafe { std::slice::from_raw_parts(plane.add(y * stride), row) });
    }

    if unsafe { heif_image_is_premultiplied_alpha(image) } != 0 {
        for pixel in pixels.pixels_mut() {
            let alpha = u16::from(pixel[3]);
            if alpha > 0 && alpha < 255 {
                for c in &mut pixel.0[..3] {
                    *c = ((u16::from(*c) * 255 + alpha / 2) / alpha).min(255) as u8;
                }
            }
        }
    }

    Ok(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_unused_box_payload() -> Result<()> {
        for fixture in [
            include_bytes!("../../tests/fixtures/decode/chart.heic").as_slice(),
            include_bytes!("../../tests/fixtures/decode/sequence.heif").as_slice(),
        ] {
            // Advertise the full file length but make only the box header
            // available. Any attempt to read the free payload will hit EOF.
            let mut bytes = fixture.to_vec();
            let size = 128u32 << 20;
            bytes.extend_from_slice(&size.to_be_bytes());
            bytes.extend_from_slice(b"free");
            let source = Source {
                len: (fixture.len() + size as usize) as i64,
                reader: Mutex::new(Input::Memory(bytes.into()).reader()),
            };
            assert_eq!(decode_source(&source)?.first.dimensions(), (48, 32));
        }

        Ok(())
    }

    #[test]
    fn rejects_missing_primary_payload() {
        let bytes = include_bytes!("../../tests/fixtures/decode/chart.heic");
        assert!(decode(&Input::Memory(bytes[..bytes.len() / 2].into())).is_err());
    }
}
