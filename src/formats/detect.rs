// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Identify the container without decoding pixels or consulting the file name.
use image::ImageFormat;
use quick_xml::Reader;
use quick_xml::events::Event;

use super::Format;

const SVG_PREFIX: usize = 64 * 1024;

pub(super) fn detect(bytes: &[u8]) -> Option<Format> {
    if bytes.starts_with(&[0xff, 0x0a]) || bytes.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n") {
        return Some(Format::Jxl);
    }

    if bytes.get(4..8) == Some(b"ftyp") {
        return file_type(bytes);
    }

    match image::guess_format(bytes) {
        Ok(ImageFormat::Jpeg) => Some(Format::Jpeg),
        Ok(ImageFormat::Png) => Some(Format::Png),
        Ok(ImageFormat::Gif) => Some(Format::Gif),
        Ok(ImageFormat::WebP) => Some(Format::WebP),
        Ok(ImageFormat::Tiff) => Some(Format::Tiff),
        Ok(ImageFormat::Bmp) => Some(Format::Bmp),
        Ok(ImageFormat::Ico) => Some(Format::Ico),
        Err(_) if svg_root(bytes) => Some(Format::Svg),
        _ => None,
    }
}

fn file_type(bytes: &[u8]) -> Option<Format> {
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
    let (fields, trailing) = bytes.get(start..end)?.as_chunks::<4>();
    let [major, _minor_version, compatible @ ..] = fields else {
        return None;
    };
    if !trailing.is_empty() {
        return None;
    }

    let mut brands = std::iter::once(major).chain(compatible);
    if brands.clone().any(|b| matches!(b, b"avif" | b"avis")) {
        return Some(Format::Avif);
    }

    // Keep the HEIC label tied to the major brand, regardless of compatibility order.
    let is_heic = |b: &[u8; 4]| matches!(b, b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis");
    if is_heic(major) {
        return Some(Format::Heic);
    }
    brands
        .any(|b| is_heic(b) || matches!(b, b"mif1" | b"msf1"))
        .then_some(Format::Heif)
}

fn svg_root(bytes: &[u8]) -> bool {
    let mut reader = Reader::from_reader(&bytes[..bytes.len().min(SVG_PREFIX)]);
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
    use super::*;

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
        let mut bytes = vec![b' '; SVG_PREFIX];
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
