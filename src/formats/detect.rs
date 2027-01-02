// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Identify the container without decoding pixels or consulting the file name.
use std::fs::File;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::ops::Range;
use std::os::unix::fs::FileTypeExt;
use std::path::Path;

use i18n_embed_fl::fl;
use image::ImageFormat;
use quick_xml::Reader;
use quick_xml::events::Event;
use rustix::event::PollFd;
use rustix::event::PollFlags;
use rustix::event::Timespec;
use rustix::event::poll;

use super::Encoded;
use super::Format;
use super::svg;
use crate::Result;
use crate::i18n::LOADER;
use crate::media::input::Cancel;
use crate::media::input::Input;

struct Probe<'a> {
    file: File,
    fifo: bool,
    cancel: &'a Cancel,
}

impl Read for Probe<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.cancel.check()?;
        let n = buf.len().min(PREFIX_LIMIT);
        if !self.fifo || n == 0 {
            return self.file.read(&mut buf[..n]);
        }

        // Before the first writer connects a nonblocking FIFO read returns
        // zero. Wait for data or hangup so that only a real close means EOF.
        let timeout = Timespec {
            tv_sec: 0,
            tv_nsec: 25_000_000,
        };
        loop {
            self.cancel.check()?;
            let mut fds = [PollFd::new(&self.file, PollFlags::IN)];
            match poll(&mut fds, Some(&timeout)) {
                Ok(0) | Err(rustix::io::Errno::INTR) => continue,
                Err(error) => return Err(error.into()),
                Ok(_) => {}
            }

            match self.file.read(&mut buf[..n]) {
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => continue,
                result => return result,
            }
        }
    }
}

impl Seek for Probe<'_> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.file.seek(pos)
    }
}

// The SVG root must occur within this prefix. Also bound storage for ftyp probing.
const PREFIX_LIMIT: usize = 64 * 1024;
// Includes the longest raster signature and the extended BMFF box header.
const HEADER: usize = 16;

/// Probe before choosing whether to retain the open file or take a byte snapshot.
pub(crate) fn read_image(path: &Path, cancel: &Cancel) -> Result<Encoded> {
    cancel.check()?;
    let file = crate::media::input::open_input(path)?;
    let meta = file.metadata()?;
    let mut file = Probe {
        file,
        fifo: meta.file_type().is_fifo(),
        cancel,
    };
    let mut bytes = Vec::with_capacity(HEADER);
    let format = probe(&mut file, &mut bytes)?;
    let known_size = meta.is_file() && meta.len() != 0;
    if format == Format::Svg {
        svg::read_document(file, &mut bytes, known_size.then_some(meta.len()))?;
        return Ok(Encoded::Svg(bytes));
    }

    if known_size {
        let input = Input::file(file.file, &meta, cancel)?;
        input.check()?;
        return Ok(Encoded::Raster(input, format));
    }

    file.read_to_end(&mut bytes)?;
    let format = detect(&bytes).ok_or_else(|| fl!(LOADER, "error-unsupported"))?;
    Ok(Encoded::snapshot(bytes, format))
}

fn probe(input: &mut (impl Read + Seek), bytes: &mut Vec<u8>) -> Result<Format> {
    input.take(HEADER as u64).read_to_end(bytes)?;
    let format = match header(bytes) {
        Some(Header::Image(format)) => Some(format),
        Some(Header::Xml) => {
            input.take((PREFIX_LIMIT - HEADER) as u64).read_to_end(bytes)?;
            svg_root(bytes).then_some(Format::Svg)
        }
        Some(Header::FileType(range)) => probe_file_type(input, bytes, range)?,
        None => None,
    };
    format.ok_or_else(|| fl!(LOADER, "error-unsupported").into())
}

// Keep ordinary boxes in the snapshot. Scan additional compatible brands
// in fixed-size blocks, even if the declared box length is enormous.
fn probe_file_type(
    input: &mut (impl Read + Seek), bytes: &mut Vec<u8>, range: Range<usize>,
) -> std::io::Result<Option<Format>> {
    // Reject a truncated large box before scanning what might be the entire file.
    if range.end > PREFIX_LIMIT {
        if input.seek(SeekFrom::End(0))? < range.end as u64 {
            return Ok(None);
        }

        input.seek(SeekFrom::Start(HEADER as u64))?;
    }

    let end = range.end.min(PREFIX_LIMIT);
    input.take((end - HEADER) as u64).read_to_end(bytes)?;
    if bytes.len() < end {
        return Ok(None);
    }

    let mut format = brands(&bytes[range.start..]);

    let mut remaining = range.end - end;
    let mut block = Vec::new();
    while remaining > 0 && format != Some(Format::Avif) {
        let n = remaining.min(PREFIX_LIMIT);
        block.clear();
        input.take(n as u64).read_to_end(&mut block)?;
        if block.len() < n {
            return Ok(None);
        }

        let compatible = block.as_chunks::<4>().0;
        if compatible.iter().any(|b| matches!(b, b"avif" | b"avis")) {
            format = Some(Format::Avif);
            break;
        }

        if format.is_none() && compatible.iter().any(is_image_brand) {
            format = Some(Format::Heif);
        }

        remaining -= n;
    }

    if format.is_some() && end < range.end {
        input.seek(SeekFrom::Start(end as u64))?;
    }

    Ok(format)
}

