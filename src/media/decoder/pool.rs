// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Each worker runs one job at a time. Only the owning worker ever sees Media.
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Condvar;
use std::sync::Mutex;
use std::sync::Weak;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread;

use super::Cached;
use super::Cancel;
use super::Decoded;
use super::Decoder;
use super::Display;
use super::Initial;
use super::Media;
use super::Request;
use super::Snapshot;
use crate::config::PREFETCH_LIMIT;

#[cfg(test)]
const MAX_WORKERS: usize = 2;

pub(super) enum Failure {
    Decode { stamp: super::Stamp, message: String },
    Worker(&'static str),
    Cancelled,
}

pub(super) type Outcome = Result<Option<Snapshot>, Failure>;
type Task = Box<dyn FnOnce(&mut Option<Media>) -> Outcome + Send>;
type Notice = Box<dyn FnOnce() + Send>;
type Work = Box<dyn FnOnce() -> Option<Notice> + Send>;
type Wake = Arc<dyn Fn() + Send + Sync>;

// Each assignment has a fresh gate. An old lease cannot wake or cancel a
// later assignment of the same thread. Never run codec or UI callbacks locked.
enum Phase {
    Reading,
    Retained,
    Selected(Box<Display>),
    Displaying,
    Finished,
    Releasing,
    Cancelled,
}

struct State {
    phase: Phase,
    request: Weak<mpsc::SyncSender<Request>>,
}

pub(super) struct Handoff {
    cancel: Cancel,
    state: Mutex<State>,
    changed: Condvar,
    reclaimed: AtomicBool,
}

impl Handoff {
    fn new(cancel: Cancel, phase: Phase) -> Arc<Self> {
        Arc::new(Self {
            cancel,
            state: Mutex::new(State {
                phase,
                request: Weak::new(),
            }),
            changed: Condvar::new(),
            reclaimed: AtomicBool::default(),
        })
    }

    pub(super) fn cancel(&self) {
        self.cancel.stop();
        let mut state = self.state.lock().unwrap();
        let old = std::mem::replace(&mut state.phase, Phase::Cancelled);
        if let Some(request) = state.request.upgrade() {
            let _ = request.try_send(Request::Stop);
        }

        self.changed.notify_one();
        drop(state);
        drop(old);
    }

    fn select(self: &Arc<Self>, path: PathBuf, emit: Emit) -> Result<Decoder, Emit> {
        let mut state = self.state.lock().unwrap();
        if !matches!(state.phase, Phase::Reading | Phase::Retained) {
            return Err(emit);
        }

        let (mut decoder, display) = Decoder::endpoints(path, self.cancel.clone(), emit);
        decoder.promotion = Arc::downgrade(self);
        state.request = Arc::downgrade(decoder.request.as_ref().unwrap());
        state.phase = Phase::Selected(Box::new(display));
        self.changed.notify_one();
        Ok(decoder)
    }

    fn promoted(state: &mut State) -> Option<Display> {
        if matches!(state.phase, Phase::Selected(_))
            && let Phase::Selected(display) = std::mem::replace(&mut state.phase, Phase::Displaying)
        {
            return Some(*display);
        }

        None
    }
}

type Emit = Box<dyn Fn(Decoded) -> bool + Send>;

pub(super) struct Lease {
    gate: Arc<Handoff>,
    pub(super) bytes: usize,
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut state = self.gate.state.lock().unwrap();
        if matches!(state.phase, Phase::Retained) {
            self.gate.cancel.stop();
            state.phase = Phase::Releasing;
            self.gate.changed.notify_one();
        }
    }
}

struct Worker {
    sender: mpsc::SyncSender<Box<dyn FnOnce() + Send>>,
    handle: thread::JoinHandle<()>,
    busy: Arc<AtomicBool>,
    cancel: Cancel,
    gate: Option<Arc<Handoff>>,
}

impl Worker {
    fn spawn() -> std::io::Result<Self> {
        let (sender, jobs) = mpsc::sync_channel::<Box<dyn FnOnce() + Send>>(1);
        let handle = thread::Builder::new().name("image-decode".into()).spawn(move || {
            while let Ok(work) = jobs.recv() {
                work();
            }
        })?;
        Ok(Self {
            sender,
            handle,
            busy: Arc::default(),
            cancel: Cancel::default(),
            gate: None,
        })
    }

