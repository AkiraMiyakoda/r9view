// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Decode JPEG directly into the display pixel format.
use std::io::BufRead;
use std::io::BufReader;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::io::{self};

use image::RgbaImage;
use image::metadata::Orientation;
use zune_core::colorspace::ColorSpace;
use zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

use super::exif_orientation;
use super::oriented;
use crate::Result;
use crate::animation::Media;
use crate::animation::check_frame_size;

const BUFFER_SIZE: usize = 64 * 1024;

pub(super) fn decode(source: impl Read + Seek) -> Result<Media> {
    let reader = JpegReader(BufReader::with_capacity(BUFFER_SIZE, source));
    let options = DecoderOptions::default()
        .set_strict_mode(false)
        .set_max_width(u16::MAX.into())
        .set_max_height(u16::MAX.into())
        .jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(reader, options);
    decoder.decode_headers()?;
    let (w, h) = decoder.dimensions().ok_or("missing JPEG dimensions")?;
    let (w, h) = (u32::try_from(w)?, u32::try_from(h)?);
    check_frame_size(w, h)?;
    // Preserve the previous image decoder's allocation limit for its native output.
    let channels = match decoder.input_colorspace() {
        Some(ColorSpace::Luma) => 1,
        Some(ColorSpace::LumaA) => 2,
        Some(ColorSpace::RGBA) => 4,
        _ => 3,
    };
    image::Limits::default().reserve(u64::from(w) * u64::from(h) * channels)?;
    let orientation = decoder
        .exif()
        .and_then(|data| exif_orientation(data))
        .unwrap_or(Orientation::NoTransforms);
    let pixels = RgbaImage::from_raw(w, h, decoder.decode()?).ok_or("invalid JPEG pixels")?;
    Ok(Media::still(oriented(pixels, orientation)))
}

// zune-core peeks by reading and seeking backwards. BufReader::seek would
// discard the buffer on every peek, even for a single byte.
struct JpegReader<R>(BufReader<R>);

impl<R: Read> Read for JpegReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl<R: Read> BufRead for JpegReader<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.0.fill_buf()
    }

    fn consume(&mut self, n: usize) {
        self.0.consume(n);
    }
}

impl<R: Read + Seek> Seek for JpegReader<R> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let delta = match from {
            SeekFrom::Current(delta) => delta,
            SeekFrom::Start(pos) => {
                let delta = i128::from(pos) - i128::from(self.stream_position()?);
                let Ok(delta) = i64::try_from(delta) else {
                    return self.0.seek(from);
                };
                delta
            }
            SeekFrom::End(_) => return self.0.seek(from),
        };
        self.0.seek_relative(delta)?;
        self.stream_position()
    }

    fn stream_position(&mut self) -> io::Result<u64> {
        self.0.stream_position()
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn lookahead_reuses_buffer() -> Result<()> {
        let mut reader = JpegReader(BufReader::with_capacity(4, Cursor::new(b"abcdefgh")));
        let mut bytes = [0; 2];
        reader.read_exact(&mut bytes)?;
        assert_eq!(reader.seek(SeekFrom::Current(-2))?, 0);
        assert_eq!(reader.fill_buf()?, b"abcd");
        assert_eq!(reader.seek(SeekFrom::Start(1))?, 1);
        assert_eq!(reader.fill_buf()?, b"bcd");
        assert_eq!(reader.seek(SeekFrom::Start(6))?, 6);
        assert_eq!(reader.fill_buf()?, b"gh");
        Ok(())
    }

    #[test]
    fn stops_before_trailing_data() -> Result<()> {
        for jpeg in [
            include_bytes!("../../tests/fixtures/decode/chart.jpg").as_slice(),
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