pub(super) fn detect(bytes: &[u8]) -> Option<Format> {
    match header(bytes)? {
        Header::Image(format) => Some(format),
        Header::FileType(range) => brands(bytes.get(range)?),
        Header::Xml => svg_root(bytes).then_some(Format::Svg),
    }
}

enum Header {
    Image(Format),
    FileType(Range<usize>),
    Xml,
}

fn header(bytes: &[u8]) -> Option<Header> {
    if bytes.starts_with(&[0xff, 0x0a]) || bytes.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n") {
        return Some(Header::Image(Format::Jxl));
    }

    if bytes.get(4..8) == Some(b"ftyp") {
        return file_type(bytes).map(Header::FileType);
    }

    let format = match image::guess_format(bytes) {
        Ok(ImageFormat::Jpeg) => Format::Jpeg,
        Ok(ImageFormat::Png) => Format::Png,
        Ok(ImageFormat::Gif) => Format::Gif,
        Ok(ImageFormat::WebP) => Format::WebP,
        Ok(ImageFormat::Tiff) => Format::Tiff,
        Ok(ImageFormat::Bmp) => Format::Bmp,
        Ok(ImageFormat::Ico) => Format::Ico,
        Err(_) => {
            let start = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes).trim_ascii_start();
            return (start.is_empty() || start.starts_with(b"<")).then_some(Header::Xml);
        }
        _ => return None,
    };
    Some(Header::Image(format))
}

fn file_type(bytes: &[u8]) -> Option<Range<usize>> {
    let size = u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?);
    let (start, end) = match size {
        // A box extending to EOF leaves no room for image data.
        0 => return None,
        1 => (
            16,
            usize::try_from(u64::from_be_bytes(bytes.get(8..16)?.try_into().ok()?)).ok()?,
        ),
        _ => (8, size as usize),
    };
    (end >= start + 8 && end % 4 == 0).then_some(start..end)
}

