// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Deterministic barriers for blocked reads and thread exit.
use std::sync::mpsc;

use super::Direction::*;
use super::tests::TIMEOUT;
use super::tests::test_runtime;
use super::*;
use crate::app::Load;
use crate::app::accept_scan;

// A started task hands its release channel to the test. Cancellation
// alone never opens the gate, simulating a blocked filesystem call.
struct Harness {
    scans: FolderScans,
    _runtime: tokio::runtime::Runtime,
    started: mpsc::Sender<(u64, mpsc::Sender<()>)>,
    entered: mpsc::Receiver<(u64, mpsc::Sender<()>)>,
    done: mpsc::Sender<(u64, Option<Outcome>)>,
    events: mpsc::Receiver<(u64, Option<Outcome>)>,
}

impl Harness {
    fn new() -> Self {
        let runtime = test_runtime();
        let (started, entered) = mpsc::channel();
        let (done, events) = mpsc::channel();
        Self {
            scans: FolderScans::new(Some(runtime.handle().clone())),
            _runtime: runtime,
            started,
            entered,
            done,
            events,
        }
    }

    fn request(&mut self, id: u64, read: impl FnOnce(&AtomicBool) -> Outcome + Send + 'static) {
        let started = self.started.clone();
        let done = self.done.clone();
        self.scans
            .request(Request {
                id,
                read: Box::new(move |flag| {
                    let (tx, rx) = mpsc::channel();
                    started.send((id, tx)).unwrap();
                    rx.recv_timeout(TIMEOUT).unwrap();
                    read(flag)
                }),
                report: Box::new(move |id, result| done.send((id, result)).unwrap()),
            })
            .unwrap();
    }

    fn select(&mut self, id: u64) {
        self.request(id, |_| Ok(Folder::new(Vec::new(), Navigation::default())));
    }

    fn entered(&self, id: u64) -> mpsc::Sender<()> {
        let (actual, tx) = self.entered.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(actual, id);
        tx
    }

    fn complete(&mut self, id: u64, release: mpsc::Sender<()>) -> Option<(u64, Outcome)> {
        release.send(()).unwrap();
        let (actual, result) = self.events.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(actual, id);
        assert_eq!(
            result.is_none(),
            self.scans
                .running
                .iter()
                .find(|s| s.id == id)
                .is_none_or(|s| s.stop.load(Relaxed))
        );
        self.scans.finish(id, result)
    }

    fn full(&mut self) -> (mpsc::Sender<()>, mpsc::Sender<()>) {
        self.select(1);
        let a = self.entered(1);
        self.select(1);
        assert_eq!(self.scans.running.len(), 1);
        self.select(2);
        let b = self.entered(2);
        assert!(!self.scans.pending(1));
        assert!(self.scans.pending(2));
        assert!(self.scans.running[0].stop.load(Relaxed));
        (a, b)
    }

    fn empty(&self) {
        assert!(self.scans.running.is_empty());
        assert!(self.scans.waiting.is_none());
        assert!(self.events.try_recv().is_err());
        assert!(self.entered.try_recv().is_err());
    }
}

#[test]
fn latest_only_with_two_blocked_reads_and_independent_drop() -> r9view::Result<()> {
    let mut h = Harness::new();
    let (a, b) = h.full();
    for id in 3..=102 {
        h.select(id);
        h.select(id);
        assert_eq!(h.scans.running.len(), LIMIT);
        assert_eq!(h.scans.waiting.as_ref().unwrap().id, id);
        assert!(h.scans.pending(id));
        assert!(!h.scans.pending(id - 1));
        assert!(h.entered.try_recv().is_err());
    }

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("only.png");
    fs::File::create(&path)?;
    let (tx, rx) = mpsc::channel();
    let target = dir.path().to_owned();
    let dropped = std::thread::spawn(move || {
        tx.send(Folder::resolve(target).map_err(|e| e.to_string())).unwrap();
    });
    assert_eq!(rx.recv_timeout(TIMEOUT)??.0, path);
    dropped.join().unwrap();
    for _ in 0..3 {
        h.scans.invalidate(102);
        h.select(102);
    }

    assert!(h.complete(1, a).is_none());
    let newest = h.entered(102);
    assert_eq!(h.scans.running.len(), LIMIT);
    assert!(h.scans.waiting.is_none());
    assert!(h.complete(2, b).is_none());
    let (id, folder) = h.complete(102, newest).unwrap();
    assert_eq!(id, 102);
    folder?;
    h.empty();
    Ok(())
}

#[test]
fn queued_move_survives_stale_delivery_and_completes_once() {
    let mut h = Harness::new();
    let (a, b) = h.full();
    h.select(3);
    let mut queued = Some((Next, true));
    let delivery = h.complete(2, b);
    assert!(accept_scan(Some(3), &mut queued, delivery).is_none());
    let newest = h.entered(3);
    assert!(queued.is_some());
    let delivery = h.complete(3, newest);
    assert!(matches!(
        accept_scan(Some(3), &mut queued, delivery),
        Some((Ok(_), Some((Next, true))))
    ));
    assert!(queued.is_none());
    assert!(h.complete(1, a).is_none());
    h.empty();
}

