// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use gif::Repeat;
use image::AnimationDecoder;
use image::Delay;
use image::Frame;
use image::ImageDecoder;
use image::RgbaImage;
use image::codecs::gif::GifDecoder;

use super::input::Input;
use crate::Result;

pub struct Media {
    pub first: Arc<RgbaImage>,
    pub animation: Option<(Playback, Animation)>,
}

pub(crate) type Bytes = Arc<[u8]>;
pub(crate) type Stream = Box<dyn Iterator<Item = Result<Frame>>>;
type Open = fn(Input) -> Result<Stream>;

fn cache_limit() -> usize {
    crate::config::get().memory.animation_cache_mib * crate::config::MIB
}

// The cache, decoder notifications and playback clock share the same pixels.
#[derive(Clone)]
pub struct TimedFrame {
    pixels: Arc<RgbaImage>,
    delay: Duration,
}

impl From<Frame> for TimedFrame {
    fn from(frame: Frame) -> Self {
        Self {
            delay: delay(&frame),
            pixels: Arc::new(frame.into_buffer()),
        }
    }
}

#[derive(Default)]
struct Cache {
    frames: Vec<TimedFrame>,
    bytes: usize,
}

impl Cache {
    fn start(plays: u32, count: Option<usize>, frame_bytes: usize) -> Option<Self> {
        // Division avoids overflow even for untrusted frame counts.
        let budget = cache_limit();
        if plays == 1 || budget == 0 || count.is_some_and(|n| n > budget / frame_bytes.max(1)) {
            return None;
        }

        Some(Self::default())
    }

    fn remember(cache: &mut Option<Self>, frame: &TimedFrame) {
        let Some(entry) = cache else { return };
        let size = frame.pixels.as_raw().len();
        if size > cache_limit() - entry.bytes {
            // Never retain a partial loop or try to fill it again on later passes.
            *cache = None;
            return;
        }
        entry.bytes += size;
        entry.frames.push(frame.clone());
    }
}

enum Source {
    Decode {
        input: Input,
        count: Option<usize>,
        open: Open,
        frames: Option<Stream>,
        cache: Option<Cache>,
    },
    Cached {
        cache: Arc<Cache>,
        index: usize,
    },
}

pub struct Animation {
    source: Source,
    total_plays: u32,
    finished: bool,
    plays: u32, // 0 = infinite, otherwise includes the current pass
}

pub(crate) fn max_frame_pixels() -> u64 {
    (crate::config::get().memory.max_frame_mib * crate::config::MIB / 4) as u64
}

// RGBA8 after conversion or compositing, including pixels outside a delta frame.
pub(crate) fn check_frame_size(w: u32, h: u32) -> Result<()> {
    if w == 0 || h == 0 {
        return Err("invalid frame dimensions".into());
    }

    if u64::from(w) * u64::from(h) > max_frame_pixels() {
        return Err(format!(
            "RGBA8 frame {w}x{h} exceeds {} MiB",
            crate::config::get().memory.max_frame_mib
        )
        .into());
    }
    Ok(())
}

// The UI clock owns at most one ready frame and never invokes a decoder.
#[derive(Clone)]
pub struct Playback {
    next: Option<TimedFrame>,
    remaining: Duration,
    deadline: Option<Instant>,
    paused: bool,
    finished: bool,
}

fn frames(input: Input) -> Result<Stream> {
    let mut decoder = GifDecoder::new(input.reader())?;
    decoder.set_limits(image::Limits::default())?;
    Ok(Box::new(decoder.into_frames().map(|f| Ok(f?))))
}

/// Convert a rational number of seconds at the playback clock's nanosecond
/// precision. Keep zero reserved for the unspecified-delay fallback below.
pub(crate) fn frame_delay(numerator: u64, denominator: u64) -> Result<Delay> {
    if denominator == 0 {
        return Err("invalid animation timescale".into());
    }

    if numerator == 0 {
        return Ok(Delay::from_numer_denom_ms(0, 1));
    }
    let scale = u128::from(denominator);
    let nanos = (u128::from(numerator) * 1_000_000_000 + scale / 2) / scale;
    let nanos = nanos.clamp(1, u128::from(u32::MAX) * 1_000_000);
    // Avoid searching for a bounded fraction for ordinary frame intervals.
    if let Ok(ns) = u32::try_from(nanos) {
        return Ok(Delay::from_numer_denom_ms(ns, 1_000_000));
    }
    Ok(Delay::from_saturating_duration(Duration::from_nanos(nanos as u64)))
}