    fn start(&mut self, gate: Arc<Handoff>, work: Work, wake: Wake) -> std::io::Result<()> {
        self.cancel = gate.cancel.clone();
        self.gate = Some(gate);
        self.busy.store(true, Ordering::Release);
        let running = self.busy.clone();
        let task = move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
            if result.is_err() {
                eprintln!("image worker panicked");
            }

            // The closure and its thread-local codec have been dropped.
            running.store(false, Ordering::Release);
            if let Ok(Some(notify)) = result {
                notify();
            }

            wake();
        };
        if self.sender.try_send(Box::new(task)).is_err() {
            self.busy.store(false, Ordering::Release);
            return Err(std::io::Error::other("image worker unavailable"));
        }

        Ok(())
    }

    fn idle(&self) -> bool {
        !self.busy.load(Ordering::Acquire)
    }
}

/// One shared set of reusable display and speculative workers.
pub struct DecoderPool {
    workers: Vec<Worker>,
    closing: Vec<thread::JoinHandle<()>>,
    shutdown: Cancel,
    normal: usize,
    #[cfg(test)]
    before_idle: Option<Notice>,
    wake: Wake,
}

/// Backwards-compatible name for callers submitting speculative jobs.
pub type PrefetchPool = DecoderPool;

impl Default for DecoderPool {
    fn default() -> Self {
        Self::new(PREFETCH_LIMIT, || {})
    }
}

