// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

pub fn origin((w, h): (u32, u32), (iw, ih): (u32, u32)) -> [i32; 2] {
    let axis = |a: u32, b: u32| (i64::from(a) - i64::from(b)).div_euclid(2) as i32;
    [axis(w, iw), axis(h, ih)]
}

#[derive(Clone, Copy)]
pub enum Direction {
    Previous,
    Next,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    Nearest,
    Bilinear,
    Area,
    CatmullRom,
    Mitchell,
    #[default]
    Lanczos3,
}

impl Filter {
    pub const ALL: [Self; 6] = [
        Self::Nearest,
        Self::Bilinear,
        Self::Area,
        Self::CatmullRom,
        Self::Mitchell,
        Self::Lanczos3,
    ];

    pub fn toggle(self) -> Self {
        let index = Self::ALL.iter().position(|&filter| filter == self).unwrap();
        Self::ALL[(index + 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scale {
    Up,
    Down,
}

impl Scale {
    /// Compare rounded pixel extents. A thin image may change on only one axis.
    pub fn between(image: (u32, u32), display: (u32, u32)) -> Option<Self> {
        if display == image {
            None
        } else if display.0 > image.0 || display.1 > image.1 {
            Some(Self::Up)
        } else {
            Some(Self::Down)
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ScaleFilters {
    pub upscale: Filter,
    pub downscale: Filter,
}

impl ScaleFilters {
    pub fn both(filter: Filter) -> Self {
        Self {
            upscale: filter,
            downscale: filter,
        }
    }

    pub fn get(self, scale: Scale) -> Filter {
        match scale {
            Scale::Up => self.upscale,
            Scale::Down => self.downscale,
        }
    }

    pub fn set(&mut self, scale: Scale, filter: Filter) {
        match scale {
            Scale::Up => self.upscale = filter,
            Scale::Down => self.downscale = filter,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub enum ViewMode {
    #[default]
    Fit,
    ShrinkOnly,
    Actual,
    Zoom(f64),
}

impl ViewMode {
    /// Shared by Ctrl+digit and the Zoom submenu.
    pub fn from_digit(digit: u8) -> Option<Self> {
        match digit {
            0 => Some(Self::Fit),
            1 => Some(Self::Actual),
            2..=9 => Some(Self::Zoom(f64::from(digit))),
            _ => None,
        }
    }

    pub fn is_fit(self) -> bool {
        matches!(self, Self::Fit | Self::ShrinkOnly)
    }

    pub fn factor(self, content: (u32, u32), image: (u32, u32)) -> f64 {
        match self {
            Self::Actual => 1.,
            Self::Zoom(factor) => factor,
            Self::ShrinkOnly => Self::Fit.factor(content, image).min(1.),
            Self::Fit => (content.0 as f64 / image.0 as f64).min(content.1 as f64 / image.1 as f64),
        }
    }

    /// Snap a fractional Fit scale to the next 50% mark in the direction of travel.
    pub fn zoom_by(self, content: (u32, u32), image: (u32, u32), steps: i32) -> Self {
        let old = self.factor(content, image);
        if steps == 0 || old <= 0. {
            return self;
        }
        let units = old * 2.;
        let base = if steps > 0 { units.floor() } else { units.ceil() };
        let new = ((base + f64::from(steps)) / 2.).clamp(0.5, 64.);
        if (new - old) * f64::from(steps) <= 0. {
            return self;
        }

        if new == 1. { Self::Actual } else { Self::Zoom(new) }
    }

    /// Non-zero physical dimensions. Round the shorter scaled extent to the nearest pixel.
    pub fn size(self, (w, h): (u32, u32), image: (u32, u32)) -> (u32, u32) {
        if self == Self::Actual || (self == Self::ShrinkOnly && image.0 <= w && image.1 <= h) {
            return image;
        }

        if let Self::Zoom(factor) = self {
            let scale = |n: u32| (n as f64 * factor).round().clamp(1., i32::MAX as f64) as u32;
            return (scale(image.0), scale(image.1));
        }
        let (iw, ih) = (image.0 as u64, image.1 as u64);
        let (w, h) = (w as u64, h as u64);
        if w * ih <= h * iw {
            (w as u32, ((w * ih + iw / 2) / iw).max(1) as u32)
        } else {
            (((h * iw + ih / 2) / ih).max(1) as u32, h as u32)
        }
    }
}

impl std::fmt::Display for Filter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CatmullRom => f.write_str("Bicubic (Catmull-Rom)"),
            Self::Mitchell => f.write_str("Bicubic (Mitchell)"),
            _ => write!(f, "{self:?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ViewMode::*;
    use super::origin;

    #[test]
    fn filter_direction_uses_rendered_pixels() {
        use super::Filter;
        use super::Scale;
        use super::ScaleFilters;
        let image = (1, 100);
        assert_eq!(Scale::between(image, (1, 101)), Some(Scale::Up));
        assert_eq!(Scale::between(image, (1, 99)), Some(Scale::Down));
        assert_eq!(Scale::between(image, Zoom(1.001).size((800, 600), image)), None);
        let mut filters = ScaleFilters::default();
        filters.set(Scale::Up, Filter::Nearest);
        assert_eq!(filters.get(Scale::Down), Filter::Lanczos3);
        filters.set(Scale::Down, Filter::Area);
        assert_eq!(filters.get(Scale::Up), Filter::Nearest);
    }

    #[test]
    fn shrink_only_caps_fit_at_actual_size() {
        let image = (320, 200);
        assert_eq!(Fit.size((800, 600), image), (800, 500));
        assert_eq!(ShrinkOnly.size((800, 600), image), image);
        assert_eq!(ShrinkOnly.factor((800, 600), image), 1.);
        assert_eq!(ShrinkOnly.zoom_by((800, 600), image, 1), Zoom(1.5));
        for page in [(319, 480), (800, 100), (320, 200), (1, 1)] {
            assert_eq!(ShrinkOnly.size(page, image), Fit.size(page, image));
            assert_eq!(ShrinkOnly.factor(page, image), Fit.factor(page, image));
        }
    }

    #[test]
    fn manual_zoom_starts_from_fit_and_survives_resize() {
        let page = (500, 500);
        let image = (200, 200);
        let mode = Fit.zoom_by((421, 500), image, 1);
        assert_eq!(mode, Zoom(2.5));
        assert_eq!(mode.size(page, image), (500, 500));
        assert_eq!(mode.size((300, 200), image), (500, 500));
        assert_eq!(Fit.zoom_by(page, image, 1), Zoom(3.));
        assert_eq!(Fit.size((421, 500), image), (421, 421));
        assert_eq!(Fit.zoom_by((421, 500), image, -1), Zoom(2.));
        assert_eq!(Fit.zoom_by((80, 80), image, -1), Fit);
        assert_eq!(Fit.zoom_by((80, 80), image, 1), Zoom(0.5));
        assert_eq!(Fit.zoom_by(page, image, 0), Fit);
    }

    #[test]
    fn wheel_zoom_steps_through_exact_percentages() {
        let step = |mode: super::ViewMode, n| mode.zoom_by((800, 600), (640, 480), n);
        let mut mode = Zoom(3.);
        for expected in [Zoom(2.5), Zoom(2.), Zoom(1.5), Actual, Zoom(0.5), Zoom(0.5)] {
            mode = step(mode, -1);
            assert_eq!(mode, expected);
        }
        assert_eq!(step(mode, 1), Actual);
        assert_eq!(step(Actual, 4), Zoom(3.));
        assert_eq!(step(Actual, 200), Zoom(64.));
        assert_eq!(step(Actual, -200), Zoom(0.5));
    }

    #[test]
    fn centered() {
        assert_eq!(origin((800, 600), (512, 512)), [144, 44]);
    }

    #[test]
    fn odd() {
        assert_eq!(origin((801, 603), (512, 512)), [144, 45]);
    }

    #[test]
    fn crop() {
        assert_eq!(origin((509, 510), (512, 512)), [-2, -1]);
    }

    #[test]
    fn filter_cycle() {
        use super::Filter::*;
        let mut filter = super::Filter::default();
        assert_eq!(filter, Lanczos3);
        for expected in [Nearest, Bilinear, Area, CatmullRom, Mitchell, Lanczos3] {
            filter = filter.toggle();
            assert_eq!(filter, expected);
        }
    }

    #[test]
    fn fit() {
        assert_eq!(Fit.size((800, 600), (512, 512)), (600, 600));
        assert_eq!(Fit.size((801, 600), (4000, 2000)), (801, 401));
        assert_eq!(Fit.size((500, 401), (200, 400)), (201, 401));
        assert_eq!(Fit.size((1, 1), (9000, 1)), (1, 1));
        assert_eq!(Fit.size((512, 900), (512, 300)), (512, 300));
        assert_eq!(Actual.size((1, 1), (512, 512)), (512, 512));
    }
}
