// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Each worker has a single mailbox. There is no backlog behind a running job.
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread;

use super::Cancel;
use super::Decoded;
use super::Decoder;
use super::Snapshot;

const MAX_WORKERS: usize = 2;
pub(super) enum Failure {
    Decode { stamp: super::Stamp, message: String },
    Worker(&'static str),
    Cancelled,
}

pub(super) type Outcome = Result<Option<Snapshot>, Failure>;
type Task = Box<dyn FnOnce() -> Outcome + Send>;

struct Job {
    decode: Task,
    result: mpsc::SyncSender<Outcome>,
    notify: Box<dyn FnOnce() + Send>,
}

struct Worker {
    sender: mpsc::SyncSender<Job>,
    handle: thread::JoinHandle<()>,
    busy: Arc<AtomicBool>,
    cancel: Cancel,
}

impl Worker {
    fn spawn() -> std::io::Result<Self> {
        let (sender, jobs) = mpsc::sync_channel::<Job>(1);
        let busy = Arc::new(AtomicBool::new(false));
        let running = busy.clone();
        let handle = thread::Builder::new().name("image-prefetch".into()).spawn(move || {
            while let Ok(job) = jobs.recv() {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job.decode))
                    .unwrap_or_else(|_| Err(Failure::Worker("prefetch decoder panicked")));
                let _ = job.result.try_send(result);
                running.store(false, Ordering::Release);
                // Also wake the planner when a cancelled job frees a slot.
                (job.notify)();
            }
        })?;
        Ok(Self {
            sender,
            handle,
            busy,
            cancel: Cancel::default(),
        })
    }
}

/// A single speculative lane with one spare for overlapping cancellation.
/// Dropping the pool or calling `into_workers` invalidates all unconsumed jobs,
/// including completed results from earlier uses of the same worker.
#[derive(Default)]
pub struct PrefetchPool {
    workers: Vec<Worker>,
    shutdown: Cancel,
}

impl PrefetchPool {
    /// None means both slots are draining or another live decode is running.
    /// Retry from the latest plan when the completion callback wakes the UI.
    pub fn submit(
        &mut self, path: PathBuf, notify: impl FnOnce() + Send + 'static,
    ) -> std::io::Result<Option<PrefetchJob>> {
        let cancel = Cancel::default();
        let stop = cancel.clone();
        let source = path.clone();
        self.dispatch(
            path,
            cancel,
            Box::new(move || Snapshot::prepare(&source, &stop)),
            notify,
        )
    }

    fn dispatch(
        &mut self, path: PathBuf, cancel: Cancel, decode: Task, notify: impl FnOnce() + Send + 'static,
    ) -> std::io::Result<Option<PrefetchJob>> {
        let mut idle = None;
        for (i, worker) in self.workers.iter().enumerate() {
            if !worker.busy.load(Ordering::Acquire) {
                idle = Some(i);
            } else if !worker.cancel.stopped() {
                return Ok(None);
            }
        }

        let worker = match idle {
            Some(i) => &mut self.workers[i],
            None if self.workers.len() == MAX_WORKERS => return Ok(None),
            None => {
                self.workers.push(Worker::spawn()?);
                self.workers.last_mut().unwrap()
            }
        };
        let (result, receiver) = mpsc::sync_channel(1);
        worker.cancel = cancel.clone();
        worker.busy.store(true, Ordering::Release);
        if worker
            .sender
            .try_send(Job {
                decode,
                result,
                notify: Box::new(notify),
            })
            .is_err()
        {
            worker.busy.store(false, Ordering::Release);
            return Err(std::io::Error::other("prefetch worker unavailable"));
        }

        Ok(Some(PrefetchJob {
            path,
            cancel,
            shutdown: self.shutdown.clone(),
            receiver,
        }))
    }

    /// Close mailboxes before handing all handles to the common exit deadline.
    pub fn into_workers(mut self) -> impl Iterator<Item = thread::JoinHandle<()>> {
        self.stop();
        std::mem::take(&mut self.workers).into_iter().map(|w| w.handle)
    }

    fn stop(&self) {
        self.shutdown.stop();
        for worker in &self.workers {
            worker.cancel.stop();
        }
    }
}

