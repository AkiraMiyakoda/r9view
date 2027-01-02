// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! One bounded speculative plan and a shared snapshot budget.
use std::collections::VecDeque;
use std::path::Path;
use std::path::PathBuf;

use r9view::config::PREFETCH_LIMIT;
use r9view::config::image_cache_limit;
use r9view::decoder::Decoded;
use r9view::decoder::Decoder;
use r9view::decoder::DecoderPool;
use r9view::decoder::PrefetchJob;
use r9view::decoder::RetiredDecoders;
use r9view::decoder::Snapshot;
use r9view::view::Direction;

use super::Folder;
use super::Source;

// Interleave both directions and stop before circling a directory twice.
fn targets(folder: &Folder, current: &Path, previous: usize, next: usize) -> Vec<PathBuf> {
    let mut result = Vec::new();
    let mut sides = [
        (Direction::Next, next, current.to_owned()),
        (Direction::Previous, previous, current.to_owned()),
    ];
    for _ in 0..previous.max(next).min(PREFETCH_LIMIT).min(folder.len()) {
        for (direction, remaining, path) in &mut sides {
            if *remaining == 0 {
                continue;
            }

            let Some(candidate) = folder
                .adjacent(path, *direction)
                .filter(|p| p != current && !result.contains(p))
            else {
                *remaining = 0;
                continue;
            };
            *path = candidate.clone();
            *remaining -= 1;
            result.push(candidate);
            if result.len() == PREFETCH_LIMIT {
                return result;
            }
        }

        if sides.iter().all(|(_, n, _)| *n == 0) {
            break;
        }
    }

    result
}

#[derive(Default)]
pub(super) struct Prefetch {
    pool: DecoderPool,
    targets: Vec<PathBuf>,
    // Indices in the current plan only. Never queue behind a running decode.
    pending: VecDeque<usize>,
    active: Option<(u64, PrefetchJob)>,
    deferred: Option<PrefetchJob>,
    cached: Vec<(PathBuf, Snapshot)>,
    history: VecDeque<(PathBuf, Snapshot)>,
}

