// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! The edit is committed immediately. Only the presentation interpolates.
use std::collections::VecDeque;
use std::f32::consts::FRAC_PI_2;
use std::f32::consts::PI;
use std::time::Instant;

use super::Orientation;
use super::Renderer;
use super::Transform;
use super::ViewMode;

type Size = (u32, u32);

#[derive(Default)]
pub(super) struct Motion {
    steps: VecDeque<Step>,
    last: Option<Instant>,
    progress: f32,
}

struct Step {
    op: Transform,
    orientation: Orientation,
    from: [f32; 4],
    to: [f32; 4],
    content: Size,
    mode: ViewMode,
}

impl Renderer {
    fn image_rect(&self, content: Size, mode: ViewMode) -> [f32; 4] {
        let size = mode.size(content, self.dimensions);
        let [x, y] = self.scroll.origin(content, size);
        let (w, h) = (size.0 as f32, size.1 as f32);
        [x as f32 + w * 0.5, y as f32 + h * 0.5, w, h]
    }

    pub fn animate_transform(&mut self, op: Transform, content: Size, scale: f64, mode: ViewMode) {
        self.prepare_scrollbars(content, scale, mode);
        let mut from = self.image_rect(content, mode);
        let mut motion = std::mem::take(&mut self.motion);
        self.transform(op);
        if crate::config::get().view.transform_ms == 0 || content.0 == 0 || content.1 == 0 {
            return;
        }
        self.prepare_scrollbars(content, scale, mode);
        // Both rectangles use the axes of the completed edit.
        if matches!(op, Transform::RotateLeft | Transform::RotateRight) {
            from.swap(2, 3);
        }

        // Bound the backlog even for synthetic input bursts.
        if motion.steps.len() == 4 {
            motion = Motion::default();
        }
        motion.steps.push_back(Step {
            op,
            orientation: self.orientation,
            from,
            to: self.image_rect(content, mode),
            content,
            mode,
        });
        self.motion = motion;
    }

    pub fn advance_transform(&mut self, now: Instant) -> bool {
        let motion = &mut self.motion;
        if motion.steps.is_empty() {
            return false;
        }
        let last = motion.last.replace(now).unwrap_or(now);
        let elapsed = now.saturating_duration_since(last).as_secs_f32();
        let ms = crate::config::get().view.transform_ms as f32;
        // Play faster when more presses arrive during an edit.
        motion.progress += elapsed * 1000. * motion.steps.len() as f32 / ms;
        while motion.progress >= 1. {
            motion.steps.pop_front();
            if motion.steps.is_empty() {
                self.motion = Motion::default();
                return false;
            }
            motion.progress -= 1.;
        }
        true
    }
}

impl Motion {
    pub(super) fn cancel_if_changed(&mut self, content: Size, mode: ViewMode) {
        if self
            .steps
            .front()
            .is_some_and(|s| s.content != content || s.mode != mode)
        {
            *self = Self::default();
        }
    }

    pub(super) fn uniforms(&self) -> Option<(Orientation, i32, [f32; 4], [f32; 4])> {
        let step = self.steps.front()?;
        let t = self.progress;
        let eased = t * t * (3. - 2. * t);
        let mut rect: [f32; 4] = std::array::from_fn(|i| step.from[i] + (step.to[i] - step.from[i]) * eased);
        let (kind, projection) = match step.op {
            Transform::RotateLeft | Transform::RotateRight => {
                let sign = if step.op == Transform::RotateRight { 1. } else { -1. };
                let (sin, cos) = (sign * FRAC_PI_2 * (1. - eased)).sin_cos();
                if step.mode.is_fit() {
                    // Fit the rotated bounding box, including the moving corners.
                    let width = cos.abs() * rect[2] + sin.abs() * rect[3];
                    let height = sin.abs() * rect[2] + cos.abs() * rect[3];
                    let fit = (step.content.0 as f32 / width)
                        .min(step.content.1 as f32 / height)
                        .min(1.);
                    rect[2] *= fit;
                    rect[3] *= fit;
                }
                (1, [cos, sin, 0., 0.])
            }
            Transform::FlipHorizontal | Transform::FlipVertical => {
                let kind = if step.op == Transform::FlipHorizontal { 2 } else { 3 };
                let (sin, cos) = (PI * (1. - t)).sin_cos();
                let depth = 0.4 * sin / rect[2].max(rect[3]);
                (kind, [cos, depth, 0., 0.])
            }
        };
        Some((step.orientation, kind, rect, projection))
    }
}
