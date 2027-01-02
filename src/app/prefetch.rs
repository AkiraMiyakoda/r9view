// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! One budget for displayed images and prefetched decoders. Only one
//! speculative decode runs at a time. Displayed images retain no worker.
use std::collections::HashSet;
use std::collections::VecDeque;
use std::path::Path;
use std::path::PathBuf;

use r9view::config::image_cache_limit;
use r9view::decoder::RetiredDecoders;
use r9view::decoder::Snapshot;
use r9view::view::Direction;

use super::Folder;
use super::Source;

// Interleave both directions and stop before circling a directory twice.
fn targets(folder: &Folder, current: &Path, previous: usize, next: usize) -> Vec<PathBuf> {
    let mut seen = HashSet::from([current.to_owned()]);
    let mut result = Vec::new();
    let mut sides = [
        (Direction::Next, next, current.to_owned()),
        (Direction::Previous, previous, current.to_owned()),
    ];
    for _ in 0..previous.max(next).min(folder.len()) {
        for (direction, remaining, path) in &mut sides {
            if *remaining == 0 {
                continue;
            }
            let Some(candidate) = folder.adjacent(path, *direction).filter(|p| seen.insert(p.clone())) else {
                *remaining = 0;
                continue;
            };
            *path = candidate.clone();
            *remaining -= 1;
            result.push(candidate);
        }

        if sides.iter().all(|(_, n, _)| *n == 0) {
            break;
        }
    }
    result
}

#[derive(Default)]
pub(super) struct Prefetch {
    targets: Vec<PathBuf>,
    cursor: usize,
    active: Option<Source>,
    cached: Vec<(Source, usize)>,
    // Most recently displayed first. History owns no parked workers.
    history: VecDeque<(PathBuf, Snapshot, usize)>,
}

impl Prefetch {
    pub fn retire_all(self, retired: &mut RetiredDecoders) {
        for source in self
            .active
            .into_iter()
            .chain(self.cached.into_iter().map(|(source, _)| source))
        {
            retired.retire(source.decoder);
        }
    }

    pub fn plan(&mut self, folder: Option<&Folder>, current: &Path, retired: &mut RetiredDecoders) {
        self.history
            .retain(|(p, _, _)| p != current && p.parent() == current.parent());
        self.cursor = 0;
        self.targets.clear();
        if image_cache_limit() > 0
            && let Some(folder) = folder
        {
            let counts = &r9view::config::get().prefetch;
            self.targets = targets(folder, current, counts.previous, counts.next);
        }
        if let Some(source) = self.active.take_if(|s| !self.targets.contains(&s.path)) {
            retired.retire(source.decoder);
        }

        self.trim(retired, image_cache_limit());
    }

    pub fn remember(&mut self, source: Source, retired: &mut RetiredDecoders) {
        if let Some(saved) = source.decoder.take_snapshot() {
            let bytes = saved.bytes();
            if bytes <= image_cache_limit() {
                self.history.push_front((source.path, saved, bytes));
            }
        }
        retired.retire(source.decoder);
    }

    pub fn take_history(&mut self, path: &Path) -> Option<Snapshot> {
        let i = self.history.iter().position(|(p, _, _)| p == path)?;
        Some(self.history.remove(i)?.1)
    }

    fn trim(&mut self, retired: &mut RetiredDecoders, mut remaining: usize) {
        // Keep recently displayed neighbors before speculative results, then
        // spend any remaining budget on older images in recency order.
        let mut reserve = |bytes| {
            let Some(left) = remaining.checked_sub(bytes) else {
                return false;
            };
            remaining = left;
            true
        };
        self.history
            .retain(|(p, _, bytes)| !self.targets.contains(p) || reserve(*bytes));
        let priority = |source: &Source| self.targets.iter().position(|path| path == &source.path);
        self.cached.sort_by_key(|(s, _)| priority(s));
        for (source, _) in self.cached.extract_if(.., |(s, bytes)| {
            priority(s).is_none() || self.history.iter().any(|(p, _, _)| *p == s.path) || !reserve(*bytes)
        }) {
            retired.retire(source.decoder);
        }
        self.history
            .retain(|(p, _, bytes)| self.targets.contains(p) || reserve(*bytes));
    }

    pub fn start(&mut self, mut spawn: impl FnMut(PathBuf) -> std::io::Result<Source>) {
        if self.active.is_some() {
            return;
        }

        while let Some(path) = self.targets.get(self.cursor) {
            self.cursor += 1;
            if self.cached.iter().any(|(s, _)| &s.path == path) || self.history.iter().any(|(p, _, _)| p == path) {
                continue;
            }

            if let Ok(source) = spawn(path.clone()) {
                self.active = Some(source);
                break;
            }
        }
    }

    pub fn ready(&mut self, id: u64, bytes: usize, retired: &mut RetiredDecoders) {
        let Some(source) = self.active.take_if(|s| s.id == id) else {
            // Navigation already took ownership of this decoder.
            return;
        };
        if bytes == 0 {
            retired.retire(source.decoder);
            return;
        }
        self.cached.push((source, bytes));
        self.trim(retired, image_cache_limit());
    }

