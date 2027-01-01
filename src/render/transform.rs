// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Orthogonal transforms applied in the current display coordinate system.
use std::sync::Arc;

use image::RgbaImage;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Transform {
    RotateLeft,
    RotateRight,
    FlipHorizontal,
    FlipVertical,
}

/// Transpose the source axes first, then mirror the displayed axes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Orientation {
    transpose: bool,
    flip_x: bool,
    flip_y: bool,
}

impl Orientation {
    pub fn apply(&mut self, op: Transform) {
        use Transform::*;
        match op {
            FlipHorizontal => self.flip_x = !self.flip_x,
            FlipVertical => self.flip_y = !self.flip_y,
            RotateLeft | RotateRight => {
                self.transpose = !self.transpose;
                std::mem::swap(&mut self.flip_x, &mut self.flip_y);
                if op == RotateRight {
                    self.flip_x = !self.flip_x;
                } else {
                    self.flip_y = !self.flip_y;
                }
            }
        }
    }

    pub fn size(self, (w, h): (u32, u32)) -> (u32, u32) {
        if self.transpose { (h, w) } else { (w, h) }
    }

    pub(super) fn flags(self) -> [i32; 4] {
        [self.flip_x.into(), self.flip_y.into(), self.transpose.into(), 0]
    }

    pub fn pixels(self, source: Arc<RgbaImage>) -> Arc<RgbaImage> {
        if self == Self::default() {
            return source;
        }
        let (w, h) = self.size(source.dimensions());
        Arc::new(RgbaImage::from_fn(w, h, |x, y| {
            let x = if self.flip_x { w - 1 - x } else { x };
            let y = if self.flip_y { h - 1 - y } else { y };
            let (sx, sy) = self.size((x, y));
            *source.get_pixel(sx, sy)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::Transform::*;
    use super::*;

    #[test]
    fn composed_transforms_match_sequential_pixel_operations() {
        let src = Arc::new(RgbaImage::from_fn(3, 2, |x, y| {
            image::Rgba([x as u8, y as u8, 0, (x + 3 * y) as u8])
        }));
        let mut expected = (*src).clone();
        let mut orientation = Orientation::default();
        for op in [
            RotateRight,
            FlipHorizontal,
            RotateLeft,
            FlipVertical,
            RotateLeft,
            RotateLeft,
            RotateLeft,
            RotateLeft,
        ] {
            orientation.apply(op);
            expected = match op {
                RotateLeft => image::imageops::rotate270(&expected),
                RotateRight => image::imageops::rotate90(&expected),
                FlipHorizontal => image::imageops::flip_horizontal(&expected),
                FlipVertical => image::imageops::flip_vertical(&expected),
            };
            assert_eq!(*orientation.pixels(src.clone()), expected);
        }
        assert!(Arc::ptr_eq(&orientation.pixels(src.clone()), &src));
    }
}
