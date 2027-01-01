// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use resvg::tiny_skia;
use resvg::usvg;

use super::*;

#[derive(Clone)]
pub(crate) struct Svg(std::sync::Arc<usvg::Tree>);

impl Svg {
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self> {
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