fn delay(frame: &Frame) -> Duration {
    let (ms, den) = frame.delay().numer_denom_ms();
    if ms == 0 {
        Duration::from_millis(100)
    } else {
        Duration::from_secs_f64(f64::from(ms) / f64::from(den) / 1000.)
    }
}

impl Media {
    pub(crate) fn still(first: RgbaImage) -> Self {
        Self {
            first: Arc::new(first),
            animation: None,
        }
    }

    pub fn gif(bytes: Bytes) -> Result<Self> {
        Self::gif_input(Input::Memory(bytes))
    }

    pub(crate) fn gif_input(input: Input) -> Result<Self> {
        let header = gif::DecodeOptions::new().read_info(input.reader())?;
        check_frame_size(header.width().into(), header.height().into())?;
        let plays = match header.repeat() {
            Repeat::Finite(0) => {
                let first = frames(input)?.next().transpose()?.ok_or("empty GIF")?;
                return Ok(Self::still(first.into_buffer()));
            }
            Repeat::Finite(n) => u32::from(n) + 1,
            Repeat::Infinite => 0,
        };
        Self::stream(input.clone(), plays, frames(input)?, frames)
    }

    pub(crate) fn stream(input: Input, plays: u32, mut frames: Stream, open: Open) -> Result<Self> {
        #[cfg(test)]
        if trace::SINK.with_borrow(Option::is_some) {
            trace::record("stream");
            let guard = trace::Guard;
            frames = Box::new(frames.inspect(move |_| {
                let _ = &guard;
                trace::record("frame");
            }));
        }

        // Counted codec iterators expose an exact length. Never drain an
        // unknown-length stream to find out how much memory a loop needs.
        let (lower, upper) = frames.size_hint();
        let count = upper.filter(|&n| n == lower);
        let first = TimedFrame::from(frames.next().transpose()?.ok_or("empty animation")?);
        input.check()?;
        let animation = frames.next().transpose()?.map(|second| {
            let second = TimedFrame::from(second);
            let mut cache = Cache::start(plays, count, first.pixels.as_raw().len());
            Cache::remember(&mut cache, &first);
            Cache::remember(&mut cache, &second);
            let source = Source::Decode {
                input,
                count,
                open,
                frames: Some(frames),
                cache,
            };
            (
                Playback::new(first.delay, second),
                Animation {
                    source,
                    plays,
                    total_plays: plays,
                    finished: false,
                },
            )
        });
        Ok(Self {
            first: first.pixels,
            animation,
        })
    }
}

// Only immutable data crosses threads. A live codec stays on its worker.
pub(super) struct Replay {
    playback: Playback,
    plays: u32,
    source: Restart,
}

enum Restart {
    // Do not pin descriptors in history. Revalidate the file on return.
    Decode(Option<Bytes>, Open, Option<usize>),
    Complete(Arc<Cache>),
}

impl Replay {
    pub(super) fn new((playback, animation): &(Playback, Animation)) -> Self {
        let source = match &animation.source {
            Source::Decode { input, open, count, .. } => {
                let encoded = match input {
                    Input::Memory(bytes) => Some(bytes.clone()),
                    Input::File { .. } => None,
                };
                Restart::Decode(encoded, *open, *count)
            }
            Source::Cached { cache, .. } => Restart::Complete(cache.clone()),
        };
        Self {
            playback: playback.clone(),
            plays: animation.plays,
            source,
        }
    }