impl DecoderPool {
    pub fn new(count: usize, wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            workers: Vec::new(),
            closing: Vec::new(),
            shutdown: Cancel::default(),
            #[cfg(test)]
            before_idle: None,
            normal: (count.min(PREFETCH_LIMIT) + 1).max(2),
            wake: Arc::new(wake),
        }
    }

    /// Collect finished threads without discarding reusable display capacity.
    pub fn reap_finished(&mut self) {
        self.closing.retain(|w| !w.is_finished());
    }

    /// Close surplus mailboxes only after display has had first choice.
    /// Keep counting and scheduling another wake even for a thread that
    /// exits during this pass. The next pass collects it before retrying.
    pub fn trim_idle(&mut self) -> bool {
        while self.workers.len() > self.normal {
            let Some(i) = self.workers.iter().position(Worker::idle) else {
                break;
            };
            self.closing.push(self.workers.swap_remove(i).handle);
        }

        !self.closing.is_empty()
    }

    pub fn reap(&mut self) -> bool {
        self.reap_finished();
        self.trim_idle()
    }

    fn slot(&mut self, display: bool) -> std::io::Result<Option<&mut Worker>> {
        if let Some(i) = self.workers.iter().position(Worker::idle) {
            return Ok(Some(&mut self.workers[i]));
        }

        self.reap_finished();
        let used = self.workers.len() + self.closing.len();
        if used >= self.normal {
            let cancelling = self.cancelling();
            if used > self.normal || !cancelling || !display {
                // A draining worker can become idle between the first scan
                // and the spare check. Only the UI can assign an idle slot.
                return Ok(self.workers.iter_mut().find(|worker| worker.idle()));
            }
        }

        self.workers.push(Worker::spawn()?);
        Ok(self.workers.last_mut())
    }

    pub fn promote(
        &mut self, job: PrefetchJob, emit: impl Fn(Decoded) -> bool + Send + 'static,
    ) -> std::io::Result<Decoder> {
        let mut job = job;
        self.try_promote(&mut job, emit)
    }

    /// Leave the receiver with the caller until a display slot is reserved.
    pub fn try_promote(
        &mut self, job: &mut PrefetchJob, emit: impl Fn(Decoded) -> bool + Send + 'static,
    ) -> std::io::Result<Decoder> {
        job.select(Some(self), Box::new(emit))
    }

    /// Return WouldBlock so the event loop can keep only its latest target.
    pub fn display(
        &mut self, path: PathBuf, saved: Option<Snapshot>, emit: impl Fn(Decoded) -> bool + Send + 'static,
    ) -> std::io::Result<Decoder> {
        self.schedule(path, Ok(saved), Box::new(emit))
    }

    fn schedule(&mut self, path: PathBuf, mut outcome: Outcome, emit: Emit) -> std::io::Result<Decoder> {
        if let Ok(Some(saved)) = outcome {
            if let Some(lease) = &saved.lease {
                return match lease.gate.select(path.clone(), emit) {
                    Ok(decoder) => Ok(decoder),
                    Err(emit) => {
                        let mut saved = saved;
                        saved.release();
                        self.schedule(path, Ok(Some(saved)), emit)
                    }
                };
            }

            outcome = Ok(Some(saved));
        }

        self.assign(path, emit, || outcome)
    }

    fn assign(&mut self, path: PathBuf, emit: Emit, take: impl FnOnce() -> Outcome) -> std::io::Result<Decoder> {
        let wake = self.wake.clone();
        let worker = self.slot(true)?.ok_or(std::io::ErrorKind::WouldBlock)?;
        let outcome = take();
        let gate = Handoff::new(Cancel::default(), Phase::Displaying);
        let (mut decoder, display) = Decoder::endpoints(path, gate.cancel.clone(), emit);
        decoder.promotion = Arc::downgrade(&gate);
        gate.state.lock().unwrap().request = Arc::downgrade(decoder.request.as_ref().unwrap());
        worker.start(
            gate.clone(),
            Box::new(move || {
                let _guard = gate;
                display.run(Initial::Promoted(outcome));
                None
            }),
            wake,
        )?;
        Ok(decoder)
    }

    pub fn submit(
        &mut self, path: PathBuf, notify: impl FnOnce() + Send + 'static,
    ) -> std::io::Result<Option<PrefetchJob>> {
        let cancel = Cancel::default();
        let stop = cancel.clone();
        let source = path.clone();
        self.dispatch(
            path,
            cancel,
            Box::new(move |local| Snapshot::speculate(&source, &stop, local)),
            notify,
        )
    }

    fn dispatch(
        &mut self, path: PathBuf, cancel: Cancel, decode: Task, notify: impl FnOnce() + Send + 'static,
    ) -> std::io::Result<Option<PrefetchJob>> {
        let mut draining = 0;
        let mut parked = 0;
        for worker in &self.workers {
            if !worker.idle() && worker.cancel.stopped() {
                draining += 1;
            }

            if !worker.idle()
                && let Some(gate) = &worker.gate
            {
                match gate.state.lock().unwrap().phase {
                    Phase::Reading | Phase::Releasing => return Ok(None),
                    Phase::Retained => parked += 1,
                    _ => {}
                }
            }
        }

        // Reserve one normal slot for display, even for library callers
        // that have no directory plan limiting their speculative submissions.
        if draining >= 2 || parked >= self.normal - 1 {
            return Ok(None);
        }

        let shutdown = self.shutdown.clone();
        let wake = self.wake.clone();
        #[cfg(test)]
        let barrier = self.before_idle.take();
        let Some(worker) = self.slot(false)? else {
            return Ok(None);
        };
        let (tx, receiver) = mpsc::sync_channel(1);
        let gate = Handoff::new(cancel.clone(), Phase::Reading);
        let target = path.clone();
        let control = gate.clone();
        let job = move || {
            // Media contains a non-Send iterator. It never enters a message.
            let mut local = None;
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode(&mut local)))
                .unwrap_or_else(|_| Err(Failure::Worker("prefetch decoder panicked")));
            let mut state = control.state.lock().unwrap();
            if let Some(display) = Handoff::promoted(&mut state) {
                drop(state);
                notify();
                display.present(Initial::Promoted(result), local);
                return None;
            }

            if control.cancel.stopped() {
                drop(state);
                return Some(Box::new(notify) as Notice);
            }

            let mut result = result;
            if let Some(media) = &local
                && let Ok(Some(saved)) = &mut result
            {
                saved.lease = Some(Lease {
                    gate: control.clone(),
                    bytes: saved.estimate(media),
                });
                state.phase = Phase::Retained;
            } else {
                state.phase = Phase::Finished;
            }

            let parked = matches!(state.phase, Phase::Retained);
            let resume = result
                .as_ref()
                .ok()
                .and_then(Option::as_ref)
                .filter(|_| parked)
                .map(|saved| (saved.stamp, saved.info.clone()));
            let delivered = tx.try_send(result);
            drop(state);
            if delivered.is_err() || !parked {
                return Some(Box::new(notify) as Notice);
            }

            notify();
            {
                let mut state = control.state.lock().unwrap();
                while matches!(state.phase, Phase::Retained) {
                    state = control.changed.wait(state).unwrap();
                }

                if let Some(display) = Handoff::promoted(&mut state) {
                    drop(state);
                    let (stamp, info) = resume.unwrap();
                    let saved = Snapshot {
                        stamp,
                        info,
                        image: Cached::raster(local.as_ref().unwrap()),
                        lease: None,
                    };
                    display.present(Initial::Snapshot(saved), local);
                }
            }
            None
        };
        #[cfg(test)]
        let job = move || {
            let notice = job();
            if let Some(barrier) = barrier {
                barrier();
            }
            notice
        };
        worker.start(gate.clone(), Box::new(job), wake)?;
        Ok(Some(PrefetchJob {
            path: target,
            cancel,
            shutdown,
            receiver,
            gate,
            owned: true,
        }))
    }

    pub fn cancelling(&self) -> bool {
        self.workers
            .iter()
            .any(|worker| !worker.idle() && worker.cancel.stopped())
    }

    /// Mark the assignment, not the slot. A newer destination can use the
    /// same pending release without evicting another neighbor on every wake.
    pub fn reclaim<'a>(
        &self, candidates: impl Iterator<Item = &'a mut Snapshot>, active: &mut Option<(u64, PrefetchJob)>,
    ) {
        if self.can_display()
            || self
                .workers
                .iter()
                .any(|w| w.gate.as_ref().is_some_and(|g| g.reclaimed.load(Ordering::Relaxed)))
        {
            return;
        }

        for saved in candidates {
            if let Some(lease) = saved.lease.take() {
                lease.gate.reclaimed.store(true, Ordering::Relaxed);
                drop(lease);
                return;
            }
        }

        if let Some((_, job)) =
            active.take_if(|(_, j)| matches!(j.gate.state.lock().unwrap().phase, Phase::Reading | Phase::Retained))
        {
            job.gate.reclaimed.store(true, Ordering::Relaxed);
        }
    }

    pub fn can_display(&self) -> bool {
        self.has_idle()
            || !self.full()
            || (self.workers.len() + self.closing.len() == self.normal && self.cancelling())
    }

    pub fn full(&self) -> bool {
        self.workers.len() + self.closing.len() >= self.normal
    }

    pub fn has_idle(&self) -> bool {
        self.workers.iter().any(Worker::idle)
    }

    pub fn into_workers(mut self) -> impl Iterator<Item = thread::JoinHandle<()>> {
        self.stop();
        let handles = std::mem::take(&mut self.workers).into_iter().map(|w| w.handle);
        handles.chain(std::mem::take(&mut self.closing))
    }

    fn stop(&self) {
        self.shutdown.stop();
        for worker in &self.workers {
            worker.cancel.stop();
            if let Some(gate) = &worker.gate {
                gate.cancel();
            }
        }
    }
}

