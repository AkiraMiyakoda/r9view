// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Expose just the preferred icon to the decoder, which otherwise ranks depth first.
use std::io::BufReader;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::io::{self};

use image::codecs::ico::IcoDecoder;

use super::still;
use crate::Result;
use crate::animation::Media;
use crate::media::input::Input;
use crate::media::input::Reader;
use crate::media::input::seek_position;

const HEADER: usize = 6 + 16;

pub(super) fn decode(input: &Input) -> Result<Media> {
    let icon = Icon::select(input)?;
    still(IcoDecoder::new(BufReader::new(icon))?)
}

// Virtual single-entry ICO. The decoder can seek within the chosen PNG or
// DIB, including its AND mask, without reading adjacent entries or padding.
struct Icon {
    header: [u8; HEADER],
    source: Reader,
    offset: u64,
    len: u64,
    pos: u64,
}

fn rank(entry: &[u8; 16]) -> (u32, u16) {
    let size = |v: u8| if v == 0 { 256 } else { u32::from(v) };
    (
        size(entry[0]) * size(entry[1]),
        u16::from_le_bytes([entry[6], entry[7]]),
    )
}

impl Icon {
    fn select(input: &Input) -> Result<Self> {
        let mut source = input.cursor();
        let mut header = [0; HEADER];
        source.read_exact(&mut header[..6])?;
        let count = u16::from_le_bytes([header[4], header[5]]);
        let mut directory = BufReader::new(source.take(u64::from(count) * 16));
        let mut best = None;
        for _ in 0..count {
            let mut entry = [0; 16];
            directory.read_exact(&mut entry)?;
            if best.as_ref().is_none_or(|prev| rank(&entry) >= rank(prev)) {
                best = Some(entry);
            }
        }

        let entry = best.ok_or("empty ICO")?;
        let offset = u64::from(u32::from_le_bytes(entry[12..16].try_into()?));
        let len = u64::from(u32::from_le_bytes(entry[8..12].try_into()?));
        if offset + len > input.len() {
            return Err("short ICO payload".into());
        }

        header[4..6].copy_from_slice(&1u16.to_le_bytes());
        header[6..18].copy_from_slice(&entry[..12]);
        header[18..].copy_from_slice(&(HEADER as u32).to_le_bytes());
        Ok(Self {
            header,
            source: input.cursor(),
            offset,
            len,
            pos: 0,
        })
    }
}

impl Read for Icon {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = if self.pos < HEADER as u64 {
            (&self.header[self.pos as usize..]).read(buf)?
        } else {
            let relative = self.pos - HEADER as u64;
            if relative >= self.len {
                return Ok(0);
            }

            self.source.seek(SeekFrom::Start(self.offset + relative))?;
            let limit = buf.len().min((self.len - relative) as usize);
            self.source.read(&mut buf[..limit])?
        };
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Icon {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.pos = seek_position(self.pos, HEADER as u64 + self.len, from)?;
        Ok(self.pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_payload_is_bounded_and_seekable() -> Result<()> {
        let mut data = include_bytes!("../../tests/fixtures/formats/multi.ico").to_vec();
        let end = data.len();
        data.extend_from_slice(b"unrelated bytes");
        let input = Input::Memory(data.clone().into());
        let mut icon = Icon::select(&input)?;
        // The third entry beats a smaller 32-bit icon and an equal-size 8-bit icon.
        assert_eq!((icon.offset, icon.len), (244, 104));
        icon.seek(SeekFrom::End(-4))?;
        let mut tail = Vec::new();
        icon.read_to_end(&mut tail)?;
        assert_eq!(tail, &data[end - 4..end]);
        icon.seek(SeekFrom::Start(HEADER as u64))?;
        let mut signature = [0; 8];
        icon.read_exact(&mut signature)?;
        assert_eq!(&signature, b"\x89PNG\r\n\x1a\n");
        assert!(icon.seek(SeekFrom::Current(-100)).is_err());
        assert!(Icon::select(&Input::Memory(data[..end - 1].into())).is_err());
        assert!(Icon::select(&Input::Memory(data[..53].into())).is_err());
        Ok(())
    }

    #[test]
    fn dib_mask_survives_relocation() -> Result<()> {
        // 2x1, 32-bit DIB with a second scanline for the AND mask.
        let mut data = vec![0; 32 + 52];
        data[..8].copy_from_slice(&[0, 0, 1, 0, 1, 0, 2, 1]);
        data[10] = 1;
        data[12] = 32;
        data[14..18].copy_from_slice(&52u32.to_le_bytes());
        data[18..22].copy_from_slice(&32u32.to_le_bytes());
        let dib = &mut data[32..];
        dib[0] = 40;
        dib[4] = 2;
        dib[8] = 2;
        dib[12] = 1;
        dib[14] = 32;
        dib[40..48].fill(255);
        dib[48] = 0x80;
        let image = decode(&Input::Memory(data.into()))?.first;
        assert_eq!(image.dimensions(), (2, 1));
        assert_eq!(image[(0, 0)][3], 0);
        assert_eq!(image[(1, 0)][3], 255);
        Ok(())
    }
}
