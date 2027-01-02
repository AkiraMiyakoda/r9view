// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! A snapshot of the current directory, shared across successful arrow-key moves.
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc;

use i18n_embed_fl::fl;
use r9view::config::Navigation;
use r9view::config::Sort;
use r9view::i18n::LOADER;
use r9view::view::Direction;

const LIMIT: usize = 2;

type Outcome = io::Result<Folder>;
type Report = Box<dyn FnOnce(u64, Option<Outcome>) + Send>;
type Task = Box<dyn FnOnce(&AtomicBool) -> Outcome + Send>;
type Handle = std::thread::JoinHandle<()>;

struct Request {
    id: u64,
    read: Task,
    report: Report,
}

struct Scan {
    id: u64,
    stop: Arc<AtomicBool>,
}

impl Scan {
    fn cancel(&self) {
        self.stop.store(true, Relaxed);
    }
}

struct Job {
    request: Request,
    stop: Arc<AtomicBool>,
}

impl Job {
    fn run(self) {
        let Request { id, read, report } = self.request;
        if self.stop.load(Relaxed) {
            report(id, None);
            return;
        }

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(&self.stop)))
            .unwrap_or_else(|_| Err(io::Error::other("folder scan panicked")));
        report(id, (!self.stop.load(Relaxed)).then_some(result));
    }
}

struct Worker {
    sender: Option<mpsc::SyncSender<Job>>,
    handle: Handle,
    running: Option<Scan>,
}

