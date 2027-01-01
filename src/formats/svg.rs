// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::io::Read;

use resvg::tiny_skia;
use resvg::usvg;

use super::*;
use crate::config;

fn check_size(size: u64, limit: usize) -> Result<()> {
    if size > (limit * config::MIB) as u64 {
        return Err(fl!(LOADER, "error-svg-too-large", limit = limit.to_string()).into());
    }

    Ok(())
}

// Keep the probe prefix. A file can grow after stat, and pipes have no
// reliable length, so bound the read independently of the size hint.
pub(super) fn read_document(source: impl Read, bytes: &mut Vec<u8>, size: Option<u64>) -> Result<()> {
    read_limited(source, bytes, size, config::get().memory.max_svg_mib)
}

fn read_limited(mut source: impl Read, bytes: &mut Vec<u8>, size: Option<u64>, limit_mib: usize) -> Result<()> {
    if let Some(size) = size {
        check_size(size, limit_mib)?;
        bytes.try_reserve_exact((size as usize).saturating_sub(bytes.len()))?;
    }

    let limit = limit_mib * config::MIB;
    source
        .by_ref()
        .take(limit.saturating_sub(bytes.len()) as u64)
        .read_to_end(bytes)?;
    // Probe one extra byte separately so a full buffer never doubles in size.
    if bytes.len() == limit && std::io::copy(&mut source.take(1), &mut std::io::sink())? != 0 {
        check_size(limit as u64 + 1, limit_mib)?;
    }

    Ok(())
}

#[derive(Clone)]
pub(crate) struct Svg(std::sync::Arc<usvg::Tree>);

impl Svg {
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self> {
        check_size(bytes.len() as u64, config::get().memory.max_svg_mib)?;
        let fonts = usvg::FontdbResolver::system();
        let mut resolvers = usvg::Resolvers {
            font: &fonts,
            ..Default::default()
        };
        resolvers.image_href.resolve_string = Box::new(|_, _, _| None);
        let options = usvg::Options {
            font_family: "DejaVu Sans".into(),
            ..Default::default()
        };
        Ok(Self(usvg::Tree::from_data(bytes, &options, &resolvers)?.into()))
    }

    pub(crate) fn dimensions(&self) -> (u32, u32) {
        let size = self.0.size().to_int_size();
        (size.width(), size.height())
    }

    pub(crate) fn render(&self, (w, h): (u32, u32)) -> Result<RgbaImage> {
        check_frame_size(w, h)?;
        let mut pixmap = tiny_skia::Pixmap::new(w, h).ok_or("invalid SVG size")?;
        let size = self.0.size();
        let transform = tiny_skia::Transform::from_scale(w as f32 / size.width(), h as f32 / size.height());
        resvg::render(&self.0, transform, &mut pixmap.as_mut());
        RgbaImage::from_raw(w, h, pixmap.take_demultiplied()).ok_or_else(|| "invalid SVG pixels".into())
    }

    pub(crate) fn intrinsic(self) -> Result<Media> {
        Ok(Media::still(self.render(self.dimensions())?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_file_stops_at_probe() {
        let mut tail = std::io::Cursor::new(b"extra");
        let mut bytes = b"<svg/>".to_vec();
        assert!(read_document(&mut tail, &mut bytes, Some(u64::MAX)).is_err());
        assert_eq!(tail.position(), 0);
    }

    #[test]
    fn unknown_or_growing_input_stops_at_first_excess_byte() -> Result<()> {
        for hint in [None, Some(6)] {
            let mut bytes = b"<svg/>".to_vec();
            let mut tail = std::io::repeat(b' ').take(2 * config::MIB as u64);
            assert!(read_limited(&mut tail, &mut bytes, hint, 1).is_err());
            assert_eq!(bytes.len(), config::MIB);
            assert_eq!(tail.limit(), config::MIB as u64 + 5);
        }

        let mut bytes = b"<svg/>".to_vec();
        let tail = std::io::repeat(b' ').take((config::MIB - bytes.len()) as u64);
        read_limited(tail, &mut bytes, None, 1)?;
        assert_eq!(bytes.len(), config::MIB);
        Ok(())
    }

    #[test]
    fn subpixel_detail_is_resolved_at_target_size() -> Result<()> {
        let svg = Svg::parse(
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="1">
            <rect x=".25" width=".25" height="1" fill="red"/></svg>"#,
        )?;
        let wide = svg.render((16, 8))?;
        for x in 0..16 {
            assert_eq!(wide[(x, 4)][3], if (2..4).contains(&x) { 255 } else { 0 });
        }
        assert_eq!(svg.render((1, 1))?.dimensions(), (1, 1));
        assert_eq!(svg.intrinsic()?.first.dimensions(), (2, 1));
        Ok(())
    }

    #[test]
    fn large_document_only_allocates_requested_canvas() -> Result<()> {
        let svg = Svg::parse(
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="20000" height="10000">
        <rect width="20000" height="10000" fill="blue"/></svg>"#,
        )?;
        assert_eq!(svg.render((100, 50))?[(99, 49)].0, [0, 0, 255, 255]);
        assert!(svg.render(svg.dimensions()).is_err());
        Ok(())
    }
}
