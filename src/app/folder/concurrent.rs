// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Deterministic barriers for blocked reads and worker reuse.
use std::sync::mpsc;

use super::Direction::*;
use super::tests::TIMEOUT;
use super::*;
use crate::app::accept_scan;

// A started task hands its release channel to the test. Cancellation
// alone never opens the gate, simulating a blocked filesystem call.
struct Harness {
    scans: FolderScans,
    started: mpsc::Sender<(u64, mpsc::Sender<()>)>,
    entered: mpsc::Receiver<(u64, mpsc::Sender<()>)>,
    done: mpsc::Sender<(u64, Option<Outcome>)>,
    events: mpsc::Receiver<(u64, Option<Outcome>)>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        crate::app::finish_reads(std::mem::take(&mut self.scans).into_workers(), TIMEOUT);
    }
}

impl Harness {
    fn new() -> Self {
        let (started, entered) = mpsc::channel();
        let (done, events) = mpsc::channel();
        Self {
            scans: FolderScans::default(),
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
                .running()
                .find(|s| s.id == id)
                .is_none_or(|s| s.stop.load(Relaxed))
        );
        self.scans.finish(id, result)
    }

    fn full(&mut self) -> (mpsc::Sender<()>, mpsc::Sender<()>) {
        self.select(1);
        let a = self.entered(1);
        self.select(1);
        assert_eq!(self.scans.workers.len(), 1);
        self.select(2);
        let b = self.entered(2);
        assert!(!self.scans.pending(1));
        assert!(self.scans.pending(2));
        assert!(self.scans.workers[0].running.as_ref().unwrap().stop.load(Relaxed));
        (a, b)
    }

