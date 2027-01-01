// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::time::Duration;
use std::time::Instant;

const FADE: Duration = Duration::from_millis(250);
const LIFETIME: Duration = Duration::from_secs(5);

pub(super) struct Toast {
    pub text: String,
    start: Option<Instant>,
    closing: Option<(Instant, f32)>,
}

impl Toast {
    pub fn new(text: String) -> Self {
        Self {
            text: text.replace(char::is_control, " "),
            start: None,
            closing: None,
        }
    }

    pub fn dismiss(&mut self, now: Instant) {
        let alpha = self.opacity(now);
        if self.fade_out().is_some_and(|due| now < due) {
            self.closing = Some((now, alpha));
        }
    }

    pub fn fade_out(&self) -> Option<Instant> {
        Some(self.closing.map_or(self.start? + LIFETIME - FADE, |(time, _)| time))
    }

    pub fn expired(&self, now: Instant) -> bool {
        self.fade_out().is_some_and(|time| now >= time + FADE)
    }

    // Start on the first drawable frame.
    pub fn opacity(&mut self, now: Instant) -> f32 {
        let start = *self.start.get_or_insert(now);
        let progress = |from| now.saturating_duration_since(from).min(FADE).as_secs_f32() / FADE.as_secs_f32();
        let (out, alpha) = self.closing.unwrap_or((start + LIFETIME - FADE, 1.));
        if now >= out {
            alpha * (1. - progress(out))
        } else {
            progress(start)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_fades() {
        let mut toast = Toast::new("error".into());
        let start = Instant::now();
        for (ms, alpha) in [(0, 0.), (125, 0.5), (250, 1.), (4750, 1.), (4875, 0.5), (5000, 0.)] {
            let now = start + Duration::from_millis(ms);
            assert_eq!(toast.opacity(now), alpha);
            assert_eq!(toast.expired(now), ms == 5000);
        }
    }

    #[test]
    fn dismiss_before_first_frame_does_not_flash() {
        let mut toast = Toast::new("error".into());
        let now = Instant::now();
        toast.dismiss(now);
        assert_eq!(toast.opacity(now + Duration::from_millis(125)), 0.);
        assert!(toast.expired(now + FADE));
    }

    #[test]
    fn dismiss_during_fade_in() {
        let mut toast = Toast::new("error".into());
        let start = Instant::now();
        toast.opacity(start);
        let close = start + Duration::from_millis(125);
        toast.dismiss(close);
        assert_eq!(toast.opacity(close), 0.5);
        toast.dismiss(close + Duration::from_millis(100));
        assert_eq!(toast.opacity(close + Duration::from_millis(125)), 0.25);
        assert!(toast.expired(close + FADE));
    }
}
