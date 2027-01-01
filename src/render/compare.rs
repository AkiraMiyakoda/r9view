// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Pixel comparison against an unmodified screenshot.
use image::RgbImage;

use crate::Result;

#[derive(Debug, PartialEq)]
pub struct Difference {
    pub x: u32,
    pub y: u32,
    pub expected: [u8; 3],
    pub actual: [u8; 3],
}

#[derive(Debug, Default)]
pub struct Report {
    pub compared: u64,
    pub mismatches: u64,
    pub first: Option<Difference>,
}

pub fn compare(src: &RgbImage, shot: &RgbImage, x: u32, y: u32) -> Result<Report> {
    if x.checked_add(src.width()).is_none_or(|v| v > shot.width())
        || y.checked_add(src.height()).is_none_or(|v| v > shot.height())
    {
        return Err(format!(
            "out of bounds: {:?} at ({x},{y}) in {:?}, compared=0",
            src.dimensions(),
            shot.dimensions()
        )
        .into());
    }
    let mut r = Report::default();
    for (i, j, expected) in src.enumerate_pixels() {
        let actual = shot.get_pixel(x + i, y + j);
        r.compared += 1;
        if actual != expected {
            r.mismatches += 1;
            r.first.get_or_insert(Difference {
                x: i,
                y: j,
                expected: expected.0,
                actual: actual.0,
            });
        }
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact() {
        let shot = RgbImage::new(4, 3);
        let r = compare(&RgbImage::new(2, 2), &shot, 2, 1).unwrap();
        assert_eq!((r.compared, r.mismatches, r.first), (4, 0, None));
    }

    #[test]
    fn one_pixel() {
        let mut shot = RgbImage::new(4, 3);
        shot.put_pixel(2, 1, image::Rgb([1, 2, 3]));
        let r = compare(&RgbImage::new(2, 2), &shot, 1, 1).unwrap();
        assert_eq!((r.compared, r.mismatches), (4, 1));
        assert_eq!(
            r.first,
            Some(Difference {
                x: 1,
                y: 0,
                expected: [0; 3],
                actual: [1, 2, 3]
            })
        );
    }

    #[test]
    fn bounds() {
        let a = RgbImage::new(2, 2);
        for (x, y) in [(1, 0), (0, 1), (u32::MAX, 0)] {
            assert!(compare(&a, &a, x, y).is_err());
        }
    }
}
