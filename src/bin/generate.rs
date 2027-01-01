// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use image::ImageEncoder;
use image::Rgb;
use image::RgbImage;
fn main() -> r9view::Result<()> {
    std::fs::create_dir_all("tests/fixtures")?;
    RgbImage::from_fn(512, 512, |x, y| Rgb([if (x + y) % 2 == 0 { 0 } else { 255 }; 3]))
        .save("tests/fixtures/checker.png")?;
    // Low bytes identify the position within a tile. Blue mod 4 identifies the tile.
    RgbImage::from_fn(512, 512, |x, y| {
        Rgb([
            x as u8,
            y as u8,
            (((x * 13 + y * 37) * 4) % 256 + x / 256 + 2 * (y / 256)) as u8,
        ])
    })
    .save("tests/fixtures/position.png")?;
    // A landscape raster tagged for clockwise portrait display (TIFF Orientation 6).
    let src = RgbImage::from_fn(480, 320, |x, y| {
        Rgb([
            (x * 255 / 479) as u8,
            (y * 255 / 319) as u8,
            if x < 160 && y < 100 { 255 } else { 32 },
        ])
    });
    let mut out = std::io::BufWriter::new(std::fs::File::create("tests/fixtures/oriented.jpg")?);
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92);
    encoder.set_exif_metadata(vec![
        0x49, 0x49, 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
    ])?;
    encoder.encode_image(&src)?;
    std::io::Write::flush(&mut out)?;
    animation()
}

// A moving disk over a static grid. Only the 40x40 patch changes after frame 0.
fn animation() -> r9view::Result<()> {
    use gif::DisposalMethod;
    use gif::Encoder;
    use gif::Frame;
    use gif::Repeat;
    let mut out = std::io::BufWriter::new(std::fs::File::create("tests/fixtures/bounce.gif")?);
    let mut enc = Encoder::new(
        &mut out,
        320,
        180,
        &[
            0, 0, 0, 15, 27, 49, 30, 52, 78, 255, 161, 66, 255, 221, 148, 93, 212, 217,
        ],
    )?;
    enc.set_repeat(Repeat::Infinite)?;
    let mut grid = vec![1; 320 * 180];
    for (i, c) in grid.iter_mut().enumerate() {
        let (x, y) = (i % 320, i / 320);
        if x % 20 == 0 || y % 20 == 0 {
            *c = 2
        }

        if (154..157).contains(&y) {
            *c = 5
        }
    }
    enc.write_frame(&Frame {
        width: 320,
        height: 180,
        delay: 8,
        dispose: DisposalMethod::Keep,
        buffer: grid.into(),
        ..Default::default()
    })?;
    let mut disk = vec![0; 40 * 40];
    for (i, c) in disk.iter_mut().enumerate() {
        let (x, y) = (i as i32 % 40 - 20, i as i32 / 40 - 20);
        if x * x + y * y <= 18 * 18 {
            *c = if (x + 6).pow(2) + (y + 7).pow(2) < 16 { 4 } else { 3 };
        }
    }

    for i in 0..48 {
        let t = (i as f64 / 24. - 1.).abs();
        let height = 4. * t * (1. - t);
        enc.write_frame(&Frame {
            width: 40,
            height: 40,
            left: (12. + 256. * t).round() as u16,
            top: (116. - 105. * height).round() as u16,
            transparent: Some(0),
            delay: 4,
            dispose: DisposalMethod::Previous,
            buffer: std::borrow::Cow::Borrowed(&disk),
            ..Default::default()
        })?;
    }
    enc.into_inner()?;
    std::io::Write::flush(&mut out)?;
    Ok(())
}