    fn empty(&self) {
        assert!(self.scans.running().next().is_none());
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
        assert_eq!(h.scans.workers.len(), LIMIT);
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
    assert_eq!(h.scans.workers.len(), LIMIT);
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
    use crate::app::Decoded;
    use crate::app::Prefetch;
    use crate::app::Replacement;
    use crate::app::Source;

    for succeeds in [false, true] {
        let mut h = Harness::new();
        let mut pool = Prefetch::default();
        let (tx, rx) = mpsc::channel();
        let first = Source::begin(&mut pool, "tests/fixtures/bounce.gif".into(), 1, move |event| {
            tx.send(event).is_ok()
        })?;
        assert!(matches!(rx.recv_timeout(TIMEOUT)?, Decoded::Loaded { .. }));
        let displayed = first.path.clone();
        let mut current = Some(first);
        h.request(1, move |flag| Folder::scan_until(&displayed, flag));
        let release = h.entered(1);
        let mut queued = Some((Next, false));
        let path = if succeeds {
            "tests/fixtures/checker.png"
        } else {
            "tests/fixtures/absent.png"
        };
        let (tx, rx) = mpsc::channel();
        let candidate = Source::begin(&mut pool, path.into(), 2, move |event| tx.send(event).is_ok())?;
        assert!(h.scans.pending(1));
        let ready = match rx.recv_timeout(TIMEOUT)? {
            Decoded::Loaded { .. } => Ok(()),
            Decoded::Failed(reason) => Err(reason.into()),
            _ => panic!("unexpected candidate event"),
        };
        let result = candidate.commit(&mut current, &mut h.scans, &mut queued, ready);
        match &result {
            Replacement::Committed(Some(previous)) if succeeds => assert_eq!(previous.id, 1),
            Replacement::Rejected(candidate, _) if !succeeds => assert_eq!(candidate.id, 2),
            _ => panic!("unexpected source transition"),
        }

        let id = current.as_ref().unwrap().id;
        assert_eq!(id, if succeeds { 2 } else { 1 });
        assert_eq!(h.scans.pending(1), !succeeds);
        assert_eq!(queued.is_some(), !succeeds);
        let delivery = h.complete(1, release);
        let accepted = accept_scan(Some(id), &mut queued, delivery);
        if succeeds {
            assert!(accepted.is_none());
        } else {
            let Some((Ok(folder), Some((Next, false)))) = accepted else {
                panic!("lost the original navigation request")
            };
            assert!(folder.contains(&current.as_ref().unwrap().path));
        }

        assert!(queued.is_none());
        drop(result);
        drop(current);
        join_workers(pool.into_workers().collect());

        h.empty();
    }

    Ok(())
}

#[test]
fn sequential_reads_reuse_one_idle_thread() {
    let mut h = Harness::new();
    assert!(h.scans.workers.is_empty());
    let (tx, rx) = mpsc::channel();
    let mut owner = None;
    for id in 1..=12 {
        let tx = tx.clone();
        h.request(id, move |stop| {
            assert!(!stop.load(Relaxed));
            tx.send(std::thread::current().id()).unwrap();
            Ok(Folder::new(Vec::new(), Navigation::default()))
        });
        let release = h.entered(id);
        assert_eq!(h.scans.workers.len(), 1);
        assert!(matches!(h.complete(id, release), Some((_, Ok(_)))));
        let thread = rx.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(*owner.get_or_insert(thread), thread);
        h.empty();
    }
}

#[test]
fn reused_slot_accepts_only_after_delivery() {
    let mut h = Harness::new();
    let (a, b) = h.full();
    let ids = h
        .scans
        .workers
        .iter()
        .map(|w| w.handle.thread().id())
        .collect::<Vec<_>>();
    h.select(3);
    a.send(()).unwrap();
    let (id, result) = h.events.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(id, 1);
    assert_eq!(h.scans.workers.len(), LIMIT);
    assert!(h.entered.try_recv().is_err());
    assert!(h.scans.finish(id, result).is_none());
    let c = h.entered(3);
    assert!(h.complete(2, b).is_none());
    assert!(matches!(h.complete(3, c), Some((3, Ok(_)))));
    h.empty();
    h.select(4);
    let d = h.entered(4);
    assert!(matches!(h.complete(4, d), Some((4, Ok(_)))));
    assert_eq!(
        ids,
        h.scans
            .workers
            .iter()
            .map(|w| w.handle.thread().id())
            .collect::<Vec<_>>()
    );
    h.empty();
}

#[test]
fn publication_bridges_worker_return_and_a_panicking_sink() {
    let mut h = Harness::new();
    let (release, wait) = mpsc::channel();
    let (posted, report) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    h.scans
        .request(Request {
            id: 1,
            read: Box::new(move |_| {
                tx.send(std::thread::current().id()).unwrap();
                Ok(Folder::new(Vec::new(), Navigation::default()))
            }),
            report: Box::new(move |id, result| {
                posted.send((id, result)).unwrap();
                wait.recv_timeout(TIMEOUT).unwrap();
                panic!("notification sink failed after publication");
            }),
        })
        .unwrap();
    let owner = rx.recv_timeout(TIMEOUT).unwrap();
    let (id, old) = report.recv_timeout(TIMEOUT).unwrap();
    h.scans.invalidate(1);
    h.select(1);
    h.select(1);
    assert!(h.scans.finish(id, old).is_none());
    assert!(h.scans.waiting.is_none());
    assert_eq!(h.scans.workers.len(), 1);
    assert!(h.entered.try_recv().is_err());
    release.send(()).unwrap();
    let follow_up = h.entered(id);
    assert!(matches!(h.complete(id, follow_up), Some((1, Ok(_)))));
    assert_eq!(h.scans.workers[0].handle.thread().id(), owner);
    assert!(matches!(report.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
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
        assert_eq!(h.scans.workers.len(), 1);
    }

    // A directory drop commits its own list and needs no new read.
    h.scans.cancel();
    assert!(!h.scans.pending(1));
    assert!(h.complete(1, a).is_none());
    h.empty();
}

#[test]
fn errors_panics_and_submission_failure_release_capacity() {
    let mut h = Harness::new();
    let (tx, rx) = mpsc::channel();
    for id in 1..=3 {
        let tx = tx.clone();
        h.request(id, move |_| {
            tx.send(std::thread::current().id()).unwrap();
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

    let owner = rx.recv_timeout(TIMEOUT).unwrap();
    for _ in 0..2 {
        assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), owner);
    }

    h.empty();
    h.request(4, |_| panic!("obsolete scan"));
    let a = h.entered(4);
    h.select(5);
    let b = h.entered(5);
    h.select(6);
    // Disconnect the first mailbox after the blocked job. The waiting
    // assignment must fail without leaving a phantom running slot.
    let (sender, receiver) = mpsc::sync_channel(1);
    drop(receiver);
    let disconnected = h.scans.workers[0].sender.replace(sender);
    let (target, Err(e)) = h.complete(4, a).unwrap() else {
        panic!()
    };
    assert_eq!(target, 6);
    assert!(h.scans.workers[0].sender.is_none());
    drop(disconnected);
    assert!(e.to_string().contains("unavailable"));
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
fn spawn_failure_is_retryable_in_either_slot() {
    let mut h = Harness::new();
    let mut first = None;
    for id in 1..=2 {
        h.scans.fail_next = true;
        assert!(h.scans.start(id, Path::new("bad"), |_, _| panic!()).is_err());
        assert_eq!(h.scans.workers.len(), id as usize - 1);
        assert!(!h.scans.pending(id));
        h.select(id);
        let gate = h.entered(id);
        if id == 1 {
            first = Some(gate);
        } else {
            assert!(h.complete(1, first.take().unwrap()).is_none());
            assert!(matches!(h.complete(2, gate), Some((2, Ok(_)))));
        }
    }

    h.empty();
}

#[test]
fn shutdown_disconnects_idle_and_active_mailboxes() {
    for busy in [false, true] {
        let mut h = Harness::new();
        let (a, b) = h.full();
        assert!(h.complete(1, a).is_none());
        if !busy {
            assert!(matches!(h.complete(2, b.clone()), Some((2, Ok(_)))));
        }

        let handles = std::mem::take(&mut h.scans).into_workers().collect::<Vec<_>>();
        assert_eq!(handles.len(), LIMIT);
        if busy {
            b.send(()).unwrap();
        }

        join_workers(handles);
    }
}

fn join_workers(handles: Vec<Handle>) {
    let (tx, rx) = mpsc::channel();
    let check = std::thread::spawn(move || {
        for worker in handles {
            worker.join().unwrap();
        }

        tx.send(()).unwrap();
    });
    rx.recv_timeout(TIMEOUT).unwrap();
    check.join().unwrap();
}

#[test]
fn shutdown_stops_both_and_discards_latest() {
    let mut h = Harness::new();
    let (a, b) = h.full();
    h.select(3);
    let stops = h.scans.running().map(|s| s.stop.clone()).collect::<Vec<_>>();
    let workers = std::mem::take(&mut h.scans).into_workers().collect::<Vec<_>>();
    assert_eq!(workers.len(), LIMIT);
    assert!(stops.iter().all(|flag| flag.load(Relaxed)));
    a.send(()).unwrap();
    b.send(()).unwrap();
    join_workers(workers);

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