fn is_heic(brand: &[u8; 4]) -> bool {
    matches!(brand, b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis")
}

fn is_image_brand(brand: &[u8; 4]) -> bool {
    is_heic(brand) || matches!(brand, b"mif1" | b"msf1" | b"avif" | b"avis")
}

fn brands(bytes: &[u8]) -> Option<Format> {
    let [major, _minor_version, compatible @ ..] = bytes.as_chunks::<4>().0 else {
        return None;
    };
    let mut brands = std::iter::once(major).chain(compatible);
    if brands.clone().any(|b| matches!(b, b"avif" | b"avis")) {
        return Some(Format::Avif);
    }

    // Keep the HEIC label tied to the major brand, regardless of compatibility order.
    if is_heic(major) {
        return Some(Format::Heic);
    }

    brands.any(is_image_brand).then_some(Format::Heif)
}

fn svg_root(bytes: &[u8]) -> bool {
    let mut reader = Reader::from_reader(&bytes[..bytes.len().min(PREFIX_LIMIT)]);
    loop {
        match reader.read_event() {
            Ok(Event::Start(tag) | Event::Empty(tag)) => return tag.local_name().as_ref() == b"svg",
            Ok(Event::Decl(_) | Event::PI(_) | Event::Comment(_) | Event::DocType(_)) => {}
            Ok(Event::Text(text)) if text.iter().all(u8::is_ascii_whitespace) => {}
            _ => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn read_supported(mut input: impl Read + Seek) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let format = probe(&mut input, &mut bytes)?;
        input.read_to_end(&mut bytes)?;
        assert_eq!(detect(&bytes), Some(format));
        Ok(bytes)
    }

    #[test]
    fn rejects_unknown_files_without_reading_the_payload() {
        for (prefix, consumed) in [
            (b"not an image".as_slice(), HEADER),
            (b"<html>", PREFIX_LIMIT),
            (b"\0\0\0\x18ftypisomavifiso2mp41", 24),
            (b"\0\0\0\x10ftypisom\0\0\0\0avif", 16),
        ] {
            let mut bytes = prefix.to_vec();
            bytes.resize(2 * PREFIX_LIMIT, 0);
            let mut input = Cursor::new(bytes);
            let err = read_supported(&mut input).unwrap_err();
            assert_eq!(err.to_string(), fl!(LOADER, "error-unsupported"));
            assert_eq!(input.position(), consumed as u64);
        }
    }

    #[test]
    fn large_file_type_scans_only_brands_and_preserves_the_snapshot() {
        let end = 2 * PREFIX_LIMIT + 4;
        let mut bytes = b"\0\0\0\x01ftyp".to_vec();
        bytes.extend_from_slice(&(end as u64).to_be_bytes());
        bytes.extend_from_slice(b"isomavif"); // The minor version is not a brand.
        bytes.resize(end, 0);
        bytes.extend_from_slice(b"heic payload");
        let mut input = Cursor::new(&bytes);
        assert!(read_supported(&mut input).is_err());
        assert_eq!(input.position(), end as u64);

        bytes[end - 4..end].copy_from_slice(b"avis");
        assert_eq!(read_supported(Cursor::new(&bytes)).unwrap(), bytes);
        bytes[16..20].copy_from_slice(b"heic");
        let snapshot = read_supported(Cursor::new(&bytes)).unwrap();
        assert_eq!(detect(&snapshot), Some(Format::Avif));
        assert!(read_supported(Cursor::new(&bytes[..end - 1])).is_err());
    }

    #[test]
    fn oversized_declaration_does_not_require_a_matching_allocation() {
        let bytes = b"\0\0\0\x01ftyp\x7f\xff\xff\xff\xff\xff\xff\xfcavif\0\0\0\0";
        assert!(read_supported(Cursor::new(bytes)).is_err());
    }

    #[test]
    fn signature_probe_preserves_short_files_and_svg_boundary() {
        for bytes in [
            b"\xff\x0a".as_slice(),
            b"<svg/>",
            b"\xef\xbb\xbf  <svg/>",
            b"\xff\x0a\0\0ftyp",
        ] {
            assert_eq!(read_supported(Cursor::new(bytes)).unwrap(), bytes);
        }

        let mut bytes = vec![b' '; PREFIX_LIMIT - 6];
        bytes.extend_from_slice(b"<svg/>trailing data");
        assert_eq!(read_supported(Cursor::new(&bytes)).unwrap(), bytes);
        bytes.insert(0, b' ');
        assert!(read_supported(Cursor::new(bytes)).is_err());
    }

    #[test]
    fn only_image_brands_select_a_decoder() {
        assert_eq!(detect(b"\0\0\0\x18ftypisom\0\0\0\0iso2mp41"), None);
        assert_eq!(detect(b"\0\0\0\x10ftypisomavif"), None);
        assert_eq!(detect(b"\0\0\0\x10ftypisomheic"), None);
        assert_eq!(detect(b"\0\0\0\x10ftypisom\0\0\0\0avif"), None);
        assert_eq!(detect(b"\0\0\0\x10ftypheicavif"), Some(Format::Heic));
        assert_eq!(detect(b"\0\0\0\x14ftypisom\0\0\0\0msf1"), Some(Format::Heif));
        assert_eq!(detect(b"\0\0\0\x14ftypmif1\0\0\0\0avif"), Some(Format::Avif));
        assert_eq!(detect(b"\0\0\0\x14ftypmsf1\0\0\0\0avis"), Some(Format::Avif));
    }

    #[test]
    fn compatible_brand_order_does_not_change_the_label() {
        for brands in [b"heicmif1", b"mif1heic"] {
            let mut bytes = b"\0\0\0\x18ftypisom\0\0\0\0".to_vec();
            bytes.extend_from_slice(brands);
            assert_eq!(detect(&bytes), Some(Format::Heif));
        }
    }

    #[test]
    fn file_type_size_and_alignment() {
        let extended = b"\0\0\0\x01ftyp\0\0\0\0\0\0\0\x1cmif1\0\0\0\0avif";
        assert_eq!(detect(extended), Some(Format::Avif));
        for len in 0..extended.len() {
            assert_eq!(detect(&extended[..len]), None);
        }

        for size in [0u32, 7, 8, 12, 15, 17, 24, u32::MAX] {
            let mut bytes = *b"\0\0\0\0ftypavif\0\0\0\0mif1";
            bytes[..4].copy_from_slice(&size.to_be_bytes());
            assert_eq!(detect(&bytes), None, "size {size}");
        }
    }

    #[test]
    fn svg_requires_the_root_element() {
        let svg = b"\xef\xbb\xbf<?xml version='1.0'?>\n<!-- logo -->\n<!DOCTYPE svg><svg/>";
        assert_eq!(detect(svg), Some(Format::Svg));
        assert_eq!(
            detect(b"<s:svg xmlns:s='http://www.w3.org/2000/svg'>"),
            Some(Format::Svg)
        );
        assert_eq!(detect(b"<html><svg/></html>"), None);
        assert_eq!(detect(b"<!-- <svg> --><other/>"), None);
        assert_eq!(detect(b"<svgx/>"), None);
        assert_eq!(detect(b"binary\0<svg/>"), None);
    }

    #[test]
    fn svg_detection_stops_at_prefix_limit() {
        let mut bytes = vec![b' '; PREFIX_LIMIT];
        bytes.extend_from_slice(b"<svg/>");
        assert_eq!(detect(&bytes), None);
        assert_eq!(detect(&bytes[6..]), Some(Format::Svg));
    }

    #[test]
    fn jpeg_xl_signatures() {
        assert_eq!(detect(b"\xff\x0a"), Some(Format::Jxl));
        assert_eq!(detect(b"\0\0\0\x0cJXL \r\n\x87\n"), Some(Format::Jxl));
    }
}