#[test]
fn failed_candidate_keeps_current_request_until_commit() -> r9view::Result<()> {
    let mut h = Harness::new();
    h.select(1);
    let a = h.entered(1);
    let mut source = Load::File;
    let mut folder = Folder::scan(Path::new("tests/fixtures/bounce.gif"))?;
    let missing = Path::new("tests/fixtures/absent.png");
    assert!(r9view::load(missing).is_err());
    assert!(source.retry(missing, Some(&folder)).is_none());
    assert!(h.scans.pending(1));
    let (id, result) = h.complete(1, a).unwrap();
    assert_eq!(id, 1);
    folder = result?;
    assert_eq!(folder.len(), 0);
    h.empty();
    Ok(())
}

#[test]
fn exit_notification_follows_thread_teardown() {
    struct Exit(mpsc::Sender<()>, mpsc::Receiver<()>);
    impl Drop for Exit {
        fn drop(&mut self) {
            self.0.send(()).unwrap();
            self.1.recv_timeout(TIMEOUT).unwrap();
        }
    }

    thread_local! {
        static GUARD:std::cell::RefCell<Option<Exit>>=const{std::cell::RefCell::new(None)};
    }

    let mut h = Harness::new();
    let (teardown, exiting) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    h.request(1, move |_| {
        GUARD.set(Some(Exit(teardown, wait)));
        Ok(Folder::new(Vec::new(), Navigation::default()))
    });
    let a = h.entered(1);
    h.select(2);
    let b = h.entered(2);
    h.select(3);
    a.send(()).unwrap();
    exiting.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(h.scans.running.len(), LIMIT);
    assert!(h.events.try_recv().is_err());
    assert!(h.entered.try_recv().is_err());
    release.send(()).unwrap();
    let (id, result) = h.events.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(id, 1);
    assert!(h.scans.finish(id, result).is_none());
    let c = h.entered(3);
    assert!(h.complete(2, b).is_none());
    assert!(matches!(h.complete(3, c), Some((3, Ok(_)))));
    h.empty();
}

#[test]
fn stale_refresh_cannot_survive_source_commit() {
    let mut h = Harness::new();
    h.select(1);
    let a = h.entered(1);
    for _ in 0..4 {
        h.scans.invalidate(1);
        h.select(1);
        assert!(h.scans.pending(1));
        assert_eq!(h.scans.running.len(), 1);
    }

    // A directory drop commits its own list and needs no new read.
    h.scans.cancel();
    assert!(!h.scans.pending(1));
    assert!(h.complete(1, a).is_none());
    h.empty();
}

#[test]
fn errors_panics_and_spawn_failure_release_capacity() {
    let mut h = Harness::new();
    for id in 1..=3 {
        h.request(id, move |_| {
            if id == 1 {
                panic!("active scan")
            } else {
                Err(io::ErrorKind::PermissionDenied.into())
            }
        });
        let release = h.entered(id);
        let mut queued = Some((Next, false));
        let Some((Err(e), Some((Next, false)))) = accept_scan(Some(id), &mut queued, h.complete(id, release)) else {
            panic!()
        };
        assert!(queued.is_none());
        assert!(!h.scans.pending(id));
        if id == 1 {
            assert!(e.to_string().contains("panicked"));
        } else {
            assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        }
    }

    h.empty();
    h.request(4, |_| panic!("obsolete scan"));
    let a = h.entered(4);
    h.select(5);
    let b = h.entered(5);
    h.select(6);
    h.scans.fail_next = true;
    let (target, Err(e)) = h.complete(4, a).unwrap() else {
        panic!()
    };
    assert_eq!(target, 6);
    assert!(e.to_string().contains("spawn"));
    let mut queued = Some((Previous, false));
    assert!(matches!(
        accept_scan(Some(6), &mut queued, Some((target, Err(e)))),
        Some((Err(_), Some(_)))
    ));
    assert!(queued.is_none());
    assert!(!h.scans.pending(6));
    assert!(h.complete(5, b).is_none());
    h.select(7);
    let last = h.entered(7);
    assert!(matches!(h.complete(7, last), Some((7, Ok(_)))));
    h.empty();
}

#[test]
fn shutdown_stops_both_and_discards_latest() {
    let mut h = Harness::new();
    let (a, b) = h.full();
    h.select(3);
    let stops = h.scans.running.iter().map(|s| s.stop.clone()).collect::<Vec<_>>();
    let workers = h.scans.into_workers().collect::<Vec<_>>();
    assert_eq!(workers.len(), LIMIT);
    assert!(stops.iter().all(|flag| flag.load(Relaxed)));
    a.send(()).unwrap();
    b.send(()).unwrap();
    for worker in workers {
        worker.join().unwrap();
    }

    assert!(h.entered.try_recv().is_err());
}

#[test]
fn cancellation_during_enumeration_stops_before_next_metadata() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    for i in 0..16 {
        fs::File::create(tmp.path().join(format!("{i}.png")))?;
    }

    let calls = std::cell::Cell::new(0);
    let result = Folder::collect(tmp.path(), &Navigation::default(), || {
        calls.set(calls.get() + 1);
        calls.get() == 6
    });
    assert!(matches!(result,Err(e) if e.kind()==io::ErrorKind::Interrupted));
    assert_eq!(calls.get(), 6);
    Ok(())
}