impl Drop for DecoderPool {
    fn drop(&mut self) {
        self.stop();
    }
}

pub struct PrefetchJob {
    path: PathBuf,
    cancel: Cancel,
    shutdown: Cancel,
    receiver: mpsc::Receiver<Outcome>,
    gate: Arc<Handoff>,
    owned: bool,
}

impl Drop for PrefetchJob {
    fn drop(&mut self) {
        if self.owned {
            self.gate.cancel();
        }
    }
}

impl PrefetchJob {
    fn cancelled(&self) -> bool {
        self.cancel.stopped() || self.shutdown.stopped()
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn snapshot(mut self) -> Option<Snapshot> {
        let saved = self.receiver.try_recv().ok()?.ok()?;
        self.owned = false;
        saved.filter(|_| !self.cancelled())
    }

    pub fn activate(mut self, emit: impl Fn(Decoded) -> bool + Send + 'static) -> std::io::Result<Decoder> {
        self.select(None, Box::new(emit))
    }

    fn select(&mut self, pool: Option<&mut DecoderPool>, emit: Emit) -> std::io::Result<Decoder> {
        if self.cancelled() {
            return Ok(Decoder::endpoints(self.path.clone(), Cancel::default(), emit).0);
        }

        let emit = match self.gate.select(self.path.clone(), emit) {
            Ok(decoder) => {
                self.owned = false;
                return Ok(decoder);
            }
            Err(emit) => emit,
        };
        let path = self.path.clone();
        let mut take = || {
            self.owned = false;
            self.receiver
                .try_recv()
                .unwrap_or(Err(Failure::Worker("prefetch worker stopped")))
        };
        if let Some(pool) = pool {
            pool.assign(path, emit, take)
        } else {
            Decoder::start(path, Initial::Promoted(take()), emit)
        }
    }
}

pub(super) fn resume(
    path: PathBuf, mut saved: Snapshot, emit: impl Fn(Decoded) -> bool + Send + 'static,
) -> std::io::Result<Decoder> {
    if let Some(lease) = saved.lease.take() {
        match lease.gate.select(path.clone(), Box::new(emit)) {
            Ok(decoder) => return Ok(decoder),
            Err(emit) => return Decoder::start(path, Initial::Snapshot(saved), emit),
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;
    use std::time::Instant;

    use super::*;
    use crate::decoder::RetiredDecoders;

    const TIMEOUT: Duration = Duration::from_secs(5);

    #[test]
    fn panic_during_live_and_in_flight_promotion_reports_display_failure() -> crate::Result<()> {
        use super::super::FAULT;
        use super::super::Fault;
        use super::super::tests::GIF;
        use super::super::tests::events;
        use super::super::tests::failure;

        let mut pool = DecoderPool::default();
        let job = completed(&mut pool, GIF)?;
        let saved = job.snapshot().unwrap();
        assert!(saved.live_bytes() > 0);
        let (emit, rx) = events();
        FAULT.set(Some(Fault::Promote));
        let _retained = pool.display(GIF.into(), Some(saved), emit)?;
        failure(rx, GIF, false)?;

        let (job, release, finished) = blocked(&mut pool);
        let (emit, rx) = events();
        FAULT.set(Some(Fault::Promote));
        let _in_flight = pool.promote(job, emit)?;
        release.send(())?;
        finished.recv_timeout(TIMEOUT)?;
        failure(rx, "blocked", false)?;
        Ok(())
    }

    #[test]
    fn panic_speculating_only_surfaces_when_selected() -> crate::Result<()> {
        let mut pool = DecoderPool::default();
        for selected in [false, true] {
            let (tx, rx) = mpsc::channel();
            let job = pool
                .dispatch(
                    "bad".into(),
                    Cancel::default(),
                    Box::new(|_| panic!("codec")),
                    move || tx.send(()).unwrap(),
                )?
                .unwrap();
            rx.recv_timeout(TIMEOUT)?;
            if selected {
                let Decoded::Failed(message) = promote(job)? else {
                    panic!()
                };
                assert!(message.contains("prefetch decoder panicked"));
            } else {
                assert!(job.snapshot().is_none());
            }
        }

        Ok(())
    }

    #[test]
    fn retained_streams_advance_on_their_original_worker() -> crate::Result<()> {
        use crate::media::animation::trace;
        for ext in ["gif", "apng", "webp", "avifs", "jxl"] {
            let path = PathBuf::from(format!("tests/fixtures/decode/cycle.{ext}"));
            let (crate::formats::Prepared::Raster(mut reference), _) =
                super::super::read(&path, "reference", &Cancel::default())?
            else {
                panic!()
            };
            let (mut clock, mut stream) = reference.animation.take().unwrap();
            let now = Instant::now();
            clock.start(now);
            let second = clock.advance(clock.deadline().unwrap()).unwrap();
            clock.supply(stream.read_next()?.unwrap());
            let third = clock.advance(clock.deadline().unwrap()).unwrap();
            let mut pool = DecoderPool::new(1, || {});
            let (events, log) = mpsc::channel();
            let (done, ready) = mpsc::channel();
            let cancel = Cancel::default();
            let stop = cancel.clone();
            let source = path.clone();
            let job = pool
                .dispatch(
                    path.clone(),
                    cancel,
                    Box::new(move |local| {
                        trace::SINK.set(Some(events));
                        Snapshot::speculate(&source, &stop, local)
                    }),
                    move || done.send(thread::current().id()).unwrap(),
                )?
                .unwrap();
            let owner = ready.recv_timeout(TIMEOUT)?;
            let saved = job.snapshot().unwrap();
            assert!(saved.live_bytes() > 0);
            for event in ["open", "stream", "frame", "frame"] {
                assert_eq!(log.recv_timeout(TIMEOUT)?, (event, owner));
            }

            let (tx, rx) = mpsc::channel();
            let mut display = pool.display(path, Some(saved), move |e| tx.send(e).is_ok())?;
            let Decoded::Loaded {
                first,
                playback: Some(mut playback),
                ..
            } = rx.recv_timeout(TIMEOUT)?
            else {
                panic!("{ext}")
            };
            assert_eq!(first, reference.first);
            playback.start(now);
            assert_eq!(playback.advance(playback.deadline().unwrap()).unwrap(), second);
            assert!(log.try_recv().is_err());
            display.request_next()?;
            let Decoded::Next(Some(frame)) = rx.recv_timeout(TIMEOUT)? else {
                panic!("{ext}")
            };
            playback.supply(frame);
            assert_eq!(playback.advance(playback.deadline().unwrap()).unwrap(), third);
            assert_eq!(playback.deadline(), clock.deadline());
            assert_eq!(log.recv_timeout(TIMEOUT)?, ("frame", owner));
            assert_eq!(pool.workers.len(), 1);
            display.shutdown();
            assert_eq!(log.recv_timeout(TIMEOUT)?, ("drop", owner));
            assert!(log.try_recv().is_err());
            for handle in pool.into_workers() {
                handle.join().unwrap();
            }
        }

        Ok(())
    }

    #[test]
    fn retained_worker_rechecks_replacement_and_removal() -> crate::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("candidate.gif");
        let mut pool = DecoderPool::new(1, || {});
        for replace in [true, false] {
            std::fs::copy("tests/fixtures/decode/cycle.gif", &path)?;
            let job = completed(&mut pool, path.to_str().unwrap())?;
            let replacement = dir.path().join("new.png");
            if replace {
                std::fs::copy("tests/fixtures/checker.png", &replacement)?;
                std::fs::rename(&replacement, &path)?;
            } else {
                std::fs::remove_file(&path)?;
            }

            // Completion is queued, but the event loop has not consumed it.
            let (tx, rx) = mpsc::channel();
            let mut display = pool.promote(job, move |e| tx.send(e).is_ok())?;
            match rx.recv_timeout(TIMEOUT)? {
                Decoded::Loaded {
                    playback: None, first, ..
                } if replace => assert_eq!(*first, image::open("tests/fixtures/checker.png")?.to_rgba8()),
                Decoded::Failed(_) if !replace => {}
                _ => panic!("stale animation"),
            }

            display.shutdown();
            assert!(rx.try_recv().is_err());
        }

        for handle in pool.into_workers() {
            handle.join().unwrap();
        }
        Ok(())
    }

    #[test]
    fn published_outcome_survives_display_backpressure() -> crate::Result<()> {
        for kind in ["jpg", "svg", "error", "replace", "cancel"] {
            let tmp = tempfile::tempdir()?;
            let path = tmp.path().join("test");
            match kind {
                "jpg" | "cancel" => {
                    std::fs::copy("tests/fixtures/oriented.jpg", &path)?;
                }
                "svg" => {
                    std::fs::copy("tests/fixtures/formats/embedded.svg", &path)?;
                }
                _ => std::fs::write(&path, b"broken")?,
            }

            let (wake, idle) = mpsc::channel();
            let mut pool = DecoderPool::new(1, move || {
                let _ = wake.send(());
            });
            let (release, hold) = mpsc::channel();
            pool.slot(true)?.unwrap().start(
                Handoff::new(Cancel::default(), Phase::Displaying),
                Box::new(move || {
                    hold.recv_timeout(TIMEOUT).unwrap();
                    None
                }),
                Arc::new(|| {}),
            )?;
            let (published, wait) = mpsc::channel();
            let (resume, blocked) = mpsc::channel();
            pool.before_idle = Some(Box::new(move || {
                published.send(()).unwrap();
                blocked.recv_timeout(TIMEOUT).unwrap();
            }));
            let (ready, notice) = mpsc::channel();
            let (pixels, probe) = mpsc::channel();
            let (trace, events) = mpsc::channel();
            let cancel = Cancel::default();
            let stop = cancel.clone();
            let source = path.clone();
            let mut job = pool
                .dispatch(
                    path.clone(),
                    cancel,
                    Box::new(move |local| {
                        crate::animation::trace::SINK.set(Some(trace));
                        let result = Snapshot::speculate(&source, &stop, local);
                        if kind == "cancel"
                            && let Ok(Some(saved)) = &result
                            && let Cached::Raster { first, .. } = &saved.image
                        {
                            pixels.send(Arc::downgrade(first)).unwrap();
                        }

                        if let Err(Failure::Decode { stamp, .. }) = result {
                            return Err(Failure::Decode {
                                stamp,
                                message: "original failure".into(),
                            });
                        }

                        result
                    }),
                    move || ready.send(()).unwrap(),
                )?
                .unwrap();
            wait.recv_timeout(TIMEOUT)?;
            assert_eq!(events.recv_timeout(TIMEOUT)?.0, "open");
            assert!(notice.try_recv().is_err());
            for _ in 0..3 {
                assert!(
                    pool.try_promote(&mut job, |_| panic!())
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
                );
                assert!(job.owned);
            }

            if kind == "replace" {
                std::fs::copy("tests/fixtures/oriented.jpg", &path)?;
            }

            if kind == "cancel" {
                let gate = job.gate.clone();
                let first = probe.recv_timeout(TIMEOUT)?;
                assert!(first.upgrade().is_some());
                drop(job);
                assert!(first.upgrade().is_none());
                assert!(gate.cancel.stopped());
                resume.send(())?;
            } else {
                resume.send(())?;
                idle.recv_timeout(TIMEOUT)?;
                notice.recv_timeout(TIMEOUT)?;
                let (tx, rx) = mpsc::channel();
                let mut display = pool.try_promote(&mut job, move |e| tx.send(e).is_ok())?;
                assert!(!job.owned);
                match rx.recv_timeout(TIMEOUT)? {
                    Decoded::Loaded { .. } if matches!(kind, "jpg" | "replace") => {}
                    Decoded::SvgReady(_) if kind == "svg" => {}
                    Decoded::Failed(msg) if kind == "error" => assert!(msg.ends_with("original failure")),
                    _ => panic!("{kind}"),
                }

                display.shutdown();
                if kind == "replace" {
                    assert_eq!(events.recv_timeout(TIMEOUT)?.0, "open");
                }

                assert!(events.try_recv().is_err());
            }

            release.send(())?;
            for worker in pool.into_workers() {
                worker.join().unwrap();
            }
        }

        Ok(())
    }

    #[test]
    fn reclaim_parked_worker_despite_two_stalled_cancellations() -> crate::Result<()> {
        for count in [2, 3] {
            let (wake, idle) = mpsc::channel();
            let mut pool = DecoderPool::new(count, move || {
                let _ = wake.send(());
            });
            let gif = "tests/fixtures/decode/cycle.gif";
            let (tx, rx) = mpsc::channel();
            let current = pool.display(gif.into(), None, move |e| tx.send(e).is_ok())?;
            assert!(matches!(rx.recv_timeout(TIMEOUT)?, Decoded::Loaded { .. }));
            let mut saved = Vec::new();
            for _ in 1..count {
                saved.push(completed(&mut pool, gif)?.snapshot().unwrap());
            }

            let mut holds = vec![];
            for _ in 0..2 {
                let (release, wait) = mpsc::channel();
                let gate = Handoff::new(Cancel::default(), Phase::Displaying);
                pool.slot(true)?.unwrap().start(
                    gate.clone(),
                    Box::new(move || {
                        wait.recv_timeout(TIMEOUT).unwrap();
                        None
                    }),
                    Arc::new(|| {}),
                )?;
                gate.cancel();
                holds.push(release);
            }

            assert_eq!(pool.workers.len(), count + 2);
            assert!(!pool.can_display());
            let bytes = saved.last().unwrap().bytes();
            for _ in 0..64 {
                pool.reclaim(saved.iter_mut().rev(), &mut None);
            }

            assert_eq!(saved.last().unwrap().bytes(), bytes);
            assert_eq!(saved.iter().filter(|s| s.live_bytes() > 0).count(), count - 2);
            idle.recv_timeout(TIMEOUT)?;
            let (tx, rx) = mpsc::channel();
            let latest = pool.display("tests/fixtures/oriented.jpg".into(), None, move |e| tx.send(e).is_ok())?;
            assert!(matches!(
                rx.recv_timeout(TIMEOUT)?,
                Decoded::Loaded { playback: None, .. }
            ));
            assert!(!current.cancel.stopped());
            assert!(pool.workers.len() + pool.closing.len() <= count + 2);
            drop(latest);
            drop(current);
            for release in holds {
                release.send(())?;
            }

            for handle in pool.into_workers() {
                handle.join().unwrap();
            }
        }

        Ok(())
    }

    #[test]
    fn finished_spare_counts_until_next_display_pass() -> crate::Result<()> {
        let mut pool = DecoderPool::new(1, || {});
        let mut holds = Vec::new();
        for i in 0..3 {
            if i == 2 {
                pool.workers[0].cancel.stop();
            }

            let (release, wait) = mpsc::channel();
            holds.push(release);
            pool.slot(true)?.unwrap().start(
                Handoff::new(Cancel::default(), Phase::Displaying),
                Box::new(move || {
                    wait.recv_timeout(TIMEOUT).unwrap();
                    None
                }),
                Arc::new(|| {}),
            )?;
        }

        let spare = pool.workers[2].handle.thread().id();
        holds.pop().unwrap().send(())?;
        let deadline = Instant::now() + TIMEOUT;
        while !pool.has_idle() {
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }

        pool.reap_finished();
        assert_eq!(pool.slot(true)?.unwrap().handle.thread().id(), spare);
        assert_eq!(pool.workers.len(), 3);
        assert!(pool.closing.is_empty());
        assert!(pool.trim_idle());
        assert_eq!(pool.workers.len(), 2);
        while !pool.closing[0].is_finished() {
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }

        assert!(!pool.can_display());
        assert!(pool.trim_idle());
        pool.reap_finished();
        assert!(pool.can_display());
        let (tx, rx) = mpsc::channel();
        let next = pool.display("tests/fixtures/oriented.jpg".into(), None, move |event| {
            tx.send(event).is_ok()
        })?;
        assert!(matches!(rx.recv_timeout(TIMEOUT)?, Decoded::Loaded { .. }));
        assert_eq!(pool.workers.len(), 3);
        drop(next);
        for release in holds {
            release.send(())?;
        }

        for worker in pool.into_workers() {
            worker.join().unwrap();
        }

        Ok(())
    }

    #[test]
    fn normal_and_spare_limits_include_draining_workers() -> crate::Result<()> {
        for count in 0..=PREFETCH_LIMIT {
            let mut pool = DecoderPool::new(count, || {});
            let normal = (count + 1).max(2);
            let mut holds = Vec::new();
            let (tx, rx) = mpsc::channel();
            for i in 0..=normal {
                if i == normal {
                    assert!(pool.slot(true)?.is_none());
                    pool.workers[0].cancel.stop();
                    assert!(pool.slot(false)?.is_none());
                }

                let (release, wait) = mpsc::channel();
                holds.push(release);
                let ready = tx.clone();
                pool.slot(true)?.unwrap().start(
                    Handoff::new(Cancel::default(), Phase::Displaying),
                    Box::new(move || {
                        ready.send(()).unwrap();
                        wait.recv_timeout(TIMEOUT).unwrap();
                        None
                    }),
                    Arc::new(|| {}),
                )?;
                rx.recv_timeout(TIMEOUT)?;
            }

            assert_eq!(pool.workers.len(), normal + 1);
            for _ in 0..100 {
                assert!(
                    pool.display("busy".into(), None, |_| panic!())
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
                );
            }

            holds.remove(0).send(())?;
            let deadline = Instant::now() + TIMEOUT;
            while pool.workers.len() > normal || pool.reap() {
                pool.reap();
                assert!(Instant::now() < deadline);
                thread::yield_now();
            }

            assert_eq!(pool.workers.len(), normal);
            for release in holds {
                release.send(())?;
            }

            for handle in pool.into_workers() {
                handle.join().unwrap();
            }
        }

        Ok(())
    }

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
        let mut pool = PrefetchPool::new(1, || {});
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
                Box::new(move |_| {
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
        let mut pool = PrefetchPool::new(1, || {});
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
            let mut saved = job.snapshot().unwrap();
            saved.release();
            let deadline = Instant::now() + TIMEOUT;
            while !pool.has_idle() {
                assert!(Instant::now() < deadline);
                thread::yield_now();
            }

            images.push(saved);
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
                Box::new(move |_| {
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
        let mut pool = PrefetchPool::new(1, || {});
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