    pub fn take(&mut self, path: &Path) -> Option<Source> {
        if let Some(source) = self.active.take_if(|s| s.path == path) {
            return Some(source);
        }
        let index = self.cached.iter().position(|(s, _)| s.path == path)?;
        Some(self.cached.swap_remove(index).0)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use r9view::decoder::Decoded;
    use r9view::decoder::Decoder;

    use super::*;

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
        cache.plan(Some(&folder), &current, &mut retired);
        let (ready, sizes) = mpsc::channel();
        cache.start(|next| {
            assert_eq!(next, dir.join("position.png"));
            let ready = ready.clone();
            let decoder = Decoder::prefetch(next.clone(), move |bytes| ready.send(bytes).is_ok(), |_| true)?;
            Ok(Source {
                id: 2,
                path: next,
                decoder,
            })
        });
        let cost = sizes.recv_timeout(timeout)?;
        cache.ready(2, cost, &mut retired);
        cache.start(|_| panic!("must not prefetch a displayed neighbor"));
        assert_eq!(cache.cached.len(), 1);
        cache.trim(&mut retired, first.as_raw().len() + cost - 1);
        assert!(cache.cached.is_empty());
        // History survives moving beyond the prefetch window.
        cache.plan(Some(&folder), &dir.join("position.png"), &mut retired);
        let saved = cache.take_history(&path).unwrap();
        assert_eq!(saved.bytes(), first.as_raw().len());
        let (tx, rx) = mpsc::channel();
        let decoder = Decoder::restore(path.clone(), saved, move |e| tx.send(e).is_ok())?;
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
        cache.trim(&mut retired, first.as_raw().len() - 1);
        assert!(cache.take_history(&path).is_none());
        Ok(())
    }

    #[test]
    fn obsolete_prefetch_cannot_reenter_the_cache() -> r9view::Result<()> {
        let current = Path::new("tests/fixtures/checker.png");
        let folder = Folder::scan(current)?;
        let mut cache = Prefetch::default();
        let mut retired = RetiredDecoders::default();
        cache.plan(Some(&folder), current, &mut retired);
        cache.start(|path| {
            let decoder = Decoder::prefetch(path.clone(), |_| true, |_| true)?;
            Ok(Source { id: 7, path, decoder })
        });
        cache.plan(Some(&folder), current, &mut retired);
        assert!(cache.active.is_some());
        cache.plan(None, current, &mut retired);
        assert!(cache.active.is_none());
        cache.ready(7, 42, &mut retired);
        assert!(cache.cached.is_empty());
        Ok(())
    }

    #[test]
    fn navigation_reuses_workers_and_trims_in_priority_order() -> r9view::Result<()> {
        let dir = Path::new("tests/fixtures");
        let current = dir.join("checker.png");
        let folder = Folder::scan(&current)?;
        let mut cache = Prefetch::default();
        let mut retired = RetiredDecoders::default();
        cache.plan(Some(&folder), &current, &mut retired);
        let next = dir.join("oriented.jpg");
        let previous = dir.join("bounce.gif");
        let last = dir.join("position.png");
        assert_eq!(cache.targets, [next.clone(), previous.clone(), last.clone()]);
        let (tx, rx) = mpsc::channel();
        let (frames, received) = mpsc::channel();
        let timeout = Duration::from_secs(5);
        for id in 1..=3 {
            cache.start(|path| {
                let tx = tx.clone();
                let frames = frames.clone();
                let decoder = Decoder::prefetch(
                    path.clone(),
                    move |n| tx.send(n).is_ok(),
                    move |e| frames.send(e).is_ok(),
                )?;
                Ok(Source { id, path, decoder })
            });
            cache.start(|_| panic!("already decoding"));
            let bytes = rx.recv_timeout(timeout)?;
            assert!(bytes > 0);
            cache.ready(id, bytes, &mut retired);
        }
        assert!(received.try_recv().is_err());
        let gif = cache.take(&previous).unwrap();
        gif.decoder.activate()?;
        assert!(matches!(
            received.recv_timeout(timeout)?,
            Decoded::Loaded { playback: Some(_), .. }
        ));
        cache.trim(&mut retired, 320 * 480 * 4);
        assert_eq!(cache.cached.len(), 1);
        assert_eq!(cache.cached[0].0.path, next);
        cache.plan(Some(&folder), &next, &mut retired);
        assert!(cache.cached.is_empty());
        cache.plan(Some(&folder), &last, &mut retired);
        assert_eq!(cache.targets, std::slice::from_ref(&next));

        cache.start(|path| {
            let tx = tx.clone();
            let frames = frames.clone();
            let decoder = Decoder::prefetch(
                path.clone(),
                move |n| tx.send(n).is_ok(),
                move |e| frames.send(e).is_ok(),
            )?;
            Ok(Source { id: 4, path, decoder })
        });
        let in_flight = cache.take(&next).unwrap();
        in_flight.decoder.activate()?;
        cache.ready(4, rx.recv_timeout(timeout)?, &mut retired);
        assert!(cache.cached.is_empty());
        assert!(matches!(
            received.recv_timeout(timeout)?,
            Decoded::Loaded { playback: None, .. }
        ));
        Ok(())
    }
}