    pub(super) fn restart(
        self, first: &Arc<RgbaImage>, reopen: impl FnOnce() -> Option<Input>,
    ) -> Option<(Playback, Animation)> {
        let source = match self.source {
            Restart::Complete(cache) => Source::Cached { cache, index: 2 },
            Restart::Decode(encoded, open, count) => {
                let input = match encoded {
                    Some(bytes) => Input::Memory(bytes),
                    None => reopen()?,
                };
                let mut cache = Cache::start(self.plays, count, first.as_raw().len());
                Cache::remember(
                    &mut cache,
                    &TimedFrame {
                        pixels: first.clone(),
                        delay: self.playback.remaining,
                    },
                );
                if let Some(next) = &self.playback.next {
                    Cache::remember(&mut cache, next);
                }
                Source::Decode {
                    input,
                    count,
                    open,
                    frames: None,
                    cache,
                }
            }
        };
        Some((
            self.playback,
            Animation {
                source,
                total_plays: self.plays,
                finished: false,
                plays: self.plays,
            },
        ))
    }

    pub(super) fn shares_encoded_input(&self) -> bool {
        matches!(self.source, Restart::Decode(Some(_), ..))
    }

    pub(super) fn bytes(&self, first: &RgbaImage) -> usize {
        match &self.source {
            Restart::Decode(bytes, _, _) => first
                .as_raw()
                .len()
                .saturating_add(bytes.as_ref().map_or(0, |v| v.len()))
                .saturating_add(self.playback.next.as_ref().map_or(0, |f| f.pixels.as_raw().len())),
            Restart::Complete(cache) => cache.bytes,
        }
    }

    pub(super) fn complete(&mut self, animation: &Animation) {
        if let Source::Cached { cache, .. } = &animation.source {
            self.source = Restart::Complete(cache.clone());
        }
    }
}

impl Animation {
    pub(super) fn is_cached(&self) -> bool {
        matches!(self.source, Source::Cached { .. })
    }

    fn check_input(&self) -> Result<()> {
        if let Source::Decode { input, .. } = &self.source {
            input.check()?;
        }

        Ok(())
    }

    pub(super) fn replay(&mut self) -> Result<TimedFrame> {
        self.check_input()?;
        if !self.finished {
            return Err("playback has not finished".into());
        }

        self.finished = false;
        self.plays = self.total_plays;
        let first = self.first_frame()?;
        self.check_input()?;
        Ok(first)
    }

    fn first_frame(&mut self) -> Result<TimedFrame> {
        Ok(match &mut self.source {
            Source::Cached { cache, index } => {
                *index = 1;
                cache.frames[0].clone()
            }
            Source::Decode {
                input, open, frames, ..
            } => {
                let stream = frames.insert(open(input.clone())?);
                TimedFrame::from(stream.next().transpose()?.ok_or("missing animation frame")?)
            }
        })
    }

    pub fn read_next(&mut self) -> Result<Option<TimedFrame>> {
        if self.finished {
            return Ok(None);
        }

        self.check_input()?;
        let result = self.advance();
        self.check_input()?;
        result
    }

    fn advance(&mut self) -> Result<Option<TimedFrame>> {
        match &mut self.source {
            Source::Decode {
                frames,
                cache,
                input,
                open,
                ..
            } => {
                // A restored image already has its first two frames. Reopen
                // the codec only if playback actually advances beyond them.
                if frames.is_none() {
                    let mut stream = open(input.clone())?;
                    for _ in 0..2 {
                        stream.next().transpose()?.ok_or("missing animation frame")?;
                    }
                    *frames = Some(stream);
                }

                if let Some(frame) = frames.as_mut().unwrap().next() {
                    let frame = TimedFrame::from(frame?);
                    Cache::remember(cache, &frame);
                    return Ok(Some(frame));
                }

                // Release codec buffers before opening the next pass.
                *frames = None;
                input.check()?;
            }
            Source::Cached { cache, index } => {
                if let Some(frame) = cache.frames.get(*index) {
                    *index += 1;
                    return Ok(Some(frame.clone()));
                }
            }
        }

        if self.plays == 1 {
            self.finished = true;
            return Ok(None);
        }
        self.plays = self.plays.saturating_sub(1);
        if let Source::Decode { cache, .. } = &mut self.source
            && let Some(cache) = cache.take()
        {
            // A completed loop no longer needs the codec or open file.
            self.source = Source::Cached {
                cache: Arc::new(cache),
                index: 0,
            };
        }

        self.first_frame().map(Some)
    }
}

