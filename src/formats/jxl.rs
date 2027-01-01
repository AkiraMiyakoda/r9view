// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use jxl_oxide::EnumColourEncoding;
use jxl_oxide::JxlImage;
use jxl_oxide::RenderingIntent;

use super::*;
use crate::animation::frame_delay;

pub(super) fn decode(bytes: Bytes) -> Result<Media> {
    let (plays, frames) = open(bytes.clone())?;
    Media::stream(bytes, plays, frames, |data| Ok(open(data)?.1))
}

fn open(bytes: Bytes) -> Result<(u32, Stream)> {
    let mut image = JxlImage::builder()
        .alloc_tracker(jxl_oxide::AllocTracker::with_limit(
            crate::config::get().memory.jxl_decoder_mib * crate::config::MIB,
        ))
        .read(bytes.as_ref())
        .map_err(|e| e.to_string())?;
    if !image.is_loading_done() {
        return Err("incomplete JPEG XL".into());
    }
    let count = image.num_loaded_keyframes();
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
    // Keyframe headers are indexed up front; render only on demand.
    let frames = (0..count).map(move |index| -> Result<Frame> {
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
        Ok(Frame::from_parts(pixels, 0, 0, delay))
    });
    Ok((plays, Box::new(frames)))
}
