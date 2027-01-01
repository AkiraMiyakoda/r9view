// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use image::Delay;
use image::Pixel;
use image::Rgba;
use image::codecs::png::PngDecoder;
use png::BlendOp;
use png::ColorType;
use png::DisposeOp;

use super::*;

pub(super) fn decode(bytes: Bytes) -> Result<Media> {
    let mut decoder = PngDecoder::new(Cursor::new(bytes.clone()))?;
    if !decoder.is_apng()? {
        return still(decoder);
    }
    let (plays, stream) = open(bytes.clone(), orientation(&mut decoder)?)?;
    Media::stream(bytes, plays, stream, |data| {
        let orientation = orientation(&mut PngDecoder::new(Cursor::new(data.clone()))?)?;
        Ok(open(data, orientation)?.1)
    })
}

// Normalize even 16-bit APNGs before composing each patch onto the canvas.
fn open(bytes: Bytes, orientation: Orientation) -> Result<(u32, Stream)> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info()?;
    let info = reader.info();
    let ac = info.animation_control.ok_or("missing acTL")?;
    check_frame_size(info.width, info.height)?;
    let mut canvas = RgbaImage::new(info.width, info.height);
    let mut raw = vec![0; reader.output_buffer_size().ok_or("PNG size overflow")?];
    if info.frame_control.is_none() {
        // A standalone default image is not part of the animation.
        reader.next_frame(&mut raw)?;
    }
    let frames = (0..ac.num_frames).map(move |_| -> Result<Frame> {
        let out = reader.next_frame(&mut raw)?;
        let f = reader.info().frame_control.ok_or("missing fcTL")?;
        let mut displayed = canvas.clone();
        for (i, p) in raw[..out.buffer_size()]
            .chunks_exact(out.color_type.samples())
            .enumerate()
        {
            let color = Rgba(match out.color_type {
                ColorType::Grayscale => [p[0], p[0], p[0], 255],
                ColorType::GrayscaleAlpha => [p[0], p[0], p[0], p[1]],
                ColorType::Rgb => [p[0], p[1], p[2], 255],
                ColorType::Rgba => [p[0], p[1], p[2], p[3]],
                ColorType::Indexed => return Err("unexpanded palette".into()),
            });
            let x = f.x_offset + i as u32 % out.width;
            let y = f.y_offset + i as u32 / out.width;
            let dst = displayed.get_pixel_mut_checked(x, y).ok_or("invalid APNG bounds")?;
            match f.blend_op {
                BlendOp::Source => *dst = color,
                BlendOp::Over => dst.blend(&color),
            }

            match f.dispose_op {
                DisposeOp::None => canvas[(x, y)] = *dst,
                DisposeOp::Background => canvas[(x, y)] = Rgba([0; 4]),
                DisposeOp::Previous => {}
            }
        }
        let den = if f.delay_den == 0 { 100 } else { f.delay_den.into() };
        let delay = Delay::from_numer_denom_ms(u32::from(f.delay_num) * 1000, den);
        Ok(Frame::from_parts(oriented(displayed, orientation), 0, 0, delay))
    });
    Ok((ac.num_plays, Box::new(frames)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_disposal_and_16bit() -> Result<()> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
        encoder.set_color(ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Sixteen);
        encoder.set_animated(4, 1)?;
        let mut writer = encoder.write_header()?;
        let red = [255, 255, 0, 0, 0, 0, 255, 255];
        let green = [0, 0, 255, 255, 0, 0, 255, 255];
        writer.write_image_data(&[red, red].concat())?;
        writer.set_frame_dimension(1, 1)?;
        writer.set_dispose_op(DisposeOp::Previous)?;
        writer.write_image_data(&green)?;
        writer.set_frame_position(1, 0)?;
        writer.set_dispose_op(DisposeOp::Background)?;
        writer.write_image_data(&green)?;
        writer.set_frame_position(0, 0)?;
        writer.set_blend_op(BlendOp::Over)?;
        writer.write_image_data(&[0; 8])?;
        writer.finish()?;
        let (_, mut frames) = open(bytes.into(), Orientation::NoTransforms)?;
        let r = [255, 0, 0, 255];
        let g = [0, 255, 0, 255];
        for pair in [[r, r], [g, r], [r, g], [r, [0; 4]]] {
            assert_eq!(frames.next().unwrap()?.buffer().as_raw(), &pair.concat());
        }
        Ok(())
    }
}