impl Playback {
    fn new(first_delay: Duration, second: TimedFrame) -> Self {
        Self {
            next: Some(second),
            remaining: first_delay,
            deadline: None,
            paused: !crate::config::get().view.autoplay,
            finished: false,
        }
    }

    pub fn supply(&mut self, frame: TimedFrame) {
        debug_assert!(self.next.is_none());
        self.next = Some(frame);
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.deadline.filter(|_| self.next.is_some())
    }

    pub fn start(&mut self, now: Instant) {
        if !self.finished && !self.paused && self.deadline.is_none() {
            self.deadline = Some(now + self.remaining);
        }
    }

    pub fn finish(&mut self) {
        self.finished = true;
        self.deadline = None;
    }

    /// A completed animation needs its first frame from the worker.
    pub fn request_replay(&mut self, now: Instant) -> bool {
        if !self.finished {
            return false;
        }

        self.finished = false;
        self.paused = false;
        self.deadline = Some(now);
        true
    }

    pub fn toggle_pause(&mut self, now: Instant) {
        self.paused = !self.paused;
        if self.paused {
            if let Some(t) = self.deadline.take() {
                self.remaining = t.saturating_duration_since(now);
            }
        } else {
            self.start(now);
        }
    }

    pub fn advance(&mut self, now: Instant) -> Option<Arc<RgbaImage>> {
        let due = self.deadline.filter(|t| now >= *t)?;
        let current = self.next.take()?;
        let duration = current.delay;
        // Preserve ordinary jitter, but don't burst through late frames.
        self.deadline = Some(if due + duration <= now {
            now + duration
        } else {
            due + duration
        });
        Some(current.pixels)
    }
}

#[cfg(test)]
mod tests {
    use gif::DisposalMethod::*;
    use gif::Encoder;

    use super::*;

    #[test]
    fn fractional_frame_intervals_reach_playback() -> Result<()> {
        for (ticks, scale, expected_ns) in [
            (0, 1000, 100_000_000),
            (1, 2500, 400_000),
            (7, 5000, 1_400_000),
            (1, 60, 16_666_667),
            (1001, 60000, 16_683_333),
            (1, u64::MAX, 1),
            (u64::MAX, 1, u64::from(u32::MAX) * 1_000_000),
        ] {
            let frame = Frame::from_parts(RgbaImage::new(1, 1), 0, 0, frame_delay(ticks, scale)?);
            let timed = TimedFrame::from(frame);
            let mut playback = Playback::new(timed.delay, timed);
            let start = Instant::now();
            playback.start(start);
            assert_eq!(playback.deadline(), Some(start + Duration::from_nanos(expected_ns)));
        }
        assert!(frame_delay(1, 0).is_err());
        Ok(())
    }

    fn sample(repeat: Option<Repeat>, count: usize) -> Media {
        let mut data = Vec::new();
        let mut enc = Encoder::new(&mut data, 3, 1, &[0, 0, 0, 255, 0, 0, 0, 255, 0]).unwrap();
        if let Some(r) = repeat {
            enc.set_repeat(r).unwrap();
        }

        for (left, indices, dispose, delay) in [
            (0, vec![1, 1, 1], Keep, 3),
            (0, vec![2, 0], Previous, 7),
            (1, vec![2], Background, 0),
            (2, vec![2], Keep, 5),
        ]
        .into_iter()
        .take(count)
        {
            enc.write_frame(&gif::Frame {
                left,
                width: indices.len() as u16,
                height: 1,
                transparent: Some(0),
                delay,
                dispose,
                buffer: indices.into(),
                ..Default::default()
            })
            .unwrap();
        }
        enc.into_inner().unwrap();
        Media::gif(data.into()).unwrap()
    }

    #[test]
    fn disposal_and_timing() {
        let red = [255, 0, 0, 255];
        let green = [0, 255, 0, 255];
        let (mut p, mut src) = sample(Some(Repeat::Finite(1)), 4).animation.unwrap();
        let start = Instant::now();
        p.start(start);
        for (ms, pixels) in [
            (30, [green, red, red]),
            (100, [red, green, red]),
            (200, [red, [0; 4], green]),
        ] {
            let t = start + Duration::from_millis(ms);
            assert_eq!(p.deadline(), Some(t));
            assert!(p.advance(t - Duration::from_millis(1)).is_none());
            let img = p.advance(t).unwrap();
            if let Some(f) = src.read_next().unwrap() {
                p.supply(f);
            }
            assert_eq!(img.as_raw(), &pixels.concat());
        }

        assert!(p.deadline().is_some());
    }