impl Worker {
    fn spawn() -> io::Result<Self> {
        let (sender, jobs) = mpsc::sync_channel::<Job>(1);
        let handle = std::thread::Builder::new().name("folder-scan".into()).spawn(move || {
            while let Ok(job) = jobs.recv() {
                // A broken event sink cannot be called a second time.
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.run())).is_err() {
                    eprintln!("folder scan notification panicked");
                }
            }
        })?;
        Ok(Self {
            sender: Some(sender),
            handle,
            running: None,
        })
    }

    fn assign(&mut self, request: Request) -> io::Result<()> {
        let id = request.id;
        let stop = Arc::new(AtomicBool::new(false));
        let job = Job {
            request,
            stop: stop.clone(),
        };
        if self.sender.as_ref().is_none_or(|sender| sender.try_send(job).is_err()) {
            // Quarantine the mailbox but count its thread through exit.
            self.sender = None;
            return Err(io::Error::other("folder worker unavailable"));
        }

        self.running = Some(Scan { id, stop });
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct FolderScans {
    workers: Vec<Worker>,
    waiting: Option<Request>,
    #[cfg(test)]
    fail_next: bool,
}

impl FolderScans {
    fn running(&self) -> impl Iterator<Item = &Scan> {
        self.workers.iter().filter_map(|worker| worker.running.as_ref())
    }

    pub fn pending(&self, id: u64) -> bool {
        self.waiting.as_ref().is_some_and(|req| req.id == id)
            || self.running().any(|scan| scan.id == id && !scan.stop.load(Relaxed))
    }

    // A cancelled job still owns its slot until the event loop consumes its completion.
    pub fn cancel(&mut self) {
        self.waiting = None;
        for scan in self.running() {
            scan.cancel();
        }
    }

    pub fn start(
        &mut self, id: u64, path: &Path, report: impl FnOnce(u64, Option<Outcome>) + Send + 'static,
    ) -> io::Result<()> {
        let path = path.to_owned();
        self.request(Request {
            id,
            read: Box::new(move |stop| Folder::scan_until(&path, stop)),
            report: Box::new(report),
        })
    }

    fn request(&mut self, request: Request) -> io::Result<()> {
        if self.pending(request.id) {
            return Ok(());
        }

        self.cancel();
        if self.running().count() >= LIMIT || self.running().any(|scan| scan.id == request.id) {
            self.waiting = Some(request);
            return Ok(());
        }

        self.launch(request)
    }

    fn launch(&mut self, request: Request) -> io::Result<()> {
        // The mailbox bridges the interval between reporting and recv.
        // Only the event loop can mark a worker idle or assign its next job.
        self.workers
            .retain(|worker| worker.sender.is_some() || !worker.handle.is_finished());
        if let Some(worker) = self
            .workers
            .iter_mut()
            .find(|w| w.running.is_none() && w.sender.is_some())
        {
            return worker.assign(request);
        }

        if self.workers.len() >= LIMIT {
            return Err(io::Error::other("folder workers unavailable"));
        }

        #[cfg(test)]
        if std::mem::take(&mut self.fail_next) {
            return Err(io::Error::other("injected spawn failure"));
        }

        let mut worker = Worker::spawn()?;
        worker.assign(request)?;
        self.workers.push(worker);
        Ok(())
    }

    pub fn invalidate(&mut self, id: u64) {
        // The following start queues one replacement behind this generation.
        // A waiting read has not touched the directory yet.
        if let Some(scan) = self.running().find(|scan| scan.id == id) {
            scan.cancel();
        }
    }

    pub fn finish(&mut self, id: u64, result: Option<Outcome>) -> Option<(u64, Outcome)> {
        // There is exactly one report per assignment. A save queues its
        // successor behind this ID until we have consumed the old report.
        let old = self
            .workers
            .iter_mut()
            .find_map(|worker| worker.running.take_if(|job| job.id == id))?;
        if self
            .waiting
            .as_ref()
            .is_some_and(|req| !self.running().any(|s| s.id == req.id))
        {
            let next = self.waiting.take().unwrap();
            let target = next.id;
            if let Err(error) = self.launch(next) {
                return Some((target, Err(error)));
            }
        }

        result.filter(|_| !old.stop.load(Relaxed)).map(|result| (id, result))
    }

    pub fn into_workers(mut self) -> impl Iterator<Item = Handle> {
        self.cancel();
        // Disconnect every mailbox before the exit deadline starts.
        std::mem::take(&mut self.workers)
            .into_iter()
            .map(|worker| worker.handle)
            .collect::<Vec<_>>()
            .into_iter()
    }
}

impl Drop for FolderScans {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub struct Folder {
    names: Vec<OsString>,
    positions: HashMap<OsString, usize>,
    order: Navigation,
}

impl Folder {
    #[cfg(test)]
    pub fn scan(current: &Path) -> io::Result<Self> {
        Self::scan_until(current, &AtomicBool::new(false))
    }

    fn scan_until(current: &Path, stop: &AtomicBool) -> io::Result<Self> {
        let dir = current
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        Self::collect(dir, &r9view::config::get().navigation, || stop.load(Relaxed))
    }

    pub fn resolve(path: PathBuf) -> r9view::Result<(PathBuf, Option<Self>)> {
        if !path.is_dir() {
            return Ok((path, None));
        }
        let folder = Self::read(&path).map_err(|e| {
            fl!(
                LOADER,
                "error-read-directory",
                path = path.display().to_string(),
                reason = e.to_string()
            )
        })?;
        let first = folder
            .names
            .first()
            .ok_or_else(|| fl!(LOADER, "error-no-images", path = path.display().to_string()))?;
        Ok((path.join(first), Some(folder)))
    }

    fn read(dir: &Path) -> io::Result<Self> {
        Self::read_with(dir, &r9view::config::get().navigation)
    }

    pub(super) fn read_with(dir: &Path, order: &Navigation) -> io::Result<Self> {
        Self::collect(dir, order, || false)
    }

    fn collect(dir: &Path, order: &Navigation, cancelled: impl Fn() -> bool) -> io::Result<Self> {
        let check = || {
            if cancelled() {
                Err(io::Error::from(io::ErrorKind::Interrupted))
            } else {
                Ok(())
            }
        };
        check()?;
        let listing = fs::read_dir(dir);
        check()?;
        let mut listing = listing?;
        let mut entries = Vec::new();
        loop {
            check()?;
            let next = listing.next();
            check()?;
            let Some(entry) = next else { break };
            let entry = entry?;
            let path = entry.path();
            if !path.extension().is_some_and(|ext| {
                r9view::formats::extensions().any(|suffix| ext.eq_ignore_ascii_case(OsStr::new(suffix)))
            }) {
                continue;
            }
            check()?;
            let metadata = path.metadata();
            check()?;
            let Ok(meta) = metadata else { continue };
            if meta.is_file() {
                entries.push((entry.file_name(), meta.len(), meta.modified().ok()));
            }
        }
        drop(listing);
        check()?;
        entries.sort_unstable_by(|a, b| {
            let primary = match order.sort {
                Sort::Natural => Ordering::Equal,
                Sort::Size => a.1.cmp(&b.1),
                Sort::Modified => a.2.cmp(&b.2),
            };
            let cmp = primary.then_with(|| compare(&a.0, &b.0));
            if order.descending { cmp.reverse() } else { cmp }
        });
        check()?;
        Self::index(entries.into_iter().map(|(name, _, _)| name), order.clone(), check)
    }

    fn index(
        iter: impl ExactSizeIterator<Item = OsString>, order: Navigation, check: impl Fn() -> io::Result<()>,
    ) -> io::Result<Self> {
        let mut names = Vec::with_capacity(iter.len());
        let mut positions = HashMap::with_capacity(iter.len());
        for name in iter {
            check()?;
            positions.insert(name.clone(), names.len());
            names.push(name);
        }

        check()?;
        Ok(Self {
            names,
            positions,
            order,
        })
    }

    #[cfg(test)]
    fn new(names: Vec<OsString>, order: Navigation) -> Self {
        Self::index(names.into_iter(), order, || Ok(())).unwrap()
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    /// One-based position in the same snapshot used for navigation.
    pub fn position(&self, path: &Path) -> Option<(usize, usize)> {
        let index = self.positions.get(path.file_name()?)?;
        Some((index + 1, self.len()))
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.position(path).is_some()
    }

    pub fn adjacent(&self, current: &Path, direction: Direction) -> Option<PathBuf> {
        self.step(current, direction, self.order.wrap)
    }

    pub fn skip_errors(&self) -> bool {
        self.order.skip_errors
    }

    pub fn step(&self, current: &Path, direction: Direction, wrap: bool) -> Option<PathBuf> {
        let name = current.file_name()?;
        let n = self.names.len();
        if n == 0 {
            return None;
        }
        let index = if let Some(&i) = self.positions.get(name) {
            match direction {
                Direction::Next => i + 1,
                Direction::Previous => i.checked_sub(1).unwrap_or(n),
            }
        } else {
            // A directly opened file can have an unrecognized extension.
            let insertion = if self.order.sort == Sort::Natural {
                self.names.partition_point(|other| {
                    let cmp = compare(other, name);
                    if self.order.descending {
                        cmp.is_gt()
                    } else {
                        cmp.is_lt()
                    }
                })
            } else if matches!(direction, Direction::Next) {
                0
            } else {
                n
            };
            match direction {
                Direction::Next => insertion,
                Direction::Previous => insertion.checked_sub(1).unwrap_or(n),
            }
        };
        let index = if index < n {
            index
        } else if !wrap {
            return None;
        } else if matches!(direction, Direction::Next) {
            0
        } else {
            n - 1
        };
        let next = &self.names[index];
        (next != name).then(|| current.with_file_name(next))
    }
}

// Compare decimal runs without parsing into a bounded integer or losing non-UTF8 names.
fn compare(left: &OsStr, right: &OsStr) -> Ordering {
    let (mut a, mut b) = (left.as_encoded_bytes(), right.as_encoded_bytes());
    while let (Some(x), Some(y)) = (a.first(), b.first()) {
        let order = if x.is_ascii_digit() && y.is_ascii_digit() {
            let n = digits(&mut a);
            let m = digits(&mut b);
            n.len().cmp(&m.len()).then_with(|| n.cmp(m))
        } else {
            a = &a[1..];
            b = &b[1..];
            x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase())
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len()).then_with(|| left.cmp(right))
}

fn digits<'a>(bytes: &mut &'a [u8]) -> &'a [u8] {
    let count = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    let (number, rest) = bytes.split_at(count);
    *bytes = rest;
    &number[number.iter().take_while(|&&b| b == b'0').count()..]
}

#[cfg(test)]
mod concurrent;

#[cfg(test)]
mod tests {
    use super::Direction::*;
    use super::*;

    pub(super) const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

    #[test]
    fn saves_before_scan_delivery_require_one_fresh_snapshot() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let current = dir.path().join("a.png");
        fs::File::create(&current)?;
        let mut scans = FolderScans::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let start = |scans: &mut FolderScans| {
            let tx = tx.clone();
            scans.start(1, &current, move |id, result| {
                assert_eq!(id, 1);
                tx.send(result).unwrap();
            })
        };

        start(&mut scans)?;
        // Hold the first result until after the saves, without timing the worker.
        let old = rx.recv_timeout(TIMEOUT).unwrap().unwrap()?;
        assert_eq!(old.len(), 1);
        for name in ["b.png", "c.png"] {
            fs::File::create(dir.path().join(name))?;
            scans.invalidate(1);
            start(&mut scans)?;
        }

        assert!(scans.finish(1, Some(Ok(old))).is_none());
        start(&mut scans)?;
        // Navigation during the refresh must reuse it without invalidating it.
        start(&mut scans)?;
        let fresh = rx.recv_timeout(TIMEOUT).unwrap();
        let folder = scans.finish(1, fresh).unwrap().1?;
        assert_eq!(folder.position(&current), Some((1, 3)));
        assert_eq!(folder.adjacent(&current, Next), Some(dir.path().join("b.png")));
        assert!(!scans.pending(1));
        assert!(rx.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn folder_sort_and_wrap() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("r9view-sort-{}", std::process::id()));
        fs::create_dir(&dir)?;
        for (n, len, time) in [(1, 4, 1), (2, 2, 3), (10, 2, 2)] {
            let file = fs::File::create_new(dir.join(format!("{n}.png")))?;
            file.set_len(len)?;
            file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(time))?;
        }
        let mut order = Navigation {
            sort: Sort::Size,
            wrap: true,
            ..Default::default()
        };
        let folder = Folder::read_with(&dir, &order)?;
        let paths = ["2.png", "10.png", "1.png"].map(|p| dir.join(p));
        for i in 0..3 {
            assert_eq!(folder.adjacent(&paths[i], Next).as_ref(), Some(&paths[(i + 1) % 3]));
            assert_eq!(folder.adjacent(&paths[i], Previous).as_ref(), Some(&paths[(i + 2) % 3]));
        }
        assert_eq!(folder.step(&paths[2], Next, false), None);
        order.sort = Sort::Modified;
        order.descending = true;
        let folder = Folder::read_with(&dir, &order)?;
        assert_eq!(folder.names, ["2.png", "10.png", "1.png"]);
        order.sort = Sort::Natural;
        let folder = Folder::read_with(&dir, &order)?;
        assert_eq!(folder.names, ["10.png", "2.png", "1.png"]);
        assert_eq!(folder.position(&dir.join("10.png")), Some((1, 3)));
        fs::remove_dir_all(dir)
    }

    #[test]
    fn filters_and_navigates_in_numeric_order() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("r9view-folder-{}", std::process::id()));
        fs::create_dir(&dir)?;
        assert!(Folder::resolve(dir.clone()).is_err());
        for name in ["img10.JpEg", "Img2.PNG", "img1.gif", "img3.jpg", "img4.txt"] {
            fs::write(dir.join(name), [])?;
        }
        fs::create_dir(dir.join("img5.png"))?;
        let (first, snapshot) = Folder::resolve(dir.clone()).unwrap();
        assert_eq!(first, dir.join("img1.gif"));
        let folder = snapshot.unwrap();
        let file = dir.join("Img2.PNG");
        let (selected, snapshot) = Folder::resolve(file.clone()).unwrap();
        assert_eq!(selected, file);
        assert!(snapshot.is_none());
        fs::remove_dir_all(&dir)?;
        let paths = ["img1.gif", "Img2.PNG", "img3.jpg", "img10.JpEg"].map(|n| dir.join(n));
        for (i, path) in paths.iter().enumerate() {
            assert_eq!(folder.position(path), Some((i + 1, 4)));
        }
        assert_eq!(folder.position(&dir.join("img4.txt")), None);

        for pair in paths.windows(2) {
            assert_eq!(folder.adjacent(&pair[0], Next).as_ref(), Some(&pair[1]));
            assert_eq!(folder.adjacent(&pair[1], Previous).as_ref(), Some(&pair[0]));
        }
        assert_eq!(folder.adjacent(&paths[0], Previous), None);
        assert_eq!(folder.adjacent(&paths[3], Next), None);
        Ok(())
    }

    #[test]
    fn directory_startup_skips_corrupt_image() -> r9view::Result<()> {
        use std::sync::mpsc;
        use std::time::Duration;

        use r9view::decoder::Decoded;
        use r9view::decoder::Decoder;

        let dir = std::env::temp_dir().join(format!("r9view-startup-{}", std::process::id()));
        fs::create_dir(&dir)?;
        fs::write(dir.join("2.png"), b"broken")?;
        fs::copy("tests/fixtures/checker.png", dir.join("10.PNG"))?;
        let (first, folder) = Folder::resolve(dir.clone())?;
        let folder = folder.unwrap();
        let decode = |path| -> r9view::Result<Decoded> {
            let (tx, rx) = mpsc::channel();
            let _decoder = Decoder::spawn(path, move |event| tx.send(event).is_ok())?;
            Ok(rx.recv_timeout(Duration::from_secs(5))?)
        };
        assert!(matches!(decode(first.clone())?, Decoded::Failed(_)));
        let next = folder.adjacent(&first, Next).unwrap();
        assert!(matches!(decode(next.clone())?, Decoded::Loaded { .. }));
        assert_eq!(folder.adjacent(&next, Next), None);
        assert_eq!(folder.adjacent(&next, Previous), Some(first));
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn single_image_and_unlisted_current() {
        let folder = Folder::new(vec!["2.png".into()], Navigation::default());
        assert_eq!(folder.position(Path::new("2.png")), Some((1, 1)));
        assert_eq!(folder.position(Path::new("1")), None);

        for direction in [Previous, Next] {
            assert_eq!(folder.adjacent(Path::new("2.png"), direction), None);
        }
        assert_eq!(folder.adjacent(Path::new("1"), Next), Some("2.png".into()));
        assert_eq!(folder.adjacent(Path::new("3"), Previous), Some("2.png".into()));
    }

    #[test]
    fn navigate_and_decode_real_files() {
        let mut path = PathBuf::from("tests/fixtures/bounce.gif");
        let folder = Folder::scan(&path).unwrap();
        for (direction, expected) in [
            (Next, "checker.png"),
            (Next, "oriented.jpg"),
            (Previous, "checker.png"),
            (Previous, "bounce.gif"),
        ] {
            path = folder.adjacent(&path, direction).unwrap();
            assert_eq!(path.file_name().unwrap(), expected);
            r9view::load_media(&path).unwrap();
        }
    }
}