impl Drop for PrefetchPool {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The only consumer of a speculative result. Dropping it cancels just this job.
/// The final cancellation check after receipt commits the handoff to the
/// snapshot caller or display decoder. Later pool shutdown cannot revoke it.
pub struct PrefetchJob {
    path: PathBuf,
    cancel: Cancel,
    shutdown: Cancel,
    receiver: mpsc::Receiver<Outcome>,
}

impl Drop for PrefetchJob {
    fn drop(&mut self) {
        self.cancel.stop();
    }
}

impl PrefetchJob {
    fn cancelled(&self) -> bool {
        self.cancel.stopped() || self.shutdown.stopped()
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Consume a notified result without ever waiting on the event loop.
    pub fn snapshot(self) -> Option<Snapshot> {
        let saved = self.receiver.try_recv().ok()?.ok()?;
        saved.filter(|_| !self.cancelled())
    }

    /// Transfer the sole receiver to a display worker, including when the
    /// result is already queued but the event loop has not seen the notice.
    pub fn activate(self, emit: impl Fn(Decoded) -> bool + Send + 'static) -> std::io::Result<Decoder> {
        Decoder::start(self.path.clone(), super::Initial::Promoted(self), emit)
    }

    // Only the display thread waits. A superseding request must be able to
    // retire it even if the codec on the pool thread is stuck in a syscall.
    pub(super) fn wait(self, stop: &Cancel) -> Outcome {
        loop {
            if stop.stopped() || self.cancelled() {
                return Err(Failure::Cancelled);
            }

            match self.receiver.recv_timeout(std::time::Duration::from_millis(5)) {
                _ if stop.stopped() || self.cancelled() => return Err(Failure::Cancelled),
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => return Err(Failure::Worker("prefetch worker stopped")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;
    use std::time::Instant;

    use super::*;
    use crate::decoder::RetiredDecoders;

    const TIMEOUT: Duration = Duration::from_secs(5);

    fn failed_job(path: &std::path::Path) -> crate::Result<(PrefetchPool, PrefetchJob)> {
        std::fs::write(path, b"bad")?;
        let (tx, rx) = mpsc::channel();
        let mut pool = PrefetchPool::default();
        let job = pool.submit(path.to_owned(), move || tx.send(()).unwrap())?.unwrap();
        rx.recv_timeout(TIMEOUT)?;
        Ok((pool, job))
    }

    fn promote(job: PrefetchJob) -> crate::Result<Decoded> {
        let (tx, rx) = mpsc::channel();
        let _decoder = job.activate(move |e| tx.send(e).is_ok())?;
        Ok(rx.recv_timeout(TIMEOUT)?)
    }

    #[test]
    fn failed_prefetch_reloads_replaced_file_on_promotion() -> crate::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("img.png");
        let (_pool, job) = failed_job(&path)?;
        let fixture = "tests/fixtures/checker.png";
        std::fs::copy(fixture, &path)?;
        let Decoded::Loaded { first, .. } = promote(job)? else {
            panic!("expected updated PNG")
        };
        assert_eq!(first.dimensions(), (512, 512));
        assert_eq!(*first, crate::load(fixture)?);
        Ok(())
    }

    #[test]
    fn failed_prefetch_revalidates_deleted_file() -> crate::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("img.png");
        let (_pool, job) = failed_job(&path)?;
        std::fs::remove_file(&path)?;
        let Decoded::Failed(message) = promote(job)? else {
            panic!()
        };
        assert_eq!(
            message,
            format!("{}: {}", path.display(), std::fs::File::open(&path).unwrap_err())
        );
        Ok(())
    }

    #[test]
    fn failed_prefetch_preserves_error_for_unchanged_file() -> crate::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("img.png");
        let (_pool, mut job) = failed_job(&path)?;
        // Mark the actual failure so a second decode cannot satisfy this assertion.
        let Err(Failure::Decode { stamp, message }) = job.receiver.try_recv()? else {
            panic!()
        };
        let (tx, rx) = mpsc::sync_channel(1);
        tx.try_send(Err(Failure::Decode {
            stamp,
            message: format!("original {message}"),
        }))
        .unwrap();
        job.receiver = rx;
        let Decoded::Failed(error) = promote(job)? else {
            panic!()
        };
        assert_eq!(error, format!("{}: original {message}", path.display()));
        Ok(())
    }

    #[test]
    fn cancelled_failure_is_silent_and_never_cached() -> crate::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("img.png");
        let (_pool, job) = failed_job(&path)?;
        assert!(job.snapshot().is_none());
        let (pool, job) = failed_job(&path)?;
        drop(pool);
        let (tx, rx) = mpsc::channel();
        let _display = job.activate(move |e| tx.send(e).is_ok())?;
        assert!(matches!(
            rx.recv_timeout(TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        Ok(())
    }

    fn completed(pool: &mut PrefetchPool, path: &str) -> crate::Result<PrefetchJob> {
        let (tx, rx) = mpsc::channel();
        let job = pool.submit(path.into(), move || tx.send(()).unwrap())?.unwrap();
        rx.recv_timeout(TIMEOUT)?;
        Ok(job)
    }

    fn silent(job: PrefetchJob) -> crate::Result<()> {
        let (tx, rx) = mpsc::channel();
        let _display = job.activate(move |e| tx.send(e).is_ok())?;
        assert!(matches!(
            rx.recv_timeout(TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        Ok(())
    }

    const PNG: &str = "tests/fixtures/checker.png";
    const JPEG: &str = "tests/fixtures/oriented.jpg";

    #[test]
    fn pool_drop_invalidates_all_completed_snapshots() -> crate::Result<()> {
        let mut pool = PrefetchPool::default();
        let a = completed(&mut pool, PNG)?;
        let b = completed(&mut pool, JPEG)?;
        assert_eq!(pool.workers.len(), 1);
        drop(pool);
        assert!(a.snapshot().is_none());
        assert!(b.snapshot().is_none());
        Ok(())
    }

    #[test]
    fn pool_drop_invalidates_all_completed_failures() -> crate::Result<()> {
        let mut pool = PrefetchPool::default();
        let a = completed(&mut pool, "Cargo.toml")?;
        let b = completed(&mut pool, "Cargo.lock")?;
        drop(pool);
        silent(a)?;
        silent(b)
    }

    #[test]
    fn pool_shutdown_invalidates_results_after_worker_reuse() -> crate::Result<()> {
        let mut pool = PrefetchPool::default();
        let a = completed(&mut pool, PNG)?;
        let b = completed(&mut pool, "Cargo.toml")?;
        let c = completed(&mut pool, JPEG)?;
        assert_eq!(pool.workers.len(), 1);
        for handle in pool.into_workers() {
            handle.join().unwrap();
        }

        silent(a)?;
        silent(b)?;
        assert!(c.snapshot().is_none());
        Ok(())
    }

    #[test]
    fn individual_cancellation_does_not_stop_pool() -> crate::Result<()> {
        let mut pool = PrefetchPool::default();
        let a = completed(&mut pool, PNG)?;
        drop(completed(&mut pool, JPEG)?);
        let b = completed(&mut pool, JPEG)?;
        let mut other = PrefetchPool::default();
        drop(completed(&mut other, PNG)?);
        drop(other);
        assert!(a.snapshot().is_some());
        assert!(b.snapshot().is_some());
        Ok(())
    }

    #[test]
    fn consumed_snapshot_survives_pool_shutdown() -> crate::Result<()> {
        let mut pool = PrefetchPool::default();
        let saved = completed(&mut pool, PNG)?.snapshot().unwrap();
        let super::super::Cached::Raster { first, .. } = &saved.image else {
            panic!()
        };
        let expected = first.clone();
        drop(pool);
        let (tx, rx) = mpsc::channel();
        let _display = Decoder::restore(PNG.into(), saved, move |e| tx.send(e).is_ok())?;
        let Decoded::Loaded { first, .. } = rx.recv_timeout(TIMEOUT)? else {
            panic!()
        };
        assert!(Arc::ptr_eq(&expected, &first));
        Ok(())
    }

    #[test]
    fn shutdown_interrupts_promoted_wait_with_both_workers_busy() -> crate::Result<()> {
        let mut pool = PrefetchPool::default();
        let prior = completed(&mut pool, JPEG)?;
        let (first, release, _) = blocked(&mut pool);
        drop(first);
        let (second, release2, _) = blocked(&mut pool);
        let (tx, rx) = mpsc::channel();
        let _display = second.activate(move |e| tx.send(e).is_ok())?;
        assert_eq!(pool.workers.len(), MAX_WORKERS);
        drop(pool);
        assert!(matches!(
            rx.recv_timeout(TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        release.send(())?;
        release2.send(())?;
        silent(prior)
    }

    fn blocked(pool: &mut PrefetchPool) -> (PrefetchJob, mpsc::Sender<()>, mpsc::Receiver<()>) {
        let (started, entered) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let (finished, done) = mpsc::channel();
        let job = pool
            .dispatch(
                "blocked".into(),
                Cancel::default(),
                Box::new(move || {
                    started.send(()).unwrap();
                    wait.recv_timeout(TIMEOUT).unwrap();
                    Ok(None)
                }),
                move || {
                    let _ = finished.send(());
                },
            )
            .unwrap()
            .unwrap();
        entered.recv_timeout(TIMEOUT).unwrap();
        (job, release, done)
    }

    #[test]
    fn bounded_cancellation_overlap_and_independent_display() -> crate::Result<()> {
        let mut pool = PrefetchPool::default();
        assert!(pool.workers.is_empty());
        let path = PathBuf::from("tests/fixtures/oriented.jpg");
        let (first, release, done) = blocked(&mut pool);
        assert!(pool.submit(path.clone(), || panic!())?.is_none());
        assert_eq!(pool.workers.len(), 1);
        drop(first);
        let (second, release2, done2) = blocked(&mut pool);
        assert_eq!(pool.workers.len(), MAX_WORKERS);
        drop(second);
        assert!(pool.submit(path.clone(), || panic!())?.is_none());

        let (tx, rx) = mpsc::channel();
        let _display = Decoder::spawn(path.clone(), move |e| tx.send(e).is_ok())?;
        assert!(matches!(rx.recv_timeout(TIMEOUT)?, Decoded::Loaded { .. }));
        release.send(())?;
        done.recv_timeout(TIMEOUT)?;
        let (tx, rx) = mpsc::channel();
        let latest = pool.submit(path, move || tx.send(()).unwrap())?.unwrap();
        rx.recv_timeout(TIMEOUT)?;
        assert!(latest.snapshot().is_some());
        release2.send(())?;
        done2.recv_timeout(TIMEOUT)?;
        assert_eq!(pool.workers.len(), MAX_WORKERS);
        for handle in pool.into_workers() {
            handle.join().unwrap();
        }

        Ok(())
    }

    #[test]
    fn completed_images_share_one_worker_and_hold_no_file() -> crate::Result<()> {
        let mut pool = PrefetchPool::default();
        let tmp = tempfile::tempdir()?;
        let mut images = Vec::new();
        let mut threads = std::collections::HashSet::new();
        for i in 0..32 {
            let path = tmp.path().join(format!("{i}.gif"));
            std::fs::copy("tests/fixtures/decode/cycle.gif", &path)?;
            let (tx, rx) = mpsc::channel();
            let job = pool
                .submit(path, move || tx.send(thread::current().id()).unwrap())?
                .unwrap();
            threads.insert(rx.recv_timeout(TIMEOUT)?);
            images.push(job.snapshot().unwrap());
        }

        assert_eq!(threads.len(), 1);
        assert_eq!(images.len(), 32);
        assert_eq!(pool.workers.len(), 1);
        for fd in std::fs::read_dir("/proc/self/fd")? {
            assert!(!std::fs::read_link(fd?.path()).is_ok_and(|p| p.starts_with(tmp.path())));
        }

        let idle = pool.into_workers().next().unwrap();
        idle.join().unwrap();
        Ok(())
    }

    #[test]
    fn promotion_transfers_the_actual_pixels_before_completion() -> crate::Result<()> {
        let mut pool = PrefetchPool::default();
        let path = PathBuf::from("tests/fixtures/checker.png");
        let source = path.clone();
        let (pixels, first) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let job = pool
            .dispatch(
                path,
                Cancel::default(),
                Box::new(move || {
                    let saved = Snapshot::prepare(&source, &Cancel::default())?.unwrap();
                    let super::super::Cached::Raster { first, .. } = &saved.image else {
                        panic!()
                    };
                    pixels.send(first.clone()).unwrap();
                    wait.recv_timeout(TIMEOUT).unwrap();
                    Ok(Some(saved))
                }),
                || {},
            )?
            .unwrap();
        let expected = first.recv_timeout(TIMEOUT)?;
        let (tx, rx) = mpsc::channel();
        let _display = job.activate(move |e| tx.send(e).is_ok())?;
        release.send(())?;
        let Decoded::Loaded { first, .. } = rx.recv_timeout(TIMEOUT)? else {
            panic!()
        };
        assert!(Arc::ptr_eq(&first, &expected));
        Ok(())
    }

    #[test]
    fn superseded_promotion_and_shutdown_do_not_wait_for_decode() -> crate::Result<()> {
        let mut pool = PrefetchPool::default();
        let (job, release, done) = blocked(&mut pool);
        let (tx, rx) = mpsc::channel();
        let display = job.activate(move |e| tx.send(e).is_ok())?;
        let mut retired = RetiredDecoders::default();
        retired.retire(display);
        assert!(matches!(
            rx.recv_timeout(TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));

        // The event sender can drop before the promoted job during early exit.
        let deadline = Instant::now() + TIMEOUT;
        while retired.reap() {
            assert!(
                Instant::now() < deadline,
                "display decoder did not terminate after cancellation"
            );
            thread::yield_now();
        }

        assert!(pool.workers[0].cancel.stopped());
        let (other, release2, done2) = blocked(&mut pool);
        let handles = pool.into_workers().collect::<Vec<_>>();
        assert!(other.cancel.stopped());
        release.send(())?;
        release2.send(())?;
        done.recv_timeout(TIMEOUT)?;
        done2.recv_timeout(TIMEOUT)?;
        for handle in handles {
            handle.join().unwrap();
        }

        Ok(())
    }
}