    #[test]
    fn repeat_counts() {
        for (repeat, count) in [
            (Some(Repeat::Finite(1)), 4),
            (Some(Repeat::Finite(2)), 6),
            (Some(Repeat::Infinite), 20),
        ] {
            let (mut p, mut src) = sample(repeat, 2).animation.unwrap();
            p.start(Instant::now());
            for i in 1..count {
                let frame = p.advance(p.deadline().unwrap()).unwrap();
                if let Some(f) = src.read_next().unwrap() {
                    p.supply(f);
                }
                assert_eq!(frame[(0, 0)][0], if i % 2 == 0 { 255 } else { 0 });
            }
            assert_eq!(p.deadline().is_none(), repeat != Some(Repeat::Infinite));
        }
    }

    #[test]
    fn pause_preserves_remaining_time() {
        let mut p = sample(Some(Repeat::Infinite), 2).animation.unwrap().0;
        let t = Instant::now();
        p.start(t);
        p.toggle_pause(t + Duration::from_millis(10));
        assert_eq!(p.deadline(), None);
        let later = t + Duration::from_secs(3);
        assert!(p.advance(later).is_none());
        p.toggle_pause(later);
        assert_eq!(p.deadline(), Some(later + Duration::from_millis(20)));
    }

    #[test]
    fn only_one_frame_ahead() {
        use std::cell::Cell;
        use std::rc::Rc;
        let calls = Rc::new(Cell::new(0));
        let count = calls.clone();
        let stream = (0..10).map(move |_| {
            count.set(count.get() + 1);
            Ok(Frame::new(RgbaImage::new(1, 1)))
        });
        let media = Media::stream(Input::Memory(Arc::from([])), 1, Box::new(stream), |_| unreachable!()).unwrap();
        assert_eq!(calls.get(), 2);
        let (_, mut animation) = media.animation.unwrap();
        animation.read_next().unwrap();
        assert_eq!(calls.get(), 3);
        assert!(matches!(animation.source, Source::Decode { cache: None, .. }));
    }

    #[test]
    fn known_counts_skip_unaffordable_loops_before_collecting_frames() -> Result<()> {
        let bytes = 1024 * 1024 * 4;
        assert!(Cache::start(2, Some(128), bytes).is_some());
        assert!(Cache::start(2, Some(129), bytes).is_none());
        assert!(Cache::start(0, Some(usize::MAX), bytes).is_none());
        assert!(Cache::start(1, Some(2), bytes).is_none());
        assert!(Cache::start(0, None, bytes).is_some());

        for ext in ["apng", "webp", "avifs"] {
            let media = crate::load_media(format!("tests/fixtures/decode/cycle.{ext}"))?;
            let (_, animation) = media.animation.unwrap();
            assert!(matches!(animation.source, Source::Decode { count: Some(3), .. }));
        }

        Ok(())
    }

    #[test]
    fn file_backed_loops_survive_path_changes_without_cached_frames() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for ext in ["gif", "apng", "webp", "avifs", "jxl"] {
            let path = dir.path().join("source.bin");
            let moved = dir.path().join("moved");
            std::fs::copy(format!("tests/fixtures/decode/cycle.{ext}"), &path)?;
            let media = crate::load_media(&path)?;
            assert_eq!(
                Replay::new(media.animation.as_ref().unwrap()).bytes(&media.first),
                48 * 32 * 4 * 2
            );
            let (_, mut animation) = media.animation.unwrap();
            let Source::Decode {
                input: Input::File { .. },
                cache,
                ..
            } = &mut animation.source
            else {
                panic!("expected file input for {ext}");
            };
            *cache = None;
            std::fs::rename(&path, &moved)?;
            std::fs::write(&path, b"different file")?;
            let third = animation.read_next()?.unwrap();
            std::fs::remove_file(moved)?;
            let first = animation.read_next()?.unwrap();
            assert_eq!(first.pixels, media.first, "{ext}");
            assert!(!Arc::ptr_eq(&first.pixels, &media.first));
            assert_ne!(third.pixels, first.pixels);
            assert!(animation.read_next()?.is_some());
            assert_eq!(animation.read_next()?.unwrap().pixels, third.pixels);
            if animation.total_plays == 2 {
                assert!(animation.read_next()?.is_none());
                assert!(animation.read_next()?.is_none());
                assert_eq!(animation.replay()?.pixels, media.first);
                for _ in 1..6 {
                    assert!(animation.read_next()?.is_some());
                }

                assert!(animation.read_next()?.is_none());
            }
        }