impl Prefetch {
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let counts = r9view::config::get().prefetch.for_editor();
        let count = if image_cache_limit() == 0 {
            0
        } else {
            counts.previous + counts.next
        };
        Self {
            pool: DecoderPool::new(count, wake),
            ..Default::default()
        }
    }

    // Only an explicit destination change abandons a detached receiver.
    // Taking a target temporarily for retry keeps its published result.
    pub fn retain_deferred(&mut self, target: Option<&Path>) {
        self.deferred.take_if(|job| Some(job.path()) != target);
    }

    pub fn retry_target(
        &mut self, target: &mut Option<(PathBuf, super::Load)>, can_navigate: bool,
    ) -> Option<(PathBuf, super::Load)> {
        self.pool.reap_finished();
        target.take_if(|_| can_navigate)
    }

    pub fn trim_idle(&mut self) -> bool {
        self.pool.trim_idle()
    }

    pub fn into_workers(self) -> impl Iterator<Item = std::thread::JoinHandle<()>> {
        self.pool.into_workers()
    }

    pub fn plan(&mut self, folder: Option<&Folder>, current: &Path) {
        self.replan(folder, current, image_cache_limit());
    }

    fn replan(&mut self, folder: Option<&Folder>, current: &Path, budget: usize) {
        self.deferred.take();
        self.history
            .retain(|(p, _)| p != current && p.parent() == current.parent());
        self.pending.clear();
        self.targets.clear();
        if budget > 0
            && let Some(folder) = folder
        {
            let counts = &r9view::config::get().prefetch;
            self.targets = targets(folder, current, counts.previous, counts.next);
        }

        // Dropping the sole receiver also signals cancellation. No joins here.
        self.active
            .take_if(|(_, job)| !self.targets.iter().any(|p| p == job.path()));
        for (i, path) in self.targets.iter().enumerate() {
            if self.active.as_ref().is_none_or(|(_, job)| job.path() != path) {
                self.pending.push_back(i);
            }
        }

        self.trim(budget);
    }

    pub fn remember(&mut self, source: Source, retired: &mut RetiredDecoders) {
        if let Some(saved) = source.decoder.take_snapshot()
            && saved.bytes() <= image_cache_limit()
        {
            self.history.push_front((source.path, saved));
        }

        retired.retire(source.decoder);
    }

    fn trim(&mut self, mut remaining: usize) {
        let mut reserve = |saved: &Snapshot| {
            let Some(left) = remaining.checked_sub(saved.bytes()) else {
                return false;
            };
            remaining = left;
            true
        };
        self.history
            .retain(|(p, saved)| !self.targets.contains(p) || reserve(saved));
        let priority = |p: &PathBuf| self.targets.iter().position(|path| path == p);
        self.cached.sort_by_key(|(p, _)| priority(p));
        self.cached.retain(|(path, saved)| {
            priority(path).is_some() && !self.history.iter().any(|(p, _)| p == path) && reserve(saved)
        });
        // Reserve the portable results first. Downgrade the farthest live
        // streams before evicting any speculative snapshots.
        for (_, saved) in &mut self.cached {
            if let Some(left) = remaining.checked_sub(saved.live_bytes()) {
                remaining = left;
            } else {
                saved.release();
            }
        }

        self.history.retain(|(p, saved)| {
            if self.targets.contains(p) {
                return true;
            }
            let Some(left) = remaining.checked_sub(saved.bytes()) else {
                return false;
            };
            remaining = left;
            true
        });
    }

    pub fn start(&mut self, id: u64, notify: impl FnOnce() + Send + 'static) -> bool {
        if self.active.is_some() {
            return false;
        }

        while let Some(&index) = self.pending.front() {
            let path = &self.targets[index];
            if self.cached.iter().chain(&self.history).any(|(p, _)| p == path) {
                self.pending.pop_front();
                continue;
            }

            match self.pool.submit(path.clone(), notify) {
                Ok(Some(job)) => {
                    self.pending.pop_front();
                    self.active = Some((id, job));
                    return true;
                }

                // Keep the candidate in the current plan until a worker wakes us.
                Ok(None) => return false,
                Err(e) => {
                    eprintln!("prefetch: {e}");
                    self.pending.clear();
                    return false;
                }
            }
        }

        false
    }

    pub fn ready(&mut self, id: u64) {
        let Some((_, job)) = self.active.take_if(|(active, _)| *active == id) else {
            return;
        };
        let path = job.path().to_owned();
        if let Some(saved) = job.snapshot() {
            self.cached.push((path, saved));
            self.trim(image_cache_limit());
        }
    }

    pub fn display(
        &mut self, path: &Path, emit: impl Fn(Decoded) -> bool + Send + 'static,
    ) -> std::io::Result<Decoder> {
        // Detach the ID before attempting promotion. A delayed ready event
        // must never take the receiver away from a blocked display request.
        self.retain_deferred(Some(path));
        if let Some((_, job)) = self.active.take_if(|(_, job)| job.path() == path) {
            self.deferred = Some(job);
        }

        if let Some(job) = &mut self.deferred {
            let result = self.pool.try_promote(job, emit);
            if result
                .as_ref()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
            {
                self.pool
                    .reclaim(self.cached.iter_mut().rev().map(|(_, s)| s), &mut self.active);
            } else {
                self.deferred.take();
            }

            return result;
        }

        let selected = self.cached.iter().position(|(p, _)| p == path);
        let live = selected.is_some_and(|i| self.cached[i].1.live_bytes() > 0);
        if !live && !self.pool.can_display() {
            self.pool
                .reclaim(self.cached.iter_mut().rev().map(|(_, s)| s), &mut self.active);
            if !self.pool.can_display() {
                return Err(std::io::ErrorKind::WouldBlock.into());
            }
        }

        let saved = selected.map(|i| self.cached.remove(i).1).or_else(|| {
            let i = self.history.iter().position(|(p, _)| p == path)?;
            Some(self.history.remove(i)?.1)
        });
        self.pool.display(path.to_owned(), saved, emit)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    const LIMIT: Duration = Duration::from_secs(5);

    type IdleNotice = mpsc::Receiver<()>;

    // Hold a cancelled display inside its callback while the spare retires.
    fn saturated() -> r9view::Result<(Prefetch, Decoder, mpsc::Sender<()>, IdleNotice)> {
        let (wake, idle) = mpsc::channel();
        let mut plan = Prefetch {
            pool: DecoderPool::new(0, move || {
                let _ = wake.send(());
            }),
            ..Default::default()
        };
        let gif = Path::new("tests/fixtures/decode/cycle.gif");
        let (tx, rx) = mpsc::channel();
        let current = plan.display(gif, move |e| tx.send(e).is_ok())?;
        assert!(matches!(rx.recv_timeout(LIMIT)?, Decoded::Loaded { .. }));
        let (release, wait) = mpsc::channel();
        let (started, entered) = mpsc::channel();
        let stalled = plan.display(gif, move |_| {
            started.send(()).unwrap();
            wait.recv_timeout(LIMIT).unwrap();
            false
        })?;
        entered.recv_timeout(LIMIT)?;
        drop(stalled);
        Ok((plan, current, release, idle))
    }

    #[test]
    fn deferred_navigation_follows_only_committed_moves() -> r9view::Result<()> {
        use r9view::config::Navigation;

        use super::super::step_navigation;

        for action in ["back", "replace", "retry", "exit"] {
            let dir = tempfile::tempdir()?;
            let [a, b, c] = ["a.gif", "b.png", "c.png"].map(|name| dir.path().join(name));
            std::fs::copy("tests/fixtures/decode/cycle.gif", &a)?;
            for path in [&b, &c] {
                std::fs::copy("tests/fixtures/checker.png", path)?;
            }

            let folder = Folder::read_with(
                dir.path(),
                &Navigation {
                    wrap: false,
                    ..Default::default()
                },
            )?;
            let (tx, idle) = mpsc::channel();
            let mut plan = Prefetch {
                pool: DecoderPool::new(0, move || {
                    let _ = tx.send(());
                }),
                ..Default::default()
            };
            let (tx, rx) = mpsc::channel();
            let current = plan.display(&a, move |e| tx.send(e).is_ok())?;
            assert!(matches!(rx.recv_timeout(LIMIT)?, Decoded::Loaded { .. }));
            plan.targets.push(b.clone());
            plan.pending.push_back(0);
            let (tx, rx) = mpsc::channel();
            assert!(plan.start(41, move || tx.send(()).unwrap()));
            rx.recv_timeout(LIMIT)?;
            idle.recv_timeout(LIMIT)?;
            let (tx, rx) = mpsc::channel();
            let other = plan.display(&a, move |e| tx.send(e).is_ok())?;
            assert!(matches!(rx.recv_timeout(LIMIT)?, Decoded::Loaded { .. }));
            let mut retired = RetiredDecoders::default();
            let mut pending = None;
            let mut target = None;
            assert!(step_navigation(
                &folder,
                &a,
                Direction::Next,
                &mut pending,
                &mut target,
                &mut retired,
                &mut plan
            ));
            for _ in 0..4 {
                let (path, load) = plan.retry_target(&mut target, retired.can_navigate()).unwrap();
                assert_eq!(path, b);
                assert!(
                    plan.display(&path, |_| panic!())
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
                );
                target = Some((path, load));
                plan.ready(41);
                assert!(plan.active.is_none() && plan.cached.is_empty());
                assert_eq!(plan.deferred.as_ref().unwrap().path(), b);
            }

            match action {
                "back" | "replace" => {
                    let direction = if action == "back" {
                        Direction::Previous
                    } else {
                        Direction::Next
                    };
                    assert!(step_navigation(
                        &folder,
                        &a,
                        direction,
                        &mut pending,
                        &mut target,
                        &mut retired,
                        &mut plan
                    ));
                    assert!(plan.deferred.is_none());
                    assert_eq!(target.as_ref().map(|(p, _)| p), (action == "replace").then_some(&c));
                }
                "retry" => {
                    std::fs::remove_file(&c)?;
                    let boundary = Folder::read_with(
                        dir.path(),
                        &Navigation {
                            wrap: false,
                            ..Default::default()
                        },
                    )?;
                    assert!(!step_navigation(
                        &boundary,
                        &a,
                        Direction::Next,
                        &mut pending,
                        &mut target,
                        &mut retired,
                        &mut plan
                    ));
                    assert_eq!(plan.deferred.as_ref().unwrap().path(), b);
                    drop(other);
                    idle.recv_timeout(LIMIT)?;
                    let (path, _) = plan.retry_target(&mut target, true).unwrap();
                    let (tx, rx) = mpsc::channel();
                    let selected = plan.display(&path, move |e| tx.send(e).is_ok())?;
                    assert!(matches!(rx.recv_timeout(LIMIT)?, Decoded::Loaded { .. }));
                    assert!(plan.deferred.is_none());
                    drop(selected);
                }
                _ => assert!(plan.deferred.is_some()),
            }

            plan.ready(41);
            assert!(plan.cached.is_empty());
            current.request_next()?;
            for worker in plan.into_workers() {
                worker.join().unwrap();
            }
        }

        Ok(())
    }

    #[test]
    fn retry_after_spare_exit_without_input() -> r9view::Result<()> {
        let (mut plan, current, release, idle) = saturated()?;
        let path = Path::new("tests/fixtures/decode/cycle.gif");
        let spare = plan.display(path, |_| true)?;
        drop(spare);
        idle.recv_timeout(LIMIT)?;
        assert!(plan.trim_idle());
        let mut target = Some((path.to_owned(), super::super::Load::File));
        // Simulate only scheduled deadline passes. An exit during a pass
        // must leave a deadline armed until the next collection.
        let deadline = std::time::Instant::now() + LIMIT;
        let (tx, rx) = mpsc::channel();
        let display = loop {
            let (next, load) = plan.retry_target(&mut target, true).unwrap();
            let events = tx.clone();
            match plan.display(&next, move |e| events.send(e).is_ok()) {
                Ok(display) => break display,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => target = Some((next, load)),
                Err(e) => return Err(e.into()),
            }

            assert!(plan.trim_idle());
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        };
        assert!(matches!(rx.recv_timeout(LIMIT)?, Decoded::Loaded { .. }));
        assert!(!plan.trim_idle());
        assert!(target.is_none());
        release.send(())?;
        drop(current);
        drop(display);
        let handles = plan.into_workers().collect::<Vec<_>>();
        assert_eq!(handles.len(), 3);
        for handle in handles {
            handle.join().unwrap();
        }

        Ok(())
    }

    #[test]
    fn prefetch_counts_respect_wrap_and_skip_duplicates() -> r9view::Result<()> {
        let dir = Path::new("tests/fixtures");
        let current = dir.join("bounce.gif");
        let folder = Folder::read_with(
            dir,
            &r9view::config::Navigation {
                wrap: true,
                ..Default::default()
            },
        )?;
        assert!(targets(&folder, &current, 0, 0).is_empty());
        assert_eq!(
            targets(&folder, &current, 2, 0),
            [dir.join("position.png"), dir.join("oriented.jpg")]
        );
        assert_eq!(
            targets(&folder, &current, usize::MAX, usize::MAX),
            [
                dir.join("checker.png"),
                dir.join("position.png"),
                dir.join("oriented.jpg")
            ]
        );
        Ok(())
    }

    #[test]
    fn history_skips_prefetch_and_shares_the_pixel_budget() -> r9view::Result<()> {
        let dir = Path::new("tests/fixtures");
        let path = dir.join("checker.png");
        let current = dir.join("oriented.jpg");
        let folder = Folder::scan(&path)?;
        let timeout = Duration::from_secs(5);
        let mut cache = Prefetch::default();
        let mut retired = RetiredDecoders::default();
        let (tx, rx) = mpsc::channel();
        let decoder = Decoder::spawn(path.clone(), move |e| tx.send(e).is_ok())?;
        let Decoded::Loaded { first, .. } = rx.recv_timeout(timeout)? else {
            panic!("expected PNG")
        };
        cache.remember(
            Source {
                id: 1,
                path: path.clone(),
                decoder,
            },
            &mut retired,
        );
        cache.plan(Some(&folder), &current);
        complete(&mut cache, 2)?;
        assert_eq!(cache.cached[0].0, dir.join("position.png"));
        let cost = cache.cached[0].1.bytes();
        assert!(!cache.start(3, || panic!("must not prefetch a displayed neighbor")));
        assert_eq!(cache.cached.len(), 1);
        cache.trim(first.as_raw().len() + cost - 1);
        assert!(cache.cached.is_empty());
        // History survives moving beyond the prefetch window.
        cache.plan(Some(&folder), &dir.join("position.png"));
        assert_eq!(cache.history[0].1.bytes(), first.as_raw().len());
        let (tx, rx) = mpsc::channel();
        let decoder = cache.display(&path, move |e| tx.send(e).is_ok())?;
        let Decoded::Loaded { first: again, .. } = rx.recv_timeout(timeout)? else {
            panic!("missing PNG")
        };
        assert!(std::sync::Arc::ptr_eq(&first, &again));
        cache.remember(
            Source {
                id: 3,
                path: path.clone(),
                decoder,
            },
            &mut retired,
        );
        cache.trim(first.as_raw().len() - 1);
        assert!(cache.history.is_empty());
        Ok(())
    }

    const TIMEOUT: Duration = Duration::from_secs(5);

    fn complete(cache: &mut Prefetch, id: u64) -> r9view::Result<()> {
        let (tx, rx) = mpsc::channel();
        assert!(cache.start(id, move || tx.send(()).unwrap()));
        assert!(!cache.start(id + 1, || panic!("already decoding")));
        rx.recv_timeout(TIMEOUT)?;
        cache.ready(id);
        Ok(())
    }

    #[test]
    fn evict_live_stream_before_shared_pixels() -> r9view::Result<()> {
        let mut cache = Prefetch::default();
        for (i, ext) in ["gif", "apng"].iter().enumerate() {
            cache.targets.push(format!("tests/fixtures/decode/cycle.{ext}").into());
            cache.pending.push_back(i);
            complete(&mut cache, i as u64)?;
        }

        let pixels = cache.cached.iter().map(|(_, s)| s.bytes()).sum::<usize>();
        let near = cache.cached[0].1.live_bytes();
        let far = cache.cached[1].1.live_bytes();
        assert!(near > 0 && far > 0);
        cache.trim(pixels + near + far);
        assert_eq!(cache.cached[1].1.live_bytes(), far);
        cache.trim(pixels + near);
        assert_eq!(cache.cached[0].1.live_bytes(), near);
        assert_eq!(cache.cached[1].1.live_bytes(), 0);
        cache.trim(pixels);
        assert!(cache.cached.iter().all(|(_, s)| s.live_bytes() == 0));
        assert_eq!(cache.cached.len(), 2);
        cache.trim(pixels - 1);
        assert_eq!(cache.cached.len(), 1);
        assert_eq!(cache.cached[0].0, cache.targets[0]);
        cache.trim(0);
        assert!(cache.cached.is_empty());
        for worker in cache.into_workers() {
            worker.join().unwrap();
        }

        Ok(())
    }

    #[test]
    fn obsolete_prefetch_cannot_reenter_the_cache() -> r9view::Result<()> {
        let current = Path::new("tests/fixtures/checker.png");
        let folder = Folder::scan(current)?;
        let mut cache = Prefetch::default();
        cache.replan(Some(&folder), current, 0);
        assert!(!cache.start(1, || panic!()));
        assert_eq!(cache.into_workers().count(), 0);

        let mut cache = Prefetch::default();
        cache.plan(Some(&folder), current);
        let (tx, rx) = mpsc::channel();
        assert!(cache.start(7, move || tx.send(()).unwrap()));
        cache.plan(Some(&folder), current);
        assert_eq!(cache.active.as_ref().unwrap().0, 7);
        cache.plan(None, current);
        assert!(cache.active.is_none());
        rx.recv_timeout(TIMEOUT)?;
        cache.plan(Some(&folder), current);
        assert!(cache.start(8, || {}));
        cache.ready(7);
        assert_eq!(cache.active.as_ref().unwrap().0, 8);
        assert!(cache.cached.is_empty());
        Ok(())
    }

    #[test]
    fn navigation_reuses_workers_and_trims_in_priority_order() -> r9view::Result<()> {
        let dir = Path::new("tests/fixtures");
        let current = dir.join("checker.png");
        let folder = Folder::scan(&current)?;
        let mut cache = Prefetch::default();
        cache.plan(Some(&folder), &current);
        let next = dir.join("oriented.jpg");
        let previous = dir.join("bounce.gif");
        let last = dir.join("position.png");
        assert_eq!(cache.targets, [next.clone(), previous.clone(), last.clone()]);
        let (frames, received) = mpsc::channel();
        for id in 1..=3 {
            complete(&mut cache, id)?;
            assert_eq!(cache.cached.len(), id as usize);
            assert!(cache.cached.last().unwrap().1.bytes() > 0);
        }

        assert!(received.try_recv().is_err());
        let tx = frames.clone();
        let gif = cache.display(&previous, move |e| tx.send(e).is_ok())?;
        assert!(matches!(
            received.recv_timeout(TIMEOUT)?,
            Decoded::Loaded { playback: Some(_), .. }
        ));
        gif.request_next()?;
        assert!(matches!(received.recv_timeout(TIMEOUT)?, Decoded::Next(Some(_))));
        cache.trim(320 * 480 * 4);
        assert_eq!(cache.cached.len(), 1);
        assert_eq!(cache.cached[0].0, next);
        cache.plan(Some(&folder), &next);
        assert!(cache.cached.is_empty());
        cache.plan(Some(&folder), &last);
        assert_eq!(cache.targets, std::slice::from_ref(&next));

        let (tx, rx) = mpsc::channel();
        assert!(cache.start(4, move || tx.send(()).unwrap()));
        let _in_flight = cache.display(&next, move |e| frames.send(e).is_ok())?;
        rx.recv_timeout(TIMEOUT)?;
        cache.ready(4);
        assert!(cache.cached.is_empty());
        assert!(matches!(
            received.recv_timeout(TIMEOUT)?,
            Decoded::Loaded { playback: None, .. }
        ));
        // The promoted GIF serves playback while a second slot handles the JPEG.
        assert_eq!(cache.into_workers().count(), 2);
        Ok(())
    }

    #[test]
    fn failed_retained_job_is_not_cached_or_retried_in_the_same_plan() -> r9view::Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("0.png");
        std::fs::write(&path, [])?;
        std::fs::write(tmp.path().join("1.png"), b"broken")?;
        let folder = Folder::scan(&path)?;
        let mut cache = Prefetch::default();
        cache.plan(Some(&folder), &path);
        let (tx, rx) = mpsc::channel();
        assert!(cache.start(1, move || tx.send(()).unwrap()));
        cache.plan(Some(&folder), &path);
        rx.recv_timeout(TIMEOUT)?;
        cache.ready(1);
        assert!(cache.cached.is_empty());
        assert!(!cache.start(2, || panic!()));
        Ok(())
    }

    #[test]
    fn bounded_alternating_plans() -> r9view::Result<()> {
        let tmp = tempfile::tempdir()?;
        let file = |n| tmp.path().join(format!("{n}.png"));
        for n in 1..=9 {
            std::fs::write(file(n), [])?;
        }

        let folder = Folder::scan(&file(5))?;
        let defaults = r9view::config::Prefetch::default();
        assert_eq!((defaults.previous, defaults.next), (1, 2));
        for (prev, next, expected) in [
            (0, 0, vec![]),
            (0, 4, vec![6, 7, 8, 9]),
            (4, 0, vec![4, 3, 2, 1]),
            (1, 2, vec![6, 4, 7]),
            (1, 3, vec![6, 4, 7, 8]),
            (2, 2, vec![6, 4, 7, 3]),
            (4, 4, vec![6, 4, 7, 3]),
            (usize::MAX, usize::MAX, vec![6, 4, 7, 3]),
        ] {
            assert_eq!(
                targets(&folder, &file(5), prev, next),
                expected.into_iter().map(file).collect::<Vec<_>>()
            );
        }

        assert_eq!(targets(&folder, &file(1), 4, 4), [2, 3, 4, 5].map(file));
        assert_eq!(targets(&folder, &file(9), 4, 4), [8, 7, 6, 5].map(file));
        assert_eq!(
            targets(&folder, &tmp.path().join("5x.bin"), 4, 4),
            [6, 5, 7, 4].map(file)
        );
        Ok(())
    }

    #[test]
    fn history_is_not_limited_to_four_and_zero_budget_clears_both() -> r9view::Result<()> {
        let mut cache = Prefetch::default();
        let mut retired = RetiredDecoders::default();
        let tmp = tempfile::tempdir()?;
        for id in 1..=6 {
            let path = tmp.path().join(format!("{id}.png"));
            std::fs::copy("tests/fixtures/position.png", &path)?;
            let (tx, rx) = mpsc::channel();
            let decoder = cache.display(&path, move |e| tx.send(e).is_ok())?;
            assert!(matches!(rx.recv_timeout(TIMEOUT)?, Decoded::Loaded { .. }));
            cache.remember(Source { id, path, decoder }, &mut retired);
        }

        let current = tmp.path().join("0.png");
        let folder = Folder::scan(&current)?;
        cache.plan(Some(&folder), &current);
        assert_eq!(cache.history.len(), 6);
        assert!(!cache.start(7, || panic!()));
        cache.trim(cache.history[0].1.bytes() * 3);
        assert_eq!(
            cache
                .history
                .iter()
                .map(|(p, _)| p.file_name().unwrap().to_str().unwrap())
                .collect::<Vec<_>>(),
            ["6.png", "2.png", "1.png"]
        );
        cache.replan(Some(&folder), &current, 0);
        assert!(cache.history.is_empty() && cache.targets.is_empty());
        Ok(())
    }
}
