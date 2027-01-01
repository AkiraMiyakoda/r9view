// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::io::Read;

use jxl_oxide::EnumColourEncoding;
use jxl_oxide::InitializeResult;
use jxl_oxide::JxlImage;
use jxl_oxide::RenderingIntent;

use super::*;
use crate::animation::frame_delay;

pub(super) fn decode(input: Input) -> Result<Media> {
    let (plays, frames) = open(input.clone())?;
    Media::stream(input, plays, frames, |data| Ok(open(data)?.1))
}

fn open(input: Input) -> Result<(u32, Stream)> {
    let mut reader = input.reader();
    let mut buffer = [0; 4096];
    let mut pending = 0;
    // Container headers can straddle chunks. Keep any bytes the parser did
    // not consume and read more only when the requested keyframe needs it.
    let mut feed = move |consume: &mut dyn FnMut(&[u8]) -> Result<usize>| -> Result<()> {
        let read = reader.read(&mut buffer[pending..])?;
        if read == 0 {
            return Err("incomplete JPEG XL".into());
        }

        pending += read;
        let used = consume(&buffer[..pending])?;
        buffer.copy_within(used..pending, 0);
        pending -= used;
        Ok(())
    };
    let mut init = JxlImage::builder()
        .alloc_tracker(jxl_oxide::AllocTracker::with_limit(
            crate::config::get().memory.jxl_decoder_mib * crate::config::MIB,
        ))
        .build_uninit();
    let mut image = loop {
        feed(&mut |data| init.feed_bytes(data).map_err(|e| e.to_string().into()))?;
        match init.try_init().map_err(|e| e.to_string())? {
            InitializeResult::NeedMoreData(next) => init = next,
            InitializeResult::Initialized(image) => break image,
        }
    };
    let (w, h) = (image.width(), image.height());
    check_frame_size(w, h)?;
    let (plays, tick_num, tick_den) = image.image_header().metadata.animation.as_ref().map_or((1, 0, 1), |a| {
        (a.num_loops, u64::from(a.tps_denominator), u64::from(a.tps_numerator))
    });
    let intent = RenderingIntent::Relative;
    image.request_color_encoding(if image.pixel_format().is_grayscale() {
        EnumColourEncoding::gray_srgb(intent)
    } else {
        EnumColourEncoding::srgb(intent)
    });
    let count = image.is_loading_done().then(|| image.num_loaded_keyframes());
    let mut index = 0;
    let mut finalized = false;
    let mut next = move || -> Result<Option<Frame>> {
        while image.num_loaded_keyframes() <= index && !image.is_loading_done() {
            feed(&mut |data| image.feed_bytes(data).map_err(|e| e.to_string().into()))?;
        }

        if image.is_loading_done() && !finalized {
            image.finalize().map_err(|e| e.to_string())?;
            finalized = true;
        }

        if index == image.num_loaded_keyframes() {
            return Ok(None);
        }

        let render = image.render_frame(index).map_err(|e| e.to_string())?;
        let delay = frame_delay(u64::from(render.duration()) * tick_num, tick_den)?;
        let mut stream = render.stream();
        let channels = stream.channels() as usize;
        if !(1..=4).contains(&channels) || (stream.width(), stream.height()) != (w, h) {
            return Err("unsupported JPEG XL layout".into());
        }
        let mut pixels = RgbaImage::new(w, h);
        let mut row = vec![0u8; w as usize * channels];
        for dst in pixels.rows_mut() {
            if stream.write_to_buffer(&mut row) != row.len() {
                return Err("short JPEG XL row".into());
            }

            for (pixel, p) in dst.zip(row.chunks_exact(channels)) {
                pixel.0 = match p {
                    [g] => [*g, *g, *g, 255],
                    [g, a] => [*g, *g, *g, *a],
                    [r, g, b] => [*r, *g, *b, 255],
                    [r, g, b, a] => [*r, *g, *b, *a],
                    _ => unreachable!(),
                };
            }
        }
        index += 1;
        Ok(Some(Frame::from_parts(pixels, 0, 0, delay)))
    };
    let frames: Stream = if let Some(count) = count {
        Box::new((0..count).map(move |_| next()?.ok_or_else(|| "missing JPEG XL frame".into())))
    } else {
        Box::new(std::iter::from_fn(move || next().transpose()))
    };
    Ok((plays, frames))
}