        Ok(())
    }

    #[test]
    fn history_does_not_pin_files_and_cached_replay_needs_no_reader() -> Result<()> {
        let media = crate::load_media("tests/fixtures/decode/cycle.gif")?;
        let mut replay = Replay::new(media.animation.as_ref().unwrap());
        let (_, mut animation) = media.animation.unwrap();
        let Source::Decode {
            input: Input::File { file, .. },
            ..
        } = &animation.source
        else {
            panic!()
        };
        let handle = Arc::downgrade(file);
        let frame_bytes = media.first.as_raw().len();
        assert_eq!(replay.bytes(&media.first), 2 * frame_bytes);
        animation.read_next()?;
        animation.read_next()?;
        assert!(handle.upgrade().is_none());
        replay.complete(&animation);
        assert_eq!(replay.bytes(&media.first), 3 * frame_bytes);
        let (_, mut restored) = replay.restart(&media.first, || unreachable!()).unwrap();
        for _ in 2..6 {
            assert!(restored.read_next()?.is_some());
        }

        assert!(restored.read_next()?.is_none());
        assert!(Arc::ptr_eq(&restored.replay()?.pixels, &media.first));
        Ok(())
    }

    #[test]
    fn cache_budget_includes_first_and_second_and_releases_on_overflow() {
        // Account for 128 full canvases without allocating half a GiB in the test.
        let frame = TimedFrame::from(Frame::new(RgbaImage::new(1024, 1024)));
        let mut cache = Some(Cache::default());
        for _ in 0..128 {
            Cache::remember(&mut cache, &frame);
        }
        assert_eq!(cache.as_ref().unwrap().bytes, 512 * 1024 * 1024);
        Cache::remember(&mut cache, &frame);
        assert!(cache.is_none());
        assert_eq!(Arc::strong_count(&frame.pixels), 1);
    }

    #[test]
    fn history_restarts_partial_and_completed_loops() -> Result<()> {
        let media = sample(Some(Repeat::Finite(1)), 4);
        let mut replay = Replay::new(media.animation.as_ref().unwrap());
        let partial = Replay::new(media.animation.as_ref().unwrap());
        let (playback, mut original) = media.animation.unwrap();
        let third = original.read_next()?.unwrap();
        let fourth = original.read_next()?.unwrap();
        let (clock, mut resumed) = partial.restart(&media.first, || unreachable!()).unwrap();
        assert!(clock.deadline().is_none());
        assert!(Arc::ptr_eq(&clock.next.unwrap().pixels, &playback.next.unwrap().pixels));
        let three = resumed.read_next()?.unwrap();
        assert_eq!(three.pixels, third.pixels);
        assert_eq!(resumed.read_next()?.unwrap().pixels, fourth.pixels);
        assert!(Arc::ptr_eq(&resumed.read_next()?.unwrap().pixels, &media.first));
        replay.complete(&resumed);
        assert_eq!(replay.bytes(&media.first), 4 * 3 * 4);
        let (_, mut restored) = replay.restart(&media.first, || unreachable!()).unwrap();
        assert!(Arc::ptr_eq(&restored.read_next()?.unwrap().pixels, &three.pixels));
        for _ in 0..5 {
            assert!(restored.read_next()?.is_some());
        }
        assert!(restored.read_next()?.is_none());
        Ok(())
    }

    #[test]
    fn cached_loop_shares_pixels_and_delays() -> Result<()> {
        let media = sample(Some(Repeat::Infinite), 4);
        let (playback, mut src) = media.animation.unwrap();
        let Source::Decode { cache: Some(cache), .. } = &src.source else {
            panic!()
        };
        assert_eq!(cache.bytes, 2 * 3 * 4);
        let third = src.read_next()?.unwrap();
        let fourth = src.read_next()?.unwrap();
        let expected = [media.first, playback.next.unwrap().pixels, third.pixels, fourth.pixels];
        for _ in 0..2 {
            for (pixels, ms) in expected.iter().zip([30, 70, 100, 50]) {
                let frame = src.read_next()?.unwrap();
                assert!(Arc::ptr_eq(pixels, &frame.pixels));
                assert_eq!(frame.delay, Duration::from_millis(ms));
            }
        }
        assert!(matches!(src.source, Source::Cached { .. }));
        Ok(())
    }

    #[test]
    fn overflow_keeps_streaming_without_rebuilding_cache() -> Result<()> {
        let media = sample(Some(Repeat::Finite(1)), 4);
        let (_, mut src) = media.animation.unwrap();
        let Source::Decode { cache: Some(cache), .. } = &mut src.source else {
            panic!()
        };
        // Simulate only enough space for one more 3x1 RGBA frame.
        cache.bytes = cache_limit() - 12;
        for ms in [100, 50, 30, 70, 100, 50] {
            let frame = src.read_next()?.unwrap();
            assert_eq!(frame.delay, Duration::from_millis(ms));
            if ms == 30 {
                assert_eq!(*frame.pixels, *media.first);
                assert!(!Arc::ptr_eq(&frame.pixels, &media.first));
            }
        }
        assert!(src.read_next()?.is_none());
        assert!(matches!(src.source, Source::Decode { cache: None, .. }));
        Ok(())
    }

    #[test]
    fn rgba_frame_limit() {
        assert!(check_frame_size(16384, 8192).is_ok());
        assert!(check_frame_size(16384, 8193).is_err());
        assert!(check_frame_size(u32::MAX, u32::MAX).is_err());
        assert!(check_frame_size(0, 1).is_err());
    }

    #[test]
    fn long_gif_uses_canvas_size_per_frame() -> Result<()> {
        // 129 small patches on a 4 MiB canvas would total 516 MiB per pass.
        let mut data = Vec::new();
        let mut enc = Encoder::new(&mut data, 1024, 1024, &[0, 0, 0, 255, 255, 255])?;
        enc.set_repeat(Repeat::Infinite)?;
        for i in 0..129 {
            enc.write_frame(&gif::Frame {
                width: 1,
                height: 1,
                buffer: vec![i % 2].into(),
                ..Default::default()
            })?;
        }
        enc.into_inner()?;
        let media = Media::gif(data.clone().into())?;
        let (mut playback, mut stream) = media.animation.unwrap();
        playback.start(Instant::now());
        assert_eq!(playback.advance(playback.deadline().unwrap()).unwrap()[(0, 0)][0], 255);
        assert_eq!(stream.read_next()?.unwrap().pixels.dimensions(), (1024, 1024));

        // Keep the patches tiny but make the logical screen exceed the limit.
        data[6..8].copy_from_slice(&16384u16.to_le_bytes());
        data[8..10].copy_from_slice(&8193u16.to_le_bytes());
        assert!(matches!(Media::gif(data.into()), Err(e) if e.to_string().contains("512 MiB")));
        Ok(())
    }

    #[test]
    fn single_and_invalid() {
        assert!(sample(None, 4).animation.is_none());
        assert!(sample(Some(Repeat::Infinite), 1).animation.is_none());
        assert!(Media::gif(Arc::from(&b"GIF89a"[..])).is_err());
    }
}

#[cfg(test)]
pub(crate) mod trace {
    use std::cell::RefCell;
    use std::thread;
    type Sink = std::sync::mpsc::Sender<(&'static str, thread::ThreadId)>;
    thread_local! {
        pub static SINK:RefCell<Option<Sink>>=const{RefCell::new(None)};
    }

    pub fn record(event: &'static str) {
        SINK.with_borrow(|sink| {
            if let Some(tx) = sink {
                let _ = tx.send((event, thread::current().id()));
            }
        });
    }

    pub struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            record("drop");
            SINK.set(None);
        }
    }
}
